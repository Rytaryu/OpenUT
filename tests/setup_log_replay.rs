//! Exercise the setup log contract through a complete chronological synthetic run.

use openut_core::event::PoseStatus;
use openut_dongle::record::TrackerLabel;
use openut_runtime::setup::scan::{AreaQuality, ProgressMode, ScanConfig, ScanSettings};
use openut_runtime::setup::{
    AreaOutcome, MapReport, QueueReason, SaveReason, Saving, Setup, SetupConfig, SetupConnection,
    SetupGate, SetupInput, SetupLog, SetupLogKind, SetupOutput, SetupSend, SetupSendKind, Stage,
    StartProgress,
};
use openut_runtime::{ConnId, SendOutcome, Slot, Target};
use openut_space::Quat;

const FRONT: Quat = Quat::new(
    std::f64::consts::FRAC_1_SQRT_2,
    -std::f64::consts::FRAC_1_SQRT_2,
    0.0,
    0.0,
);

struct Replay {
    setup: Setup,
    at_ms: u64,
    logs: Vec<SetupLog>,
    sends: Vec<SetupSend>,
}

impl Replay {
    fn feed(&mut self, delay_ms: u64, input: SetupInput) {
        self.at_ms += delay_ms;
        let mut outputs = self.setup.apply(self.at_ms, input);
        loop {
            let mut acknowledgements = Vec::new();
            for output in outputs {
                match output {
                    SetupOutput::Log(row) => self.logs.push(*row),
                    SetupOutput::Send(send) => {
                        self.sends.push(send);
                        acknowledgements.push(send.seq);
                    }
                    _ => {}
                }
            }
            if acknowledgements.is_empty() {
                break;
            }
            outputs = Vec::new();
            for seq in acknowledgements {
                self.at_ms += 1;
                outputs.extend(self.setup.apply(
                    self.at_ms,
                    SetupInput::SendResult {
                        seq,
                        outcome: SendOutcome::Sent,
                    },
                ));
            }
        }
    }
}

