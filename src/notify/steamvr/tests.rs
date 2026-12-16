use std::cell::{Cell, RefCell};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::sync::mpsc;

use openut_core::engine::Output;
use openut_core::rules::Step;
use openut_core::time::LogTime;

use crate::config::WatchConfig;
use crate::paths::TestDirectory;
use crate::source_fs::FsLogSource;
use crate::watcher::Watcher;

use super::super::message::tests::notice;
use super::*;

const HANDLE: u64 = 17;
const SHOW_FOR: Duration = Duration::from_secs(10);

#[derive(Default)]
struct FakeClient {
    state: Cell<ClientState>,
    commands: RefCell<Vec<OverlayCommand>>,
    refuse_next: Cell<bool>,
    reject_full_image: Cell<bool>,
}

impl FakeClient {
    fn connect(&self, epoch: u64) {
        self.state.set(ClientState {
            connected: true,
            connection_epoch: epoch,
            ..ClientState::default()
        });
    }

    fn take_commands(&self) -> Vec<OverlayCommand> {
        self.commands.take()
    }
}

impl OverlayClient for FakeClient {
    fn state(&self) -> ClientState {
        self.state.get()
    }

    fn submit(
        &self,
        epoch: u64,
        command: OverlayCommand,
    ) -> Result<Receiver<OverlayResult>, OverlayCommand> {
        assert!(self.state().connected);
        assert_eq!(epoch, self.state().connection_epoch);
        if self.refuse_next.replace(false) {
            return Err(command);
        }
        let reply = match &command {
            OverlayCommand::CreateNotice { .. } => Ok(Some(CreatedOverlay::Notice(HANDLE))),
            OverlayCommand::SetImage { width: 2, .. } if self.reject_full_image.get() => {
                Err("full image rejected".into())
            }
            _ => Ok(None),
        };
        self.commands.borrow_mut().push(command);
        let (tx, rx) = mpsc::sync_channel(1);
        tx.send(reply).unwrap();
        Ok(rx)
    }
}

fn battery(percent: u8) -> Notice {
    Notice {
        channel: Some(Channel::Vr),
        battery_percent: Some(percent),
        ..notice(RuleId::B1)
    }
}

fn draw(image: &NoticeImage) -> io::Result<pixels::Image> {
    let width = if image.half_size { 1 } else { 2 };
    let (_, percent) = image
        .battery
        .as_ref()
        .unwrap()
        .headline
        .rsplit_once("残り")
        .unwrap();
    let percent: u8 = percent.strip_suffix("%）").unwrap().parse().unwrap();
    Ok(pixels::Image {
        width,
        height: 1,
        rgba: vec![percent; width as usize * 4],
    })
}

fn image(width: u32, percent: u8) -> OverlayCommand {
    OverlayCommand::SetImage {
        handle: HANDLE,
        width,
        height: 1,
        rgba: vec![percent; width as usize * 4],
    }
}

fn tick(overlay: &mut NoticeOverlay, client: &FakeClient, now: Instant) {
    overlay.update(client, now, draw).unwrap();
}

fn show(overlay: &mut NoticeOverlay, client: &FakeClient, now: Instant) {
    for _ in 0..4 {
        tick(overlay, client, now);
    }
}

#[test]
fn replaces_a_notice_and_hides_ten_seconds_after_the_replacement() {
    let mut overlay = NoticeOverlay::new(SHOW_FOR);
    let client = FakeClient::default();
    client.connect(1);
    let now = Instant::now();

    overlay.push(&battery(19));
    show(&mut overlay, &client, now);
    assert_eq!(
        client.take_commands(),
        [
            OverlayCommand::CreateNotice {
                key: "openut.battery".into(),
                name: "OpenUT".into(),
                width_m: 0.56,
                transform: HMD_TRANSFORM,
            },
            image(2, 19),
            OverlayCommand::Show { handle: HANDLE },
        ]
    );

    let next = now + Duration::from_secs(3);
    overlay.push(&battery(14));
    show(&mut overlay, &client, next);
    assert_eq!(
        client.take_commands(),
        [image(2, 14), OverlayCommand::Show { handle: HANDLE }]
    );
    let deadline = next + SHOW_FOR;
    tick(&mut overlay, &client, deadline - Duration::from_millis(1));
    assert!(client.take_commands().is_empty());
    tick(&mut overlay, &client, deadline);
    assert_eq!(
        client.take_commands(),
        [OverlayCommand::Hide { handle: HANDLE }]
    );
    tick(&mut overlay, &client, deadline + SHOW_FOR);
    assert!(client.take_commands().is_empty());

    overlay.shutdown(&client);
    assert_eq!(
        client.take_commands(),
        [OverlayCommand::Destroy { handle: HANDLE }]
    );
}

