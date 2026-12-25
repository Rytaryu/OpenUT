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
    reject_layer: Cell<bool>,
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
            OverlayCommand::CreateNotice { .. } => Ok(Some(CreatedOverlay::Notice {
                handle: HANDLE,
                layer_error: self.reject_layer.get().then(|| "order rejected".into()),
            })),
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

fn standby() -> Notice {
    Notice {
        channel: Some(Channel::Vr),
        ..notice(RuleId::N2)
    }
}

/// Stands for the battery percentage in the drawn image of a standby notice.
const STANDBY: u8 = 200;

fn draw(image: &NoticeImage) -> io::Result<pixels::Image> {
    let width = if image.half_size { 1 } else { 2 };
    let percent = match image.text.mark() {
        pixels::Mark::Battery(percent) => percent.unwrap(),
        pixels::Mark::Power => STANDBY,
    };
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
                sort_order: u32::MAX,
                visible_in_dashboard: true,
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
fn only_vr_pushes_are_drawn_and_old_connection_work_is_cleared() {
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
        notice(RuleId::N2),
        Notice {
            push: false,
            ..standby()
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
    let text = VrText::from_notice(&notice).unwrap();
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

#[test]
fn standby_copy_keeps_its_phrases_and_has_every_glyph() {
    let mut notice = standby();
    notice.other_count = 2;
    let text = VrText::from_notice(&notice).unwrap();
    let (headline, action) = text.phrases();
    assert_eq!(
        headline,
        [
            "トラッカー2",
            "（…0001）",
            "の接続が",
            "切れました",
            "（ほか2件）"
        ]
    );
    assert_eq!(action, ["電源ボタンを押して、", "電源を入れてください"]);
    assert_eq!(text.mark(), pixels::Mark::Power);
    notice.target.serial_tail = None;
    for host in [false, true] {
        notice.target.host = host;
        for notice in [&notice, &battery(100)] {
            let text = VrText::from_notice(notice).unwrap();
            let (headline, action) = text.phrases();
            for character in headline.iter().chain(&action).flat_map(|line| line.chars()) {
                assert!(pixels::REQUIRED.contains(character), "{character}");
            }
        }
    }
}

#[test]
fn a_notice_of_another_kind_waits_until_the_visible_one_expires() {
    let kinds = [(battery(19), 19), (standby(), STANDBY)];
    for ((first, first_image), (second, second_image)) in [
        (kinds[0].clone(), kinds[1].clone()),
        (kinds[1].clone(), kinds[0].clone()),
    ] {
        let mut overlay = NoticeOverlay::new(SHOW_FOR);
        let client = FakeClient::default();
        client.connect(1);
        let now = Instant::now();
        overlay.push(&first);
        show(&mut overlay, &client, now);
        assert_eq!(client.take_commands()[1], image(2, first_image));

        overlay.push(&second);
        let deadline = now + SHOW_FOR;
        for at in [now, now + SHOW_FOR / 2, deadline - Duration::from_millis(1)] {
            show(&mut overlay, &client, at);
            assert!(client.take_commands().is_empty());
        }
        show(&mut overlay, &client, deadline);
        assert_eq!(
            client.take_commands(),
            [
                image(2, second_image),
                OverlayCommand::Show { handle: HANDLE }
            ]
        );
        tick(
            &mut overlay,
            &client,
            deadline + SHOW_FOR - Duration::from_millis(1),
        );
        assert!(client.take_commands().is_empty());
        tick(&mut overlay, &client, deadline + SHOW_FOR);
        assert_eq!(
            client.take_commands(),
            [OverlayCommand::Hide { handle: HANDLE }]
        );
    }
}

#[test]
fn a_waiting_standby_is_shown_before_a_waiting_battery_notice() {
    let mut overlay = NoticeOverlay::new(SHOW_FOR);
    let client = FakeClient::default();
    client.connect(1);
    let now = Instant::now();
    overlay.push(&battery(19));
    overlay.push(&standby());
    overlay.push(&battery(18));
    let mut shown = Vec::new();
    for step in 0..3 {
        show(&mut overlay, &client, now + SHOW_FOR * step);
        shown.extend(
            client
                .take_commands()
                .into_iter()
                .filter(|command| matches!(command, OverlayCommand::SetImage { .. })),
        );
        assert_eq!(shown.len(), step as usize + 1);
    }
    assert_eq!(shown, [image(2, STANDBY), image(2, 19), image(2, 18)]);
}

#[test]
fn a_rejected_layer_setting_is_reported_once_and_the_notice_still_shows() {
    let mut overlay = NoticeOverlay::new(SHOW_FOR);
    let client = FakeClient::default();
    client.reject_layer.set(true);
    let now = Instant::now();
    let mut warnings = Vec::new();
    for epoch in [1, 2] {
        client.connect(epoch);
        tick(&mut overlay, &client, now);
        overlay.push(&standby());
        for _ in 0..4 {
            tick(&mut overlay, &client, now);
            warnings.extend(overlay.take_layer_warning());
        }
        assert_eq!(
            client.take_commands()[1..],
            [image(2, STANDBY), OverlayCommand::Show { handle: HANDLE }]
        );
    }
    assert_eq!(
        warnings,
        ["VR 内の通知をほかの画面より手前に表示する設定ができませんでした（order rejected）。"]
    );
}