#[test]
fn complete_setup_logs_all_areas_marks_commands_and_save_without_per_pose_rows() {
    let config = SetupConfig {
        scan: ScanConfig::try_from(ScanSettings {
            progress: ProgressMode::Button,
            high_next: std::time::Duration::from_millis(2),
            ..ScanSettings::default()
        })
        .expect("valid synthetic button settings"),
        settle_ms: 2,
        intro_ms: 2,
        refine_wait_ms: 2,
        save_delay_ms: 2,
        ..SetupConfig::default()
    };
    let host = SetupConnection {
        target: Target {
            slot: Slot::new(0).unwrap(),
            label: TrackerLabel('A'),
        },
        conn: ConnId(1),
    };
    let pose = SetupInput::Pose {
        connection: host,
        status: PoseStatus::Ok,
        orientation: Some(FRONT),
    };
    let mut replay = Replay {
        setup: Setup::new(config),
        at_ms: 0,
        logs: Vec::new(),
        sends: Vec::new(),
    };
    replay.feed(
        0,
        SetupInput::Gate(SetupGate {
            feature_enabled: true,
            dongle_present: true,
            hub_running: false,
        }),
    );
    replay.feed(1, SetupInput::Connected(host));
    replay.feed(1, pose);
    let begun_ms = replay.at_ms + 1;
    replay.feed(1, SetupInput::Start);
    replay.feed(1, SetupInput::Button(host));
    replay.feed(
        1,
        SetupInput::Map {
            connection: host,
            report: MapReport::Status(2),
        },
    );
    replay.feed(1, pose);
    replay.feed(2, SetupInput::Tick);
    assert_eq!(replay.setup.view().stage, Stage::Center);
    replay.feed(1, SetupInput::Button(host));
    replay.feed(2, SetupInput::Tick);
    assert_eq!(replay.setup.view().stage, Stage::LowScan);

    let quiet_logs = replay.logs.len();
    let quiet_sends = replay.sends.len();
    for _ in 0..100 {
        replay.feed(1, pose);
    }
    assert_eq!(
        replay.logs.len(),
        quiet_logs,
        "ordinary poses must not add log rows"
    );
    assert_eq!(replay.sends.len(), quiet_sends);

    for area in 0..8 {
        assert_eq!(replay.setup.view().area.unwrap().index, area);
        replay.feed(1, SetupInput::Button(host));
        if area == 3 {
            assert_eq!(replay.setup.view().stage, Stage::HighIntro);
            replay.feed(2, SetupInput::Tick);
            assert_eq!(replay.setup.view().stage, Stage::HighScan);
        } else if area != 7 {
            replay.feed(1, SetupInput::Tick);
        }
    }
    assert_eq!(replay.setup.view().stage, Stage::Refining);
    replay.feed(2, SetupInput::Tick);
    assert_eq!(replay.setup.view().stage, Stage::Result);
    replay.feed(2, SetupInput::Tick);
    assert_eq!(replay.setup.view().stage, Stage::Saving);
    replay.feed(
        1,
        SetupInput::Map {
            connection: host,
            report: MapReport::Status(1),
        },
    );
    assert_eq!(replay.setup.view().stage, Stage::Done);
    assert_eq!(replay.setup.view().saving, Some(Saving::Saved));
    assert_eq!(replay.setup.view().areas, [AreaOutcome::Done; 8]);

    assert_eq!(
        replay
            .logs
            .iter()
            .filter_map(|row| match &row.kind {
                SetupLogKind::Started(settings) => Some(**settings),
                _ => None,
            })
            .collect::<Vec<_>>(),
        [config],
    );
    assert_eq!(
        replay
            .logs
            .iter()
            .filter_map(|row| match row.kind {
                SetupLogKind::StartProgress(progress) => Some(progress),
                _ => None,
            })
            .collect::<Vec<_>>(),
        [
            StartProgress::MappingResult(SendOutcome::Sent),
            StartProgress::MapMarker(MapReport::Status(2)),
            StartProgress::TrackingStarted,
            StartProgress::Settled,
        ],
    );
    assert_eq!(
        replay
            .logs
            .iter()
            .filter_map(|row| match row.kind {
                SetupLogKind::CenterButton {
                    accepted,
                    tracked,
                    angle_tenths,
                } => Some((accepted, tracked, angle_tenths)),
                _ => None,
            })
            .collect::<Vec<_>>(),
        [(true, true, Some(0))],
    );
    let stages = replay
        .logs
        .iter()
        .filter_map(|row| match row.kind {
            SetupLogKind::StageChanged {
                from,
                to,
                failure,
                cancelled,
                ..
            } => {
                assert_eq!(failure, None);
                assert!(!cancelled);
                Some((from, to))
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    let expected = [
        Stage::Idle,
        Stage::Identify,
        Stage::Starting,
        Stage::Center,
        Stage::LowIntro,
        Stage::LowScan,
        Stage::HighIntro,
        Stage::HighScan,
        Stage::Refining,
        Stage::Result,
        Stage::Saving,
        Stage::Done,
    ];
    assert_eq!(
        stages,
        expected
            .windows(2)
            .map(|pair| (pair[0], pair[1]))
            .collect::<Vec<_>>()
    );

    let starts = replay
        .logs
        .iter()
        .filter_map(|row| match row.kind {
            SetupLogKind::AreaStarted { area, .. } => Some(area),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(starts, (0..8).collect::<Vec<_>>());
    assert_eq!(
        replay
            .logs
            .iter()
            .filter(|row| matches!(row.kind, SetupLogKind::Mark { .. }))
            .count(),
        64
    );
    for area in 0..8 {
        let marks = replay
            .logs
            .iter()
            .filter_map(|row| match row.kind {
                SetupLogKind::Mark {
                    area: found,
                    direction,
                    count,
                    total,
                    ..
                } if found == area => Some((direction, count, total)),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(
            marks,
            (0..8)
                .map(|index| (index % 4, index / 4 + 1, index + 1))
                .collect::<Vec<_>>()
        );
    }
    let finishes = replay
        .logs
        .iter()
        .filter_map(|row| match row.kind {
            SetupLogKind::AreaFinished {
                area,
                outcome,
                marks,
                quality,
                lost_ms,
                loss_count,
                ..
            } => {
                assert_eq!(outcome, AreaOutcome::Done);
                assert_eq!(marks, [2; 4]);
                assert_eq!(quality, AreaQuality::Unknown);
                assert_eq!((lost_ms, loss_count), (0, 0));
                Some(area)
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(finishes, starts);
    assert_eq!(
        replay
            .logs
            .iter()
            .filter_map(|row| match row.kind {
                SetupLogKind::Queued { command, reason } => Some((command, reason)),
                _ => None,
            })
            .collect::<Vec<_>>(),
        [
            (SetupSendKind::SetCenter, QueueReason::CenterAccepted),
            (SetupSendKind::StartLowScan, QueueReason::FirstDirections),
            (SetupSendKind::StartHighScan, QueueReason::FirstDirections),
            (SetupSendKind::EndScan, QueueReason::AllAreasFinished),
            (SetupSendKind::SaveMap, QueueReason::SaveDelay),
        ]
    );
    assert_eq!(
        replay
            .sends
            .iter()
            .map(|send| {
                assert_eq!(send.connection, host);
                send.kind
            })
            .filter(|kind| matches!(
                kind,
                SetupSendKind::SetCenter
                    | SetupSendKind::StartLowScan
                    | SetupSendKind::StartHighScan
                    | SetupSendKind::EndScan
                    | SetupSendKind::SaveMap
            ))
            .collect::<Vec<_>>(),
        [
            SetupSendKind::SetCenter,
            SetupSendKind::StartLowScan,
            SetupSendKind::StartHighScan,
            SetupSendKind::EndScan,
            SetupSendKind::SaveMap
        ],
    );
    assert_eq!(
        replay
            .logs
            .iter()
            .filter_map(|row| match row.kind {
                SetupLogKind::SaveResult {
                    report,
                    reason,
                    missing_criteria,
                } => Some((report, reason, missing_criteria)),
                _ => None,
            })
            .collect::<Vec<_>>(),
        [(
            Some(MapReport::Status(1)),
            SaveReason::MapReport,
            [false; 4]
        )]
    );
    assert!(
        replay
            .logs
            .windows(2)
            .all(|pair| pair[0].at_ms <= pair[1].at_ms)
    );
    for row in &replay.logs {
        assert_eq!(row.elapsed_ms, row.at_ms - begun_ms);
        let line = row.to_string();
        assert!(line.starts_with(&format!(
            "setup: at_ms={} elapsed_ms={}",
            row.at_ms, row.elapsed_ms
        )));
        for private_field in [
            "serial",
            "address",
            "password",
            "orientation",
            "ConnId",
            "Quat",
        ] {
            assert!(
                !line.contains(private_field),
                "unexpected field {private_field}"
            );
        }
    }
}