#[test]
fn displays_both_battery_notices_from_one_log_poll_in_order() {
    let scratch = TestDirectory::new().unwrap();
    let server = scratch.0.join("ViveTrackerServer_20261128.txt");
    let source = FsLogSource::new(&scratch.0);
    let config = WatchConfig {
        poll_ms: 20_000,
        lateness_ms: 0,
        ..WatchConfig::default()
    };
    let poll_ms = i64::try_from(config.poll_ms).unwrap();
    let mut watcher = Watcher::new(config);
    watcher.set_steamvr_running(true);

    let time = |ms| LogTime(1_795_824_000_000 + ms);
    let row = |ms, body: &str| format!("[{} +0 0x1 INFO Test] [1] {body}\n", time(ms));
    let battery_row = |ms, tracker, percent| {
        row(
            ms,
            &format!(
                "display index: {tracker}, device index: {tracker}, connected: 1, charging: 0, percentage: {percent}, map status: 6, map state: 2, is host: 0, bIsConnectedOnUSB: 0"
            ),
        )
    };
    let baseline = row(0, "Tracker Server Starts.")
        + &row(1_000, "Add new tracker: (2), connection type: 1")
        + &row(1_200, "Add new tracker: (3), connection type: 1")
        + &battery_row(1_500, 2, 25)
        + &battery_row(1_600, 3, 25);
    fs::write(&server, baseline).unwrap();
    assert!(!watcher.poll(&source, time(2_000), None).catching_up);
    let appended = battery_row(3_000, 2, 19) + &battery_row(15_000, 3, 18);
    OpenOptions::new()
        .append(true)
        .open(&server)
        .unwrap()
        .write_all(appended.as_bytes())
        .unwrap();

    let mut overlay = NoticeOverlay::new(SHOW_FOR);
    let client = FakeClient::default();
    client.connect(1);
    let batch = watcher.poll(&source, time(2_000 + poll_ms), None);
    let mut pushes = Vec::new();
    for result in batch.outputs {
        if let Output::Notice(notice) = result
            && notice.push
        {
            pushes.push((
                notice.rule,
                notice.channel,
                notice.battery_percent,
                notice.other_count,
            ));
            overlay.push(&notice);
        }
    }
    assert_eq!(
        pushes,
        [
            (RuleId::B1, Some(Channel::Vr), Some(19), 0),
            (RuleId::B1, Some(Channel::Vr), Some(18), 0),
        ]
    );

    let now = Instant::now();
    show(&mut overlay, &client, now);
    let first = client.take_commands();
    assert!(matches!(&first[0], OverlayCommand::CreateNotice { .. }));
    assert_eq!(
        first[1..],
        [image(2, 19), OverlayCommand::Show { handle: HANDLE }]
    );
    tick(
        &mut overlay,
        &client,
        now + SHOW_FOR - Duration::from_millis(1),
    );
    assert!(client.take_commands().is_empty());

    show(&mut overlay, &client, now + SHOW_FOR);
    assert_eq!(
        client.take_commands(),
        [image(2, 18), OverlayCommand::Show { handle: HANDLE }]
    );
    tick(
        &mut overlay,
        &client,
        now + SHOW_FOR * 2 - Duration::from_millis(1),
    );
    assert!(client.take_commands().is_empty());
    tick(&mut overlay, &client, now + SHOW_FOR * 2);
    assert_eq!(
        client.take_commands(),
        [OverlayCommand::Hide { handle: HANDLE }]
    );
}

