//! Evaluation-only, variant-independent synthetic changes of tracker fit.

pub(super) mod arguments;
pub(super) mod audit;
pub(super) mod data;
pub(super) mod metrics;
pub(super) mod report;
pub(super) mod transform;

#[cfg(test)]
mod resolution_tests;

use std::collections::BTreeMap;
use std::path::Path;
use std::path::PathBuf;

use openut_space::estimate::{Estimator, Method, Params, Part};
use openut_space::{Quat, Vec3};

use super::Options;
use super::replay::{Context, Key, Learning};
use crate::motion_record::{ReadError, Row};

#[derive(Clone, Debug, PartialEq)]
pub struct Spec {
    pub night: usize,
    /// Relative to the first timestamp of the recording.
    pub at_us: u64,
    pub part: Part,
    pub offset_m: Vec3,
    pub rotation: Quat,
}

#[derive(Clone, Debug)]
pub(crate) struct Resolved {
    pub spec: Spec,
    pub path: PathBuf,
    pub at_us: u64,
    pub key: Key,
}

pub(super) fn enabled(options: &Options) -> bool {
    !options.refits.is_empty()
        || options.params.fit_watch == 1.0
        || options
            .variants
            .iter()
            .any(|variant| variant.params.fit_watch == 1.0)
}

/// Keep duplicate input paths distinct: refits are attached to the argument's
/// night number, not merely to an equal pathname.
pub(super) fn for_night(options: &Options, index: usize) -> Options {
    let mut one = options.clone();
    let night = options.evaluation_night.unwrap_or(index + 1);
    one.evaluation_night = Some(night);
    one.resolved_refits
        .retain(|event| event.spec.night == night);
    one
}

pub(super) fn events_for_path(options: &Options, path: &Path) -> Vec<Resolved> {
    options
        .resolved_refits
        .iter()
        .filter(|event| event.path == path)
        .cloned()
        .collect()
}

pub(super) fn crosses(events: &[Resolved], start_us: u64, end_us: u64) -> bool {
    let begin = start_us.saturating_sub(5_000_000);
    events
        .iter()
        .any(|event| begin <= event.at_us && event.at_us <= end_us)
}

/// Resolve once from the original recording with the same fixed ridge
/// classifier as dense/plan. No experimental parameter or variant contributes
/// to the truth or to the selected slot.
pub(super) fn prepare(options: &mut Options) -> Result<(), String> {
    options.resolved_refits.clear();
    if options.refits.is_empty() {
        return Ok(());
    }
    if options
        .refits
        .iter()
        .any(|spec| spec.night == 0 || spec.night > options.paths.len())
    {
        return Err(arguments::ERROR.to_owned());
    }
    for index in 0..options.paths.len() {
        let mut requested: Vec<_> = options
            .refits
            .iter()
            .filter(|spec| spec.night == index + 1)
            .cloned()
            .collect();
        if requested.is_empty() {
            continue;
        }
        requested.sort_by_key(|spec| spec.at_us);
        let path = &options.paths[index];
        let mut context = Context::default();
        let mut estimator =
            Estimator::new(Params::default()).map_err(|_| arguments::ERROR.to_owned())?;
        estimator.set_method(Method::Ridge);
        let mut slots = BTreeMap::new();
        let mut next = 0;
        let mut origin = None;
        let mut reader = super::parallel::open(path).map_err(|_| super::READ_ERROR.to_owned())?;
        for record in reader.by_ref() {
            let record = match record {
                Ok(record) => record,
                Err(ReadError::HeaderMismatch) => break,
                Err(_) => return Err(super::READ_ERROR.to_owned()),
            };
            if let Some(t) = record.row.t() {
                let origin = *origin.get_or_insert(t);
                while let Some(spec) = requested.get(next) {
                    let at_us = origin
                        .checked_add(spec.at_us)
                        .ok_or_else(|| arguments::ERROR.to_owned())?;
                    if at_us > t {
                        break;
                    }
                    let status = estimator.parts_status();
                    let dev = match spec.part {
                        Part::Torso => status.torso,
                        Part::Left => status.left,
                        Part::Right => status.right,
                    }
                    .ok_or_else(|| arguments::ERROR.to_owned())?;
                    let key = *slots.get(&dev).ok_or_else(|| arguments::ERROR.to_owned())?;
                    options.resolved_refits.push(Resolved {
                        spec: spec.clone(),
                        path: path.clone(),
                        at_us,
                        key,
                    });
                    next += 1;
                }
            }
            context.before_row(&record, &mut estimator);
            Learning::reconnect(&record.row, &mut estimator);
            if let Row::Pose(pose) = &record.row
                && let Some(dev) = pose.dev
            {
                let key = Key(pose.slot, dev);
                slots.insert(u32::from(dev), key);
                if let Some(value) = context.convert(pose, record.space.as_deref(), false) {
                    let output = estimator.step(value.sample, &context.refs());
                    context.remember(key, value.sample, &output);
                }
            }
        }
        if next != requested.len() {
            return Err(arguments::ERROR.to_owned());
        }
    }
    Ok(())
}

pub(super) fn write_text(
    report: &data::Report,
    out: &mut impl std::io::Write,
) -> std::io::Result<()> {
    self::report::write_text(report, out)
}

pub(super) fn write_metadata(
    report: &data::Report,
    out: &mut impl std::io::Write,
) -> std::io::Result<()> {
    let mut bytes = Vec::new();
    self::report::write_json(report, &mut bytes)?;
    let value: serde_json::Value = serde_json::from_slice(&bytes).map_err(std::io::Error::other)?;
    serde_json::to_writer(&mut *out, &serde_json::json!({"type":"fit","fit":value}))
        .map_err(std::io::Error::other)?;
    writeln!(out)
}
