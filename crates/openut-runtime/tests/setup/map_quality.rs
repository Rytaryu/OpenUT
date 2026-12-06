use super::*;
use openut_runtime::setup::{MapQuality, SetupLogKind};

fn quality(run: &mut Harness, host: SetupConnection, values: [u8; 8]) {
    assert!(
        kinds(run.after(
            1,
            Input::MapQuality {
                connection: host,
                values
            }
        ))
        .is_empty()
    );
}

fn refine(run: &mut Harness, host: SetupConnection) {
    run.after(1, Input::Button(host));
    run.tick(4_000);
    run.finish_height();
    run.tick(4_000);
    run.finish_height();
    assert_eq!(run.setup.view().stage, Stage::Refining);
}

fn assert_verdict(run: &mut Harness, expected: MapQuality) {
    let view = run.setup.view();
    assert_eq!(view.result.unwrap().map_quality, expected);
    if expected == MapQuality::Pass {
        assert_eq!(view.failure, None);
        assert!(kinds(run.tick(2_999)).is_empty());
        assert_eq!(kinds(run.tick(1)), [Send::SaveMap]);
        run.tick(10_000);
        run.assert_one_save();
    } else {
        assert_eq!(
            view.failure,
            Some(if expected == MapQuality::Low {
                Failure::MapQualityLow
            } else {
                Failure::MapQualityMissing
            })
        );
        assert_eq!(view.saving, None);
        assert_eq!(run.display(), (MapView::Needed, CalibrationView::NeedsMap));
        assert!(suppresses(&run.trace, false));
        assert!(kinds(run.tick(60_000)).is_empty());
        assert!(!kinds(&run.trace).contains(&Send::SaveMap));
    }
}

#[test]
fn quality_threshold_latest_value_and_both_result_entry_paths_control_only_save() {
    let host = demo_connections().0;
    for (values, expected) in [
        (vec![[70; 8]], MapQuality::Pass),
        (vec![[70; 8], [70; 8]], MapQuality::Pass),
        (vec![[70, 70, 70, 69, 70, 70, 70, 70]], MapQuality::Low),
        (vec![[70; 8], [40; 8]], MapQuality::Low),
        (vec![[40; 8], [70; 8]], MapQuality::Pass),
    ] {
        for notice in [false, true] {
            let mut run = Harness::new(timer_config());
            run.reach_center(host);
            for value in &values {
                quality(&mut run, host, *value);
            }
            let received = run.at;
            assert_eq!(run.trace.iter().filter(|output| matches!(output,
                Output::Log(log) if matches!(log.kind, SetupLogKind::MapQuality { used: true, .. }))).count(), values.len());
            refine(&mut run, host);
            let entry = if notice {
                run.after(1, Input::Refined(host))
            } else {
                run.tick(5_000)
            };
            assert!(kinds(entry).is_empty());
            let judged = run
                .trace
                .iter()
                .filter_map(|output| match output {
                    Output::Log(log) => match log.kind {
                        SetupLogKind::MapQualityJudged {
                            result,
                            values,
                            below_threshold,
                            age_ms,
                        } => Some((result, values, below_threshold, age_ms, log.at_ms)),
                        _ => None,
                    },
                    _ => None,
                })
                .collect::<Vec<_>>();
            assert_eq!(judged.len(), 1);
            assert_eq!(judged[0].0, expected);
            assert_eq!(judged[0].1, values.last().copied());
            assert_eq!(
                judged[0].2,
                Some(if expected == MapQuality::Pass {
                    0
                } else if values.last() == Some(&[40; 8]) {
                    8
                } else {
                    1
                })
            );
            assert_eq!(judged[0].3, Some(judged[0].4 - received));
            for output in &run.trace {
                if let Output::Log(log) = output {
                    let line = log.to_string();
                    assert!(
                        !line.contains("p94:") && !line.contains("0:0") && !line.contains("ConnId")
                    );
                }
            }
            assert_verdict(&mut run, expected);
        }
    }
}

#[test]
fn missing_quality_does_not_borrow_other_connections_or_unknown_payloads() {
    let (host, other) = demo_connections();
    for input in [
        Input::Tick,
        Input::MapQuality {
            connection: other,
            values: [70; 8],
        },
        Input::MapQuality {
            connection: connection('A', 0, 0),
            values: [70; 8],
        },
        Input::UnknownNotice {
            connection: host,
            kind: 94,
            digits: 2,
        },
    ] {
        let mut run = Harness::new(timer_config());
        run.reach_center(host);
        run.after(1, Input::Connected(other));
        run.after(1, input);
        refine(&mut run, host);
        run.after(1, Input::Refined(host));
        assert_verdict(&mut run, MapQuality::Missing);
    }
    let mut run = Harness::new(timer_config());
    let burst = run.begin(host, PoseStatus::Lost);
    quality(&mut run, host, [70; 8]);
    for send in burst {
        run.ack(1, send, SendOutcome::Sent);
    }
    run.after(1, pose(host, PoseStatus::Lost, None));
    run.after(1, pose(host, PoseStatus::Ok, Some(FRONT)));
    run.tick(3_000);
    assert_eq!(run.setup.view().stage, Stage::Center);
    assert!(run.trace.iter().any(|output| matches!(output,
        Output::Log(log) if matches!(log.kind, SetupLogKind::MapQuality { used: false, .. }))));
    refine(&mut run, host);
    run.after(1, Input::Refined(host));
    assert_verdict(&mut run, MapQuality::Missing);
}

