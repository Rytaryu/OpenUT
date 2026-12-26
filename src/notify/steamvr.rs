//! Head-locked notices on the existing SteamVR connection.

use std::collections::VecDeque;
use std::io;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

use crate::language::Language;
use openut_core::notice::{Channel, Notice};
use openut_core::rules::{RuleId, Step};

use crate::steamvr::client::{ClientState, CreatedOverlay, OverlayCommand, OverlayResult};
#[cfg(windows)]
use crate::steamvr::{client::Client, font};

#[cfg(windows)]
use super::NoticeSink;
use super::message::{NoticeText, grouped_text};

mod pixels;

const KEY: &str = "openut.battery";
const WIDTH_M: f32 = 0.56;
const HMD_TRANSFORM: [[f32; 4]; 3] = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 0.98303, 0.18344, -0.28],
    [0.0, -0.18344, 0.98303, -1.5],
];

#[cfg(windows)]
pub struct SteamVrNotice {
    font: pixels::NoticeFont,
    overlay: NoticeOverlay,
}

#[cfg(windows)]
impl SteamVrNotice {
    pub fn from_system_fonts(show_for: Duration) -> Option<Self> {
        let folder = font::system_fonts_dir()?;
        let regular = font::read_font(&folder, pixels::REQUIRED)?;
        Some(Self {
            font: pixels::NoticeFont::new(regular),
            overlay: NoticeOverlay::new(show_for),
        })
    }

    #[cfg(test)]
    pub(crate) fn for_test(show_for: Duration) -> Self {
        Self {
            font: pixels::test_font(),
            overlay: NoticeOverlay::new(show_for),
        }
    }

    pub fn update(&mut self, client: &Client, now: Instant) -> io::Result<()> {
        let language = crate::language::current();
        let font = &self.font;
        self.overlay.update(client, now, |image| {
            let (headline, action) = image.text.phrases(language);
            let headline: Vec<_> = headline.iter().map(String::as_str).collect();
            let action: Vec<_> = action.iter().map(String::as_str).collect();
            pixels::render_notice(
                Some(font),
                &headline,
                &action,
                image.text.mark(),
                image.half_size,
            )
        })
    }

    /// A line for the app log if SteamVR may draw notices behind other screens.
    pub fn take_layer_warning(&mut self) -> Option<String> {
        self.overlay.take_layer_warning()
    }

    pub fn next_service_in(&self, now: Instant) -> Option<Duration> {
        self.overlay.next_service_in(now)
    }

    pub fn image_failed(&mut self, connection_epoch: u64, handle: u64) {
        self.overlay.image_failed(connection_epoch, handle);
    }

    pub fn shutdown(&mut self, client: &Client) {
        self.overlay.shutdown(client);
    }
}

#[cfg(windows)]
impl NoticeSink for SteamVrNotice {
    fn push(&mut self, notice: &Notice) -> io::Result<()> {
        self.overlay.push(notice);
        Ok(())
    }
}

trait OverlayClient {
    fn state(&self) -> ClientState;
    fn submit(
        &self,
        epoch: u64,
        command: OverlayCommand,
    ) -> Result<Receiver<OverlayResult>, OverlayCommand>;
}

#[cfg(windows)]
impl OverlayClient for Client {
    fn state(&self) -> ClientState {
        self.state()
    }

    fn submit(
        &self,
        epoch: u64,
        command: OverlayCommand,
    ) -> Result<Receiver<OverlayResult>, OverlayCommand> {
        self.overlay_for_epoch(epoch, command)
    }
}

#[derive(Default)]
struct NoticeOverlay {
    show_for: Duration,
    epoch: Option<u64>,
    handle: Option<u64>,
    queued: VecDeque<QueuedNotice>,
    visible: Option<VisibleNotice>,
    action: Action,
    response: Option<Receiver<OverlayResult>>,
    unqueued: Option<OverlayCommand>,
    image_failed: bool,
    layer_error: Option<String>,
    /// Every connection creates the overlay again. One warning covers them all.
    layer_warned: bool,
}

struct QueuedNotice {
    text: VrText,
    wait_for_previous: bool,
}

struct VisibleNotice {
    image: NoticeImage,
    shown_at: Instant,
}

#[derive(Default)]
enum Action {
    #[default]
    Idle,
    Create,
    Upload(NoticeImage),
    Show(NoticeImage),
    Hide,
    Destroy,
}

impl NoticeOverlay {
    fn new(show_for: Duration) -> Self {
        Self {
            show_for,
            ..Self::default()
        }
    }

    fn push(&mut self, notice: &Notice) {
        if let Some(text) = VrText::from_notice(notice) {
            // Pushes that arrive before their predecessor is visible keep its
            // display time. A later push can still replace a visible notice
            // of its own kind.
            let wait_for_previous = !self.queued.is_empty()
                || matches!(self.action, Action::Upload(_) | Action::Show(_));
            self.queued.push_back(QueuedNotice {
                text,
                wait_for_previous,
            });
        }
    }