#[test]
fn only_vr_battery_pushes_are_drawn_and_old_connection_work_is_cleared() {
    let mut overlay = NoticeOverlay::new(SHOW_FOR);
    let client = FakeClient::default();
    let now = Instant::now();

    overlay.push(&battery(19));
    overlay.push(&battery(17));
    tick(&mut overlay, &client, now);
    client.connect(1);
    tick(&mut overlay, &client, now);
    assert!(client.take_commands().is_empty());

    for unrelated in [
        notice(RuleId::B1),
        Notice {
            push: false,
            ..battery(19)
        },
        Notice {
            step: Step::Resolved,
            ..battery(19)
        },
        Notice {
            rule: RuleId::R4,
            ..battery(19)
        },
        Notice {
            rule: RuleId::R5,
            ..battery(19)
        },
    ] {
        overlay.push(&unrelated);
        tick(&mut overlay, &client, now);
    }
    assert!(client.take_commands().is_empty());

    overlay.push(&battery(19));
    overlay.push(&battery(16));
    tick(&mut overlay, &client, now);
    assert!(matches!(
        client.take_commands().as_slice(),
        [OverlayCommand::CreateNotice { .. }]
    ));
    client.connect(2);
    tick(&mut overlay, &client, now);
    assert!(client.take_commands().is_empty());

    overlay.push(&battery(18));
    show(&mut overlay, &client, now);
    client.take_commands();
    client.state.set(ClientState::default());
    overlay.shutdown(&client);
    tick(&mut overlay, &client, now + SHOW_FOR);
    assert!(client.take_commands().is_empty());
}

#[test]
fn failed_overlay_upload_is_retried_once_at_half_size() {
    let mut overlay = NoticeOverlay::new(SHOW_FOR);
    let client = FakeClient::default();
    client.connect(1);
    client.reject_full_image.set(true);
    let now = Instant::now();

    overlay.push(&battery(19));
    overlay.push(&battery(18));
    show(&mut overlay, &client, now);
    assert_eq!(
        client.take_commands()[1..],
        [
            image(2, 19),
            image(1, 19),
            OverlayCommand::Show { handle: HANDLE }
        ]
    );

    overlay.image_failed(1, HANDLE);
    assert!(overlay.update(&client, now, draw).is_err());
    tick(&mut overlay, &client, now);
    assert_eq!(
        client.take_commands(),
        [OverlayCommand::Hide { handle: HANDLE }]
    );
    client.reject_full_image.set(false);
    show(&mut overlay, &client, now);
    assert_eq!(
        client.take_commands(),
        [image(2, 18), OverlayCommand::Show { handle: HANDLE }]
    );
}

#[test]
fn asynchronous_image_failure_is_scoped_to_the_live_notice_overlay() {
    let mut overlay = NoticeOverlay::new(SHOW_FOR);
    let client = FakeClient::default();
    client.connect(4);
    let now = Instant::now();
    overlay.push(&battery(19));
    show(&mut overlay, &client, now);
    client.take_commands();

    overlay.image_failed(3, HANDLE);
    overlay.image_failed(4, HANDLE + 1);
    tick(&mut overlay, &client, now);
    assert!(client.take_commands().is_empty());

    overlay.image_failed(4, HANDLE);
    show(&mut overlay, &client, now);
    assert_eq!(
        client.take_commands(),
        [image(1, 19), OverlayCommand::Show { handle: HANDLE }]
    );
}

#[test]
fn a_full_worker_queue_does_not_force_another_render() {
    let mut overlay = NoticeOverlay::new(SHOW_FOR);
    let client = FakeClient::default();
    client.connect(1);
    let now = Instant::now();
    overlay.push(&battery(19));
    tick(&mut overlay, &client, now);
    client.take_commands();

    client.refuse_next.set(true);
    tick(&mut overlay, &client, now);
    assert!(client.take_commands().is_empty());
    overlay
        .update(&client, now, |_| panic!("rendered twice"))
        .unwrap();
    assert_eq!(client.take_commands(), [image(2, 19)]);
}

