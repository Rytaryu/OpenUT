use std::cell::Cell;

use openut_core::display::UserState;
use openut_core::state::Connection;

use crate::calib_flow::devices::{CalibrationDevices, TrackerDevice, TrackerRow};
use crate::steamvr::client::ClientState;

use super::*;

#[test]
fn absent_client_absent_board_and_disconnection_do_not_build_display_data() {
    for (client, board) in [
        (None, true),
        (Some(ClientState::default()), true),
        (Some(connected(1)), false),
    ] {
        let mut next = Duration::ZERO;
        let generated = Cell::new(0);
        for at_ms in 0..=99 {
            if due(&mut next, Duration::from_millis(at_ms)) {
                let data = client.and_then(|state| {
                    devices(state.connected, board, || {
                        generated.set(generated.get() + 1);
                        Vec::<TrackerRow>::new()
                    })
                });
                assert!(data.is_none());
            }
        }
        assert_eq!(generated.get(), 0);
        assert_eq!(next, Duration::from_millis(132));
    }
}

#[test]
fn the_exact_deadline_is_due_and_late_polls_do_not_catch_up() {
    let mut next = Duration::ZERO;
    let mut generated = Vec::new();
    for at_us in [0, 1, 32_999, 33_000, 33_001, 66_000, 500_000, 499_000] {
        if due(&mut next, Duration::from_micros(at_us)) {
            let _ = devices(true, true, || generated.push(at_us));
        }
    }
    assert_eq!(generated, [0, 33_000, 66_000, 500_000]);
    assert_eq!(next, Duration::from_millis(533));
}

#[test]
fn disconnected_polls_retain_previous_cards_until_the_first_reconnected_poll() {
    let mut next = Duration::ZERO;
    let mut current = CalibrationDevices::default();
    let mut generated = 0;
    let mut previous = None;
    for (at_ms, state) in [
        (0, connected(1)),
        (33, ClientState::default()),
        (66, connected(2)),
    ] {
        let now = Duration::from_millis(at_ms);
        assert!(due(&mut next, now));
        if let Some(data) = devices(state.connected, true, || {
            generated += 1;
            CalibrationDevices::build(&[], &rows(3, at_ms), &trackers(3, now), now)
        }) {
            current = data;
        }
        match at_ms {
            0 => previous = Some(current),
            33 => {
                assert_eq!(generated, 1);
                assert_eq!(current, previous.unwrap());
            }
            66 => {
                assert_eq!(generated, 2);
                assert_ne!(current, previous.unwrap());
            }
            _ => unreachable!(),
        }
    }
}

#[test]
fn three_and_five_tracker_replays_preserve_published_poll_times_and_payloads() {
    // Synthetic client events on the 1 ms main-loop clock. The retained client
    // disconnects between polls, then reconnects with a new epoch. Rows change
    // both between polls and on their deadlines.
    const CLIENT_EVENTS: &str = "0,0,0\n17,1,0\n33,1,1\n98,1,0\n132,2,1\n";
    for tracker_count in [3, 5] {
        let events: Vec<(u64, u64, bool)> = CLIENT_EVENTS
            .lines()
            .map(|line| {
                let fields: Vec<_> = line.split(',').collect();
                (
                    fields[0].parse().unwrap(),
                    fields[1].parse().unwrap(),
                    fields[2] == "1",
                )
            })
            .collect();
        let mut event = 0;
        let mut client = None;
        let mut eager_next = Duration::ZERO;
        let mut lazy_next = Duration::ZERO;
        let mut generated = 0;
        let mut eager_generated = 0;
        let mut published = Vec::new();
        for at_ms in 0..=232 {
            while let Some(&(at, epoch, connected)) = events.get(event) {
                if at > at_ms {
                    break;
                }
                client = (epoch != 0).then_some(ClientState {
                    connected,
                    connection_epoch: epoch,
                    fingerprint: None,
                    ..ClientState::default()
                });
                event += 1;
            }
            let now = Duration::from_millis(at_ms);
            eager_generated += 1;
            let eager_rows = rows(tracker_count, at_ms);
            let eager = if now < eager_next {
                None
            } else {
                eager_next = now.saturating_add(Duration::from_millis(33));
                client.filter(|state| state.connected).map(|state| {
                    (
                        state.connection_epoch,
                        CalibrationDevices::build(
                            &[],
                            &eager_rows,
                            &trackers(tracker_count, now),
                            now,
                        ),
                    )
                })
            };
            let lazy = if due(&mut lazy_next, now) {
                client.and_then(|state| {
                    devices(state.connected, true, || {
                        generated += 1;
                        (
                            state.connection_epoch,
                            CalibrationDevices::build(
                                &[],
                                &rows(tracker_count, at_ms),
                                &trackers(tracker_count, now),
                                now,
                            ),
                        )
                    })
                })
            } else {
                None
            };
            assert_eq!(lazy, eager, "{tracker_count} trackers at {at_ms} ms");
            assert_eq!(lazy_next, eager_next);
            if let Some((epoch, data)) = lazy {
                published.push((at_ms, epoch, data));
            }
        }
        assert_eq!(eager_generated, 233);
        assert_eq!(generated, 6);
        assert_eq!(
            published
                .iter()
                .map(|(at, epoch, _)| (*at, *epoch))
                .collect::<Vec<_>>(),
            [(33, 1), (66, 1), (132, 2), (165, 2), (198, 2), (231, 2)]
        );
        assert_ne!(published[0].2, published[1].2);
        assert_ne!(published[1].2, published[2].2);
        assert_eq!(
            published[2].2.trackers.iter().flatten().count(),
            tracker_count - 1
        );
        assert_eq!(
            published[5].2.trackers.iter().flatten().count(),
            tracker_count
        );
    }
}

fn connected(epoch: u64) -> ClientState {
    ClientState {
        connected: true,
        connection_epoch: epoch,
        fingerprint: None,
        ..ClientState::default()
    }
}

fn rows(count: usize, at_ms: u64) -> Vec<TrackerRow> {
    (0..count)
        .filter(|index| !(*index == count - 1 && (100..166).contains(&at_ms)))
        .map(|index| TrackerRow {
            serial: None,
            slot: Some(index as u8),
            connection: Connection::Dongle,
            standby: index == 0 && (34..100).contains(&at_ms),
            state: Some(if index == 1 && (32..34).contains(&at_ms) {
                UserState::Fault
            } else {
                UserState::Ok
            }),
        })
        .collect()
}

fn trackers(count: usize, now: Duration) -> Vec<TrackerDevice> {
    (0..count)
        .filter(|index| !(*index == count - 1 && (100..166).contains(&now.as_millis())))
        .map(|index| TrackerDevice {
            device: index as u32,
            serial: None,
            slot: Some(index as u8),
            name_number: (index + 1) as u64,
            connected: true,
            last_pose_at: now,
            tracking_state: 2,
            moving: index == 0,
        })
        .collect()
}