    #[cfg(windows)]
    fn next_service_in(&self, now: Instant) -> Option<Duration> {
        if !matches!(self.action, Action::Idle) || self.ready_for_next(now) {
            return Some(Duration::from_millis(25));
        }
        self.remaining_display_time(now)
            .map(|remaining| remaining.min(Duration::from_millis(200)))
    }

    fn remaining_display_time(&self, now: Instant) -> Option<Duration> {
        self.visible.as_ref().map(|visible| {
            self.show_for
                .saturating_sub(now.saturating_duration_since(visible.shown_at))
        })
    }

    /// A tracker that went off is more urgent than a low battery.
    fn next_index(&self) -> usize {
        self.queued
            .iter()
            .position(|next| next.text.rule == RuleId::N2)
            .unwrap_or(0)
    }

    fn ready_for_next(&self, now: Instant) -> bool {
        self.queued.get(self.next_index()).is_some_and(|next| {
            let replaces = !next.wait_for_previous
                && self
                    .visible
                    .as_ref()
                    .is_none_or(|visible| visible.image.text.rule == next.text.rule);
            replaces
                || self
                    .remaining_display_time(now)
                    .is_none_or(|remaining| remaining.is_zero())
        })
    }

    fn take_layer_warning(&mut self) -> Option<String> {
        let error = self.layer_error.take()?;
        (!std::mem::replace(&mut self.layer_warned, true)).then(|| {
            format!("VR 内の通知をほかの画面より手前に表示する設定ができませんでした（{error}）。")
        })
    }

    fn update(
        &mut self,
        client: &impl OverlayClient,
        now: Instant,
        draw: impl FnOnce(&NoticeImage) -> io::Result<pixels::Image>,
    ) -> io::Result<()> {
        let state = client.state();
        let epoch = state.connected.then_some(state.connection_epoch);
        if self.epoch != epoch {
            let queued = if self.epoch.is_none() && epoch.is_some() {
                std::mem::take(&mut self.queued)
            } else {
                VecDeque::new()
            };
            *self = Self {
                epoch,
                queued,
                layer_warned: self.layer_warned,
                ..Self::new(self.show_for)
            };
        }
        let Some(epoch) = epoch else {
            self.queued.clear();
            return Ok(());
        };

        if let Some(response) = &self.response {
            let result = match response.try_recv() {
                Ok(result) => result,
                Err(TryRecvError::Empty) => return Ok(()),
                Err(TryRecvError::Disconnected) => {
                    Err("SteamVR の応答を受け取れませんでした。".into())
                }
            };
            self.response = None;
            self.complete(result, now)?;
        }
        if matches!(self.action, Action::Idle) {
            self.select_action(now)?;
        }
        let command = match self.unqueued.take() {
            Some(command) => command,
            None => match self.command(draw) {
                Ok(Some(command)) => command,
                Ok(None) => return Ok(()),
                Err(error) => {
                    self.action = if self.visible.is_some() {
                        Action::Hide
                    } else {
                        Action::Idle
                    };
                    return Err(error);
                }
            },
        };
        match client.submit(epoch, command) {
            Ok(response) => self.response = Some(response),
            Err(command) => self.unqueued = Some(command),
        }
        Ok(())
    }

    fn select_action(&mut self, now: Instant) -> io::Result<()> {
        let image_failed = std::mem::take(&mut self.image_failed);
        if self.ready_for_next(now) {
            if self.handle.is_none() {
                self.action = Action::Create;
            } else if let Some(next) = self.queued.remove(self.next_index()) {
                let image = NoticeImage {
                    text: next.text,
                    half_size: false,
                };
                self.action = Action::Upload(image);
            }
        } else if let Some(visible) = &self.visible {
            if now.saturating_duration_since(visible.shown_at) >= self.show_for {
                self.action = Action::Hide;
            } else if image_failed {
                return self.retry_image(visible.image.clone());
            }
        }
        Ok(())
    }

    fn command(
        &self,
        draw: impl FnOnce(&NoticeImage) -> io::Result<pixels::Image>,
    ) -> io::Result<Option<OverlayCommand>> {
        let command = match (&self.action, self.handle) {
            (Action::Create, None) => OverlayCommand::CreateNotice {
                key: KEY.into(),
                name: "OpenUT".into(),
                width_m: WIDTH_M,
                transform: HMD_TRANSFORM,
                // Notices stay readable while a desktop screen is open in VR.
                sort_order: u32::MAX,
                visible_in_dashboard: true,
            },
            (Action::Upload(image), Some(handle)) => {
                let pixels::Image {
                    width,
                    height,
                    rgba,
                } = draw(image)?;
                OverlayCommand::SetImage {
                    handle,
                    width,
                    height,
                    rgba,
                }
            }
            (Action::Show(_), Some(handle)) => OverlayCommand::Show { handle },
            (Action::Hide, Some(handle)) => OverlayCommand::Hide { handle },
            (Action::Destroy, Some(handle)) => OverlayCommand::Destroy { handle },
            _ => return Ok(None),
        };
        Ok(Some(command))
    }