#[test]
fn overlay_copy_keeps_battery_percentage_and_grouped_count_intact() {
    let mut notice = battery(19);
    notice.other_count = 4;
    let text = BatteryText::from_notice(&notice).unwrap();
    let (headline, action) = text.phrases();
    assert_eq!(
        headline,
        [
            "トラッカー2",
            "（…0001）",
            "の電池が",
            "少なくなっています",
            "（残り19%）",
            "（ほか4件）"
        ]
    );
    assert_eq!(action, ["充電してください"]);
}

fn draw_card(image: &NoticeImage) -> io::Result<pixels::Image> {
    let width = if image.half_size { 1 } else { 2 };
    let marker = [
        u8::from(image.recalibration),
        image.battery.as_ref().and_then(|b| b.percent).unwrap_or(0),
        0,
        255,
    ];
    Ok(pixels::Image {
        width,
        height: 1,
        rgba: marker.repeat(width as usize),
    })
}

fn show_card(overlay: &mut NoticeOverlay, client: &FakeClient, now: Instant) {
    for _ in 0..4 {
        overlay.update(client, now, draw_card).unwrap();
    }
}

#[test]
fn either_visible_kind_combines_with_the_other_and_both_hide_after_redraw() {
    for battery_first in [true, false] {
        let mut overlay = NoticeOverlay::new(SHOW_FOR);
        let client = FakeClient::default();
        client.connect(1);
        let start = Instant::now();
        if battery_first {
            overlay.push(&battery(19));
        } else {
            overlay.push_recalibration();
        }
        show_card(&mut overlay, &client, start);
        client.take_commands();
        let redraw = start + Duration::from_secs(3);
        if battery_first {
            overlay.push_recalibration();
        } else {
            overlay.push(&battery(19));
        }
        show_card(&mut overlay, &client, redraw);
        let commands = client.take_commands();
        assert!(
            matches!(&commands[0], OverlayCommand::SetImage { rgba, .. } if rgba == &[1,19,0,255,1,19,0,255])
        );
        assert!(overlay.visible.as_ref().unwrap().image.recalibration);
        assert_eq!(overlay.visible.as_ref().unwrap().shown_at, redraw);
        overlay
            .update(
                &client,
                redraw + SHOW_FOR - Duration::from_millis(1),
                draw_card,
            )
            .unwrap();
        assert!(client.take_commands().is_empty());
        overlay
            .update(&client, redraw + SHOW_FOR, draw_card)
            .unwrap();
        assert_eq!(
            client.take_commands(),
            [OverlayCommand::Hide { handle: HANDLE }]
        );
    }
}

#[test]
fn new_battery_preserves_visible_recalibration_but_never_revives_an_expired_one() {
    let mut overlay = NoticeOverlay::new(SHOW_FOR);
    let client = FakeClient::default();
    client.connect(1);
    let start = Instant::now();
    overlay.push_recalibration();
    show_card(&mut overlay, &client, start);
    overlay.push(&battery(19));
    show_card(&mut overlay, &client, start + Duration::from_secs(2));
    overlay.push(&battery(9));
    show_card(&mut overlay, &client, start + Duration::from_secs(3));
    assert!(overlay.visible.as_ref().unwrap().image.recalibration);
    assert_eq!(
        overlay
            .visible
            .as_ref()
            .unwrap()
            .image
            .battery
            .as_ref()
            .unwrap()
            .percent,
        Some(9)
    );
    overlay.push(&battery(8));
    show_card(&mut overlay, &client, start + Duration::from_secs(13));
    assert!(!overlay.visible.as_ref().unwrap().image.recalibration);
    assert_eq!(
        overlay
            .visible
            .as_ref()
            .unwrap()
            .image
            .battery
            .as_ref()
            .unwrap()
            .percent,
        Some(8)
    );
}