#[test]
fn result_freezes_quality_while_later_result_and_saving_notices_are_logged_unused() {
    let host = demo_connections().0;
    for (initial, later, verdict) in [
        ([70; 8], [40; 8], MapQuality::Pass),
        ([40; 8], [70; 8], MapQuality::Low),
    ] {
        let mut run = Harness::new(timer_config());
        run.reach_center(host);
        quality(&mut run, host, initial);
        refine(&mut run, host);
        run.after(1, Input::Refined(host));
        quality(&mut run, host, later);
        assert_eq!(run.setup.view().result.unwrap().map_quality, verdict);
        assert!(run.trace.iter().any(|output| matches!(output,
            Output::Log(log) if matches!(log.kind, SetupLogKind::MapQuality { used: false, .. }))));
        if verdict == MapQuality::Pass {
            run.tick(2_999);
            assert_eq!(run.setup.view().stage, Stage::Saving);
            quality(&mut run, host, later);
            assert_eq!(
                run.setup.view().result.unwrap().map_quality,
                MapQuality::Pass
            );
            assert!(run.trace.iter().any(|output| matches!(output,
                Output::Log(log) if matches!(log.kind, SetupLogKind::MapQuality { used: false, .. }))));
            run.assert_one_save();
        } else {
            assert!(kinds(run.tick(60_000)).is_empty());
        }
    }
}

#[test]
fn quality_during_lost_tracking_is_used_in_timer_and_button_modes() {
    let host = demo_connections().0;
    for progress in [ProgressMode::Timer, ProgressMode::Button] {
        let mut config = timer_config();
        config.scan = ScanConfig::try_from(ScanSettings {
            progress,
            area_timer: Duration::from_secs(1),
            ..ScanSettings::default()
        })
        .unwrap();
        let mut run = Harness::new(config);
        run.reach_center(host);
        run.after(1, Input::Button(host));
        run.tick(4_000);
        run.after(1, pose(host, PoseStatus::Lost, None));
        run.tick(500);
        assert!(run.setup.view().lost.is_some());
        quality(&mut run, host, [70; 8]);
        run.after(1, pose(host, PoseStatus::Ok, Some(FRONT)));
        for index in 0..8 {
            if progress == ProgressMode::Button {
                run.after(1, Input::Button(host));
            } else {
                run.tick(1_000);
            }
            if index < 7 {
                run.tick(if index == 3 { 4_000 } else { 1 });
            }
        }
        assert_eq!(run.setup.view().stage, Stage::Refining);
        run.after(1, Input::Refined(host));
        assert_verdict(&mut run, MapQuality::Pass);
    }
}

#[test]
fn supplied_hub_quality_records_replay_as_pass_and_low_without_triggering_commands() {
    use openut_dongle::decode::{Decoder, DongleEvent, TrackerMessage};
    for (csv, center_ms, expected_count, expected) in [
        (
            include_str!("../../../../tests/fixtures/dongle/hub-setup-2026-12-05/events.csv"),
            45_040,
            25,
            MapQuality::Pass,
        ),
        (
            include_str!(
                "../../../../tests/fixtures/dongle/hub-setup-2026-12-05-varied/events.csv"
            ),
            193_420,
            7,
            MapQuality::Low,
        ),
    ] {
        let host = demo_connections().0;
        let mut run = Harness::new(SetupConfig {
            settle_ms: 0,
            ..timer_config()
        });
        run.feed(0, Input::Gate(TRIAL));
        run.connect(host, PoseStatus::Lost);
        run.after(1, Input::Start);
        let mut notices = Vec::new();
        let mut count = 0;
        for line in csv.lines().skip(1) {
            let columns = line.splitn(3, ',').collect::<Vec<_>>();
            if !columns[2].trim_matches('"').starts_with("p94:") {
                continue;
            }
            let seconds = columns[0].parse::<f64>().unwrap();
            let at = (seconds * 1_000.0).round() as u64;
            let wire = columns[2].trim_matches('"').as_bytes();
            let mut report = vec![0x28, 0, 0, 0xa1, 0, 0, 0, 0, 1, 1, 1, wire.len() as u8];
            report.extend_from_slice(wire);
            let DongleEvent::Text {
                message: TrackerMessage::MapQuality { values },
                ..
            } = Decoder::default().decode(&report)
            else {
                panic!("fixture quality must have the documented shape");
            };
            notices.push((at, values));
        }
        for (at, values) in notices.iter().filter(|(at, _)| *at <= center_ms) {
            run.feed(
                *at,
                Input::MapQuality {
                    connection: host,
                    values: *values,
                },
            );
            assert_eq!(run.setup.view().stage, Stage::Identify);
        }
        run.feed(center_ms, Input::Tick);
        let burst = run.start_host(host);
        for send in burst {
            run.ack(1, send, SendOutcome::Sent);
        }
        run.after(1, pose(host, PoseStatus::Lost, None));
        run.after(1, pose(host, PoseStatus::Ok, Some(FRONT)));
        assert_eq!(run.setup.view().stage, Stage::Center);
        for (at, values) in notices.into_iter().filter(|(at, _)| *at > center_ms) {
            assert!(
                kinds(run.feed(
                    at,
                    Input::MapQuality {
                        connection: host,
                        values
                    }
                ))
                .is_empty()
            );
            count += 1;
        }
        assert_eq!(count, expected_count);
        refine(&mut run, host);
        run.after(1, Input::Refined(host));
        assert_verdict(&mut run, expected);
    }
}
