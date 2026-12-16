use crate::calib_flow::devices::{
    CalibrationDevice, CalibrationDeviceKind, CalibrationDeviceState,
};
use crate::run::calibration_poll;

use super::*;

#[test]
fn lazy_display_replay_preserves_overlay_commands_times_and_image_inputs_after_reconnect() {
    for count in [3, 5] {
        let eager = replay(count, false);
        let lazy = replay(count, true);
        assert_eq!(
            lazy.0, eager.0,
            "command kinds, order, bytes, epochs and times"
        );
        assert_eq!(lazy.1, eager.1, "image inputs and rendering times");
        assert!(!lazy.1.is_empty());
        assert!(
            lazy.1
                .iter()
                .any(|(at, _, _, _, _)| *at == Duration::from_millis(429))
        );
        assert!(lazy.0.iter().all(|(at, _, _)| {
            *at < Duration::from_millis(231) || *at >= Duration::from_millis(297)
        }));
    }
}

type Commands = Vec<(Duration, u64, OverlayCommand)>;
type Frames = Vec<(Duration, CalibrationView, u64, u64, bool)>;

fn replay(count: usize, lazy: bool) -> (Commands, Frames) {
    let mut board = BoardOverlay::default();
    let mut vr = MockOverlay::default();
    let mut current = view(CalibrationStatus::Needed);
    let mut next = Duration::ZERO;
    let mut commands = Vec::new();
    for at_ms in 0..=500 {
        let now = Duration::from_millis(at_ms);
        let state = if at_ms < 33 || (231..297).contains(&at_ms) {
            ClientState::default()
        } else {
            connected(if at_ms < 231 { 1 } else { 2 })
        };
        let eager = (!lazy).then(|| cards(count, at_ms));
        if !calibration_poll::due(&mut next, now) || at_ms < 17 {
            continue;
        }
        let built = if lazy {
            calibration_poll::devices(state.connected, true, || cards(count, at_ms))
        } else {
            eager
        };
        if let Some(devices) = built {
            current.devices = devices;
        }
        // Device data must already be installed before the real board's update.
        if state.connected {
            assert_eq!(current.devices, cards(count, at_ms));
        }
        let previous_commands = vr.attempts.len();
        vr.tick_at(&mut board, now, state.connected, state, current)
            .unwrap();
        if vr.attempts.len() != previous_commands {
            let (epoch, command) = vr.last().clone();
            commands.push((now, epoch, command.clone()));
            let response = match command {
                OverlayCommand::CreateDashboard { .. } => {
                    Ok(Some(CreatedOverlay::Dashboard(HANDLES)))
                }
                _ => Ok(None),
            };
            vr.respond(response);
        }
    }
    (commands, vr.frames)
}

fn cards(count: usize, at_ms: u64) -> crate::calib_flow::devices::CalibrationDevices {
    let mut devices = crate::calib_flow::devices::CalibrationDevices::default();
    for (index, tracker) in devices.trackers.iter_mut().take(count).enumerate() {
        *tracker = Some(CalibrationDevice {
            kind: CalibrationDeviceKind::Tracker,
            id: Some(index as u32),
            state: if index == 0 && at_ms >= 300 {
                CalibrationDeviceState::Fault
            } else {
                CalibrationDeviceState::Tracking
            },
            moving: false,
        });
    }
    devices
}
