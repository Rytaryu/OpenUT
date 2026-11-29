use std::cell::{Cell, RefCell};
use std::sync::mpsc;

use openut_core::rules::Step;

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
    let (_, percent) = image.text.headline.rsplit_once("残り").unwrap();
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
                width_m: 0.64,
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
fn only_vr_battery_pushes_are_drawn_and_old_connection_work_is_cleared() {
    let mut overlay = NoticeOverlay::new(SHOW_FOR);
    let client = FakeClient::default();
    let now = Instant::now();

    overlay.push(&battery(19));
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
            "トラッカー2（…0001）",
            "の電池が",
            "少なくなっています",
            "（残り19%）",
            "（ほか4件）"
        ]
    );
    assert_eq!(action, ["充電してください"]);
}
