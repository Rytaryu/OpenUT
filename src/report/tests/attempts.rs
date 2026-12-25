use super::*;
use crate::calib_attempt::{AfterEnd, AfterTrace, AttemptEnd, AttemptTrace};
use crate::calib_flow::CalibrationFlowConfig;
use std::time::Duration;

fn name(start: i64, sequence: u64) -> String {
    format!("attempt-{start:020}-{sequence:020}.json")
}

fn trace(start: i64) -> AttemptTrace {
    AttemptTrace {
        started_at_unix_ms: start as u64,
        button_start: None,
        config: CalibrationFlowConfig::default(),
        elapsed: Duration::from_secs(4),
        events: Vec::new(),
        end: AttemptEnd::Completed,
        diagnostics: None,
        steamvr: None,
        dashboard: None,
        after: None,
    }
}

#[test]
fn candidates_use_filename_time_and_sequence_with_an_inclusive_24_hour_boundary() {
    let mut selection = AttemptSelection::new(KnownValues::default(), now());
    let current = name(now(), 1);
    let next_sequence = name(now(), 2);
    let boundary = name(now() - ATTEMPT_AGE_MS, 1);
    let candidates = selection.candidates([
        boundary.clone(),
        name(now() - ATTEMPT_AGE_MS - 1, 1),
        ".attempt-123-0.json.tmp".to_owned(),
        "attempt-123-0.json".to_owned(),
        current.clone(),
        name(now() + 1, 1),
        next_sequence.clone(),
    ]);
    assert_eq!(candidates, [next_sequence, current, boundary]);
    assert_eq!(selection.omissions[&AttemptOmission::Name], 2);
    assert_eq!(selection.omissions[&AttemptOmission::Age], 2);
}

#[test]
fn selection_keeps_the_ten_newest_and_never_cuts_a_serialized_attempt() {
    assert_eq!(ATTEMPT_FILES, 10);
    assert_eq!(ATTEMPT_BYTES, 10 * 1024 * 1024);
    let mut selection = AttemptSelection::new(KnownValues::default(), now());
    for candidate in selection.candidates((0..13).map(|age| name(now() - age, 0))) {
        let start = crate::calib_attempt::attempt_order(&candidate).unwrap().0;
        selection.include(&candidate, &trace(start as i64));
    }
    assert_eq!(selection.entries.len(), 10);
    assert_eq!(selection.summaries[0].started_ms, now());
    assert_eq!(selection.summaries[9].started_ms, now() - 9);
    assert_eq!(selection.omissions[&AttemptOmission::Count], 3);

    let input = trace(now());
    let bytes = crate::calib_attempt::to_bytes(&input).unwrap();
    for limit in [bytes.len() - 1, bytes.len()] {
        let mut selection = AttemptSelection::with_limits(KnownValues::default(), now(), 10, limit);
        selection.include(&name(now(), 0), &input);
        if limit < bytes.len() {
            assert!(selection.entries.is_empty());
            assert_eq!(selection.omissions[&AttemptOmission::Size], 1);
        } else {
            assert_eq!(selection.entries[0].bytes, bytes);
            assert_eq!(selection.remaining_bytes, 0);
        }
    }
    let inputs = [trace(now()), trace(now() - 1), trace(now() - 2)];
    let budget = inputs[..2]
        .iter()
        .map(|trace| crate::calib_attempt::to_bytes(trace).unwrap().len())
        .sum();
    let mut selection = AttemptSelection::with_limits(KnownValues::default(), now(), 10, budget);
    for input in &inputs {
        selection.include(&name(input.started_at_unix_ms as i64, 0), input);
    }
    assert_eq!(selection.entries.len(), 2);
    assert_eq!(selection.remaining_bytes, 0);
    assert_eq!(selection.omissions[&AttemptOmission::Size], 1);
}

#[test]
fn known_pc_value_in_canonical_data_rejects_the_whole_trace_without_redacting_poses() {
    let mut known = KnownValues::default();
    // This synthetic PC name deliberately collides with a valid closed enum.
    known.add(SecretKind::Pc, "completed");
    let mut selection = AttemptSelection::new(known, now());
    let input = trace(now());
    let before = crate::calib_attempt::to_bytes(&input).unwrap();
    selection.include(&name(now(), 0), &input);
    assert!(selection.entries.is_empty());
    assert_eq!(selection.omissions[&AttemptOmission::Privacy], 1);
    assert_eq!(crate::calib_attempt::to_bytes(&input).unwrap(), before);
}

#[test]
fn readme_lists_each_start_outcome_and_after_presence_and_omission_count() {
    let mut selection = AttemptSelection::new(KnownValues::default(), now());
    let mut completed = trace(now());
    completed.after = Some(AfterTrace {
        tracker: 0,
        controller: 0,
        end: AfterEnd::Elapsed,
        events: Vec::new(),
    });
    let mut cancelled = trace(now() - 1);
    cancelled.end = AttemptEnd::Cancelled;
    let mut failed = trace(now() - 2);
    failed.end = AttemptEnd::Failed(crate::calib_flow::CalibrationFailure::SaveFailed);
    for input in [&completed, &cancelled, &failed] {
        selection.include(&name(input.started_at_unix_ms as i64, 0), input);
    }
    selection.omit(AttemptOmission::Unreadable);
    selection.omit(AttemptOmission::Unreadable);
    let bundle = prepare_with_attempts(
        &Environment::default(),
        None,
        Vec::new(),
        Vec::new(),
        KnownValues::default(),
        now(),
        selection,
    )
    .unwrap();
    let text = bundle.readme();
    assert!(text.contains("の開始日時（UTC）: 2026-12-06 00:00:00\n"));
    assert!(text.contains("の終了状態: 完了\n"));
    assert!(text.contains("の終了状態: 取り消し\n"));
    assert!(text.contains("の終了状態: 失敗: キャリブレーション結果の保存に失敗\n"));
    assert!(text.contains("の完了後の記録: あり\n"));
    assert!(text.contains("の完了後の記録: なし\n"));
    assert!(text.contains("calibration-attempts/ のファイルを2件除きました（読めない）\n"));
}

#[test]
fn changing_only_the_filename_cannot_misrepresent_the_recorded_start() {
    let mut selection = AttemptSelection::new(KnownValues::default(), now());
    selection.include(&name(now(), 0), &trace(now() - 1));
    assert!(selection.entries.is_empty());
    assert_eq!(selection.omissions[&AttemptOmission::Unreadable], 1);
}
