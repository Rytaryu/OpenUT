//! Deterministic, coordinate-free reporting of the existing unmasked replay.

use std::io::{self, Write};

use openut_space::estimate::{ResumeReport, ResumeSide};
use serde::Serialize;

use super::report::ReadCounts;
use super::{Options, parallel, prior, refit, replay};

pub(super) const HELP: &str = "--returns で、記録を再生し、喪失や途切れから誤った位置に復帰した疑いを方式ごとに一覧にします。resume_guard=1 の方式だけが疑いを数えます。飛び、向きの変わり方、モデルとの差、結果と終わり方を出力し、座標は出しません。--set、--variant の resume_side_m はずれを決める距離（m、既定 0.15）、resume_hold_s は疑いが続く上限（秒、既定 1800）です。";

#[derive(Serialize)]
pub(super) struct Report {
    pub skipped: ReadCounts,
    returns: Vec<Row>,
    summary: Vec<Summary>,
}

#[derive(Serialize)]
struct Row {
    night: usize,
    variant: String,
    tracker: String,
    part: &'static str,
    at_s: f64,
    kind: &'static str,
    length_s: f64,
    jump_cm: f64,
    turn_loss_deg: Option<f64>,
    turn_return_deg: f64,
    moved_cm: f64,
    side: &'static str,
    before_cm: Option<f64>,
    after_cm: Option<f64>,
    limit_cm: Option<f64>,
    suspect_s: f64,
    misplaced_s: f64,
    ended: &'static str,
}

impl Row {
    fn from(report: ResumeReport, night: usize, variant: &str, tracker: String) -> Self {
        let r = report.entry;
        let cm = |m| m * 100.0;
        Self {
            night,
            variant: variant.to_owned(),
            tracker,
            part: r.part.name(),
            at_s: r.at_us as f64 / 1_000_000.0,
            kind: r.kind.name(),
            length_s: r.length_s,
            jump_cm: cm(r.jump_m),
            turn_loss_deg: r.turn_loss_deg,
            turn_return_deg: r.turn_return_deg,
            moved_cm: cm(r.moved_m),
            side: r.side.name(),
            before_cm: report.before_m.map(cm),
            after_cm: report.after_m.map(cm),
            limit_cm: report.limit_m.map(cm),
            suspect_s: report.suspect_s,
            misplaced_s: report.misplaced_s,
            ended: report.ended.name(),
        }
    }
}

#[derive(Clone, Copy, Default, Serialize)]
struct Counts {
    misplaced: usize,
    was_wrong: usize,
    undecided: usize,
    no_model: usize,
    misplaced_s: f64,
}

impl Counts {
    fn add(&mut self, report: ResumeReport) {
        match report.entry.side {
            ResumeSide::Misplaced => self.misplaced += 1,
            ResumeSide::WasWrong => self.was_wrong += 1,
            ResumeSide::Undecided => self.undecided += 1,
            ResumeSide::NoModel => self.no_model += 1,
        }
        self.misplaced_s += report.misplaced_s;
    }
}

#[derive(Serialize)]
struct Summary {
    /// None is the total across nights.
    night: Option<usize>,
    variant: String,
    #[serde(flatten)]
    counts: Counts,
}

pub(super) fn evaluate(options: &Options) -> Result<Report, crate::motion_record::ReadError> {
    let variants = if options.variants.is_empty() {
        vec![options.default_variant()]
    } else {
        options.variants.clone()
    };
    let priors = prior::nights(options, &variants)?;
    let tasks: Vec<_> = (0..options.paths.len())
        .flat_map(|night| (0..variants.len()).map(move |variant| (night, variant)))
        .collect();
    let captured = parallel::map_ordered(&tasks, options.jobs, |&(night, variant)| {
        replay::observe_returns(
            &options.paths[night],
            &refit::for_night(options, night),
            &variants[variant],
            priors[variant].as_ref().and_then(|p| p.get(night)),
        )
    })?;
    let mut returns = Vec::new();
    let mut summary = Vec::new();
    let mut totals = vec![Counts::default(); variants.len()];
    let mut skipped = ReadCounts::default();
    for ((night, variant), (rows, stats)) in tasks.into_iter().zip(captured) {
        if variant == 0 {
            skipped.malformed_lines += stats.malformed_lines;
            skipped.unknown_types += stats.unknown_types;
            skipped.unknown_fields += stats.unknown_fields;
            skipped.order_late += stats.order_late;
            skipped.unjoined_segments += stats.unjoined_segments;
            skipped.unknown_transform_poses += stats.unknown_transform_poses;
        }
        let name = &variants[variant].name;
        let mut counts = Counts::default();
        for (tracker, return_report) in rows {
            counts.add(return_report);
            totals[variant].add(return_report);
            returns.push(Row::from(return_report, night + 1, name, tracker));
        }
        summary.push(Summary {
            night: Some(night + 1),
            variant: name.clone(),
            counts,
        });
    }
    summary.extend(
        variants
            .into_iter()
            .zip(totals)
            .map(|(variant, counts)| Summary {
                night: None,
                variant: variant.name,
                counts,
            }),
    );
    Ok(Report {
        skipped,
        returns,
        summary,
    })
}

pub(super) fn write_json(report: &Report, out: &mut impl Write) -> io::Result<()> {
    serde_json::to_writer_pretty(&mut *out, report)?;
    writeln!(out)
}

pub(super) fn write_text(report: &Report, out: &mut impl Write) -> io::Result<()> {
    let optional = |n: Option<f64>| n.map_or_else(|| "-".to_owned(), |n| format!("{n:.2}"));
    writeln!(
        out,
        "night variant tracker part at_s kind length_s jump_cm turn_loss_deg turn_return_deg moved_cm side before_cm after_cm limit_cm suspect_s misplaced_s ended"
    )?;
    for row in &report.returns {
        writeln!(
            out,
            "{} {} \"{}\" {} {:.3} {} {:.3} {:.2} {} {:.2} {:.2} {} {} {} {} {:.3} {:.3} {}",
            row.night,
            row.variant,
            row.tracker,
            row.part,
            row.at_s,
            row.kind,
            row.length_s,
            row.jump_cm,
            optional(row.turn_loss_deg),
            row.turn_return_deg,
            row.moved_cm,
            row.side,
            optional(row.before_cm),
            optional(row.after_cm),
            optional(row.limit_cm),
            row.suspect_s,
            row.misplaced_s,
            row.ended,
        )?;
    }
    writeln!(
        out,
        "\nnight variant misplaced was_wrong undecided no_model misplaced_s"
    )?;
    for row in &report.summary {
        let night = row
            .night
            .map_or_else(|| "total".to_owned(), |n| n.to_string());
        let c = row.counts;
        writeln!(
            out,
            "{night} {} {} {} {} {} {:.3}",
            row.variant, c.misplaced, c.was_wrong, c.undecided, c.no_model, c.misplaced_s
        )?;
    }
    Ok(())
}