#[test]
fn cancelling_pending_recalibration_at_every_async_stage_keeps_it_hidden() {
    for ticks_before_cancel in 0..=3 {
        let mut overlay = NoticeOverlay::new(SHOW_FOR);
        let client = FakeClient::default();
        client.connect(1);
        let now = Instant::now();
        overlay.push_recalibration();
        for _ in 0..ticks_before_cancel {
            overlay.update(&client, now, draw_card).unwrap();
        }
        overlay.cancel_pending_recalibration();
        show_card(&mut overlay, &client, now);
        assert!(overlay.visible.is_none());
        let commands = client.take_commands();
        if ticks_before_cancel < 3 {
            assert!(
                !commands
                    .iter()
                    .any(|c| matches!(c, OverlayCommand::Show { .. }))
            );
        } else {
            assert!(matches!(commands.last(), Some(OverlayCommand::Hide { .. })));
        }
    }
}

#[test]
fn cancelling_an_inflight_combined_card_preserves_the_battery() {
    let mut overlay = NoticeOverlay::new(SHOW_FOR);
    let client = FakeClient::default();
    client.connect(1);
    let now = Instant::now();
    overlay.push(&battery(17));
    show_card(&mut overlay, &client, now);
    overlay.push_recalibration();
    overlay.update(&client, now, draw_card).unwrap();
    overlay.cancel_pending_recalibration();
    show_card(&mut overlay, &client, now);
    let image = &overlay.visible.as_ref().unwrap().image;
    assert!(!image.recalibration);
    assert_eq!(image.battery.as_ref().unwrap().percent, Some(17));
}

#[test]
fn a_new_recalibration_episode_refreshes_an_already_visible_card() {
    let mut overlay = NoticeOverlay::new(SHOW_FOR);
    let client = FakeClient::default();
    client.connect(1);
    let start = Instant::now();
    let mut gate = recalibration::RecalibrationNotice::default();
    assert!(gate.observe(true, false, Some(1), false, Some(true)));
    overlay.push_recalibration();
    show_card(&mut overlay, &client, start);
    assert!(!gate.observe(false, false, Some(1), false, Some(true)));
    assert!(gate.observe(true, false, Some(1), false, Some(true)));
    overlay.push_recalibration();
    let later = start + Duration::from_secs(2);
    client.take_commands();
    show_card(&mut overlay, &client, later);
    assert_eq!(overlay.visible.as_ref().unwrap().shown_at, later);
    assert!(
        client
            .take_commands()
            .iter()
            .any(|c| matches!(c, OverlayCommand::Show { .. }))
    );
}

#[test]
fn combined_image_failure_keeps_both_kinds_when_retried_at_half_size() {
    let mut overlay = NoticeOverlay::new(SHOW_FOR);
    let client = FakeClient::default();
    client.connect(1);
    let now = Instant::now();
    overlay.push(&battery(15));
    show_card(&mut overlay, &client, now);
    client.reject_full_image.set(true);
    overlay.push_recalibration();
    show_card(&mut overlay, &client, now);
    let image = &overlay.visible.as_ref().unwrap().image;
    assert!(image.half_size && image.recalibration);
    assert_eq!(image.battery.as_ref().unwrap().percent, Some(15));
}

#[test]
fn cancelling_a_new_episode_does_not_refresh_the_older_visible_episode() {
    for ticks in [0, 1, 2] {
        let mut overlay = NoticeOverlay::new(SHOW_FOR);
        let client = FakeClient::default();
        client.connect(1);
        let start = Instant::now();
        overlay.push_recalibration();
        show_card(&mut overlay, &client, start);
        let later = start + Duration::from_secs(2);
        overlay.push_recalibration();
        for _ in 0..ticks {
            overlay.update(&client, later, draw_card).unwrap();
        }
        overlay.cancel_pending_recalibration();
        show_card(&mut overlay, &client, later);
        assert_eq!(overlay.visible.as_ref().unwrap().shown_at, start);
        client.take_commands();
        overlay
            .update(&client, start + SHOW_FOR, draw_card)
            .unwrap();
        assert_eq!(
            client.take_commands(),
            [OverlayCommand::Hide { handle: HANDLE }]
        );
    }
}
