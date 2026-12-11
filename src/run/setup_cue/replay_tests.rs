//! Replay the recorded recovery that starts the next area in the same update.

use std::collections::VecDeque;

use openut_core::event::PoseStatus;
use openut_dongle::record::TrackerLabel;
use openut_runtime::setup::{
    MapReport, Setup, SetupConfig, SetupConnection, SetupGate, SetupInput, SetupOutput, Stage,
};
use openut_runtime::{ConnId, SendOutcome, Slot, Target};
use openut_space::Quat;

use super::{SetupCue, SetupCues};

fn feed(
    setup: &mut Setup,
    cues: &mut SetupCues,
    at_ms: u64,
    input: SetupInput,
    played: &mut Vec<(u64, SetupCue)>,
) {
    let mut inputs = VecDeque::from([input]);
    while let Some(input) = inputs.pop_front() {
        let before = setup.view();
        let outputs = setup.apply(at_ms, input);
        cues.emit(at_ms, before, setup.view(), |cue| played.push((at_ms, cue)));
        for output in outputs {
            if let SetupOutput::Send(send) = output {
                // The replay acknowledges intents without opening a device.
                inputs.push_back(SetupInput::SendResult {
                    seq: send.seq,
                    outcome: SendOutcome::Sent,
                });
            }
        }
    }
}

#[test]
fn recorded_recovery_that_keeps_the_turn_plays_only_the_new_area_cue() {
    let poses: Vec<_> =
        include_str!("../../../tests/fixtures/dongle/k6-setup-2026-12-06/host-pose.csv")
            .lines()
            .skip(1)
            .map(|line| {
                let columns: Vec<_> = line.split(',').collect();
                let at_ms = (columns[0].parse::<f64>().unwrap() * 1_000.0).round() as u64;
                let value = |index: usize| columns[index].parse::<f64>().unwrap();
                let orientation = Quat::new(value(2), value(3), value(4), value(5))
                    .normalized()
                    .unwrap();
                let status = match columns[1].parse::<u8>().unwrap() & 15 {
                    2 => PoseStatus::Ok,
                    3 => PoseStatus::Lost,
                    4 => PoseStatus::RecentlyLost,
                    value => PoseStatus::Other(i64::from(value)),
                };
                (at_ms, orientation, status)
            })
            .collect();
    let center = poses.iter().find(|row| row.0 == 116_725).unwrap().1;
    let host = SetupConnection {
        target: Target {
            slot: Slot::new(0).unwrap(),
            label: TrackerLabel('A'),
        },
        conn: ConnId(1),
    };
    let pose = |orientation, status| SetupInput::Pose {
        connection: host,
        status,
        orientation: Some(orientation),
    };
    let mut setup = Setup::new(SetupConfig {
        settle_ms: 2,
        ..SetupConfig::default()
    });
    let mut cues = SetupCues::default();
    let mut played = Vec::new();
    for (at_ms, input) in [
        (
            0,
            SetupInput::Gate(SetupGate {
                feature_enabled: true,
                dongle_present: true,
                hub_running: false,
            }),
        ),
        (1, SetupInput::Connected(host)),
        (2, pose(center, PoseStatus::Ok)),
        (3, SetupInput::Start),
        (4, SetupInput::Button(host)),
        (
            5,
            SetupInput::Map {
                connection: host,
                report: MapReport::Status(2),
            },
        ),
        (6, pose(center, PoseStatus::Ok)),
        (8, SetupInput::Tick),
        (116_725, pose(center, PoseStatus::Ok)),
        (116_729, SetupInput::Button(host)),
    ] {
        feed(&mut setup, &mut cues, at_ms, input, &mut played);
    }
    assert_eq!(setup.view().stage, Stage::LowIntro);
    let mut combined = None;
    for (at_ms, orientation, status) in poses
        .into_iter()
        .filter(|row| (116_729..=208_928).contains(&row.0))
    {
        let before = setup.view();
        feed(
            &mut setup,
            &mut cues,
            at_ms,
            pose(orientation, status),
            &mut played,
        );
        let after = setup.view();
        if before.lost.is_some() && after.lost.is_none() && after.next_area_started {
            assert_eq!(combined.replace(at_ms), None);
        }
    }
    assert_eq!(combined, Some(182_341));
    let sounds_at_recovery: Vec<_> = played
        .into_iter()
        .filter_map(|(at, cue)| (at == combined.unwrap()).then_some(cue))
        .collect();
    assert_eq!(sounds_at_recovery, [SetupCue::AreaStarted]);
}
