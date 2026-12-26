//! Unmodified single-horizon selection from pre-LE-27 commit 5485bc64adaadcfb7aac48f843be64f30b36dac8.
//! Only test visibility, imports, and neutral fields required by later types differ.

use super::*;
use crate::motion_record::Reader;

pub(in crate::motion_eval) fn select(path: &Path, length_us: u64) -> Result<Selection, ReadError> {
    let mut reader = Reader::open(path)?;
    let mut context = Context::default();
    let mut cells: BTreeMap<(Key, u64), Candidate> = BTreeMap::new();
    let mut gaps = BTreeSet::new();
    let mut keys = BTreeSet::new();
    let mut previous = BTreeMap::new();
    let mut origin = None;
    let mut end = 0;
    let spacing = spacing_us(length_us);
    for record in reader.by_ref() {
        let record = match record {
            Ok(record) => record,
            Err(ReadError::HeaderMismatch) => break,
            Err(error) => return Err(error),
        };
        let Some(t) = record.row.t() else { continue };
        let first = *origin.get_or_insert(t);
        end = t;
        let index = t.saturating_add(5_000_000).saturating_sub(first) / spacing;
        let start = first.saturating_add(index.saturating_mul(spacing));
        let in_window =
            t <= start.saturating_add(length_us) && t >= start.saturating_sub(5_000_000);
        if matches!(record.row, Row::Gap(_)) && in_window {
            gaps.insert(index);
        }
        context.observe_row(&record.row);
        if let Row::Pose(pose) = &record.row
            && let Some(dev) = pose.dev
        {
            let key = Key(pose.slot, dev);
            keys.insert(key);
            let value = context.convert(pose, record.space.as_deref(), false);
            let flags = pose_flags(
                pose,
                value.as_ref(),
                record.space.is_some(),
                previous.get(&key),
                context.hmd(t),
            );
            if let Some(value) = &value {
                previous.insert(key, (t, value.truth));
            }
            if in_window {
                let cell = cells.entry((key, index)).or_default();
                cell.flags |= flags;
                cell.first.get_or_insert(t);
                if cell
                    .last
                    .is_some_and(|last| t.saturating_sub(last) >= 1_000_000)
                {
                    cell.flags |= COVERAGE;
                }
                cell.last = Some(t);
            }
        }
    }
    let mut result = Selection {
        stats: reader.stats().clone(),
        refit_skipped: 0,
        ..Selection::default()
    };
    if let Some(first) = origin {
        for key in keys {
            let mut rejected = Rejected::default();
            let mut windows = Vec::new();
            let last_index = end.saturating_sub(first) / spacing;
            let observed: Vec<_> = cells
                .range((key, 0)..=(key, last_index))
                .map(|((_, index), _)| *index)
                .collect();
            let observed_set: BTreeSet<_> = observed.iter().copied().collect();
            rejected.coverage = last_index
                .saturating_add(1)
                .saturating_sub(observed.len() as u64);
            rejected.gap = gaps
                .range(..=last_index)
                .filter(|index| !observed_set.contains(index))
                .count() as u64;
            for index in observed {
                let start = first.saturating_add(index.saturating_mul(spacing));
                let finish = start.saturating_add(length_us);
                let mut cell = cells.remove(&(key, index)).unwrap_or_default();
                if gaps.contains(&index) {
                    cell.flags |= GAP;
                }
                if start < first.saturating_add(5_000_000)
                    || finish > end
                    || cell
                        .first
                        .is_none_or(|t| t > start.saturating_sub(4_000_000))
                    || cell
                        .last
                        .is_none_or(|t| t.saturating_add(1_000_000) <= finish)
                {
                    cell.flags |= COVERAGE;
                }
                let mut reasons = Rejected::default();
                reasons.mark(cell.flags);
                if reasons.rejected() {
                    rejected.add(&reasons);
                } else {
                    windows.push(GridWindow {
                        slot: key.0,
                        dev: key.1,
                        start_us: start,
                        end_us: finish,
                    });
                }
            }
            result.windows.insert(key, windows);
            result.rejected.insert(key, rejected);
        }
    }
    Ok(result)
}