    fn complete(&mut self, result: OverlayResult, now: Instant) -> io::Result<()> {
        let image_failed = std::mem::take(&mut self.image_failed);
        match std::mem::take(&mut self.action) {
            Action::Create => match result {
                Ok(Some(CreatedOverlay::Notice {
                    handle,
                    layer_error,
                })) => {
                    self.handle = Some(handle);
                    self.layer_error = layer_error;
                }
                _ => {
                    self.queued.remove(self.next_index());
                    return Err(overlay_error(
                        "VR 通知のオーバーレイを作成できませんでした。",
                        result,
                    ));
                }
            },
            Action::Upload(image) => {
                if result.is_err() || image_failed {
                    return self.retry_image(image);
                }
                self.action = Action::Show(image);
            }
            Action::Show(image) => {
                if result.is_err() {
                    self.action = Action::Destroy;
                    return Err(overlay_error("VR 通知を表示できませんでした。", result));
                }
                self.visible = Some(VisibleNotice {
                    image,
                    shown_at: now,
                });
                if image_failed && let Some(visible) = &self.visible {
                    return self.retry_image(visible.image.clone());
                }
            }
            Action::Hide => {
                if result.is_err() {
                    self.action = Action::Destroy;
                    return Err(overlay_error("VR 通知を非表示にできませんでした。", result));
                }
                self.visible = None;
            }
            Action::Destroy => {
                self.handle = None;
                self.visible = None;
                if result.is_err() {
                    return Err(overlay_error(
                        "VR 通知のオーバーレイを解除できませんでした。",
                        result,
                    ));
                }
            }
            Action::Idle => {}
        }
        Ok(())
    }

    fn retry_image(&mut self, mut image: NoticeImage) -> io::Result<()> {
        if image.half_size {
            self.action = Action::Hide;
            return Err(io::Error::other(
                "VR 通知の画像を SteamVR に渡せませんでした。",
            ));
        }
        image.half_size = true;
        self.action = Action::Upload(image);
        Ok(())
    }

    fn image_failed(&mut self, epoch: u64, handle: u64) {
        if self.epoch == Some(epoch) && self.handle == Some(handle) {
            self.image_failed = true;
        }
    }

    fn shutdown(&mut self, client: &impl OverlayClient) {
        let state = client.state();
        if state.connected
            && let Some(handle) = self.handle
            && self.epoch == Some(state.connection_epoch)
        {
            let _ = client.submit(state.connection_epoch, OverlayCommand::Destroy { handle });
        }
        // The owner thread also destroys any overlays still in flight on disconnect.
        *self = Self::new(self.show_for);
    }
}

fn overlay_error(message: &'static str, result: OverlayResult) -> io::Error {
    io::Error::other(match result {
        Err(error) => format!("{message} {error}"),
        Ok(_) => message.into(),
    })
}

#[derive(Clone)]
struct NoticeImage {
    text: VrText,
    half_size: bool,
}

#[derive(Clone)]
struct VrText {
    rule: RuleId,
    notice: Notice,
}

impl VrText {
    fn from_notice(notice: &Notice) -> Option<Self> {
        if !notice.push
            || notice.channel != Some(Channel::Vr)
            || !matches!(notice.rule, RuleId::B1 | RuleId::N2)
            || notice.step != Step::Raised
        {
            return None;
        }
        Some(Self {
            rule: notice.rule,
            notice: notice.clone(),
        })
    }

    fn mark(&self) -> pixels::Mark {
        match self.rule {
            RuleId::N2 => pixels::Mark::Power,
            _ => pixels::Mark::Battery(self.notice.battery_percent),
        }
    }

    fn phrases(&self, language: Language) -> (Vec<String>, Vec<String>) {
        let Some(NoticeText { headline, action }) = grouped_text(language, &self.notice, 0, false)
        else {
            return (Vec::new(), Vec::new());
        };
        let mut headlines: Vec<_> = headline.split('|').map(str::to_owned).collect();
        // The Japanese tracker name has a separately unbreakable serial tail.
        if language == Language::Ja
            && let Some(target) = headlines.first_mut()
            && let Some(index) = target.find('（')
        {
            let tail = target.split_off(index);
            headlines.insert(1, tail);
        }
        let action = action.unwrap_or_default();
        let actions = if language == Language::Ja {
            action.split_inclusive('、').map(str::to_owned).collect()
        } else {
            vec![action]
        };
        (headlines, actions)
    }
}

#[cfg(test)]
mod tests;
