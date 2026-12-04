//! Exit choices stay local to the window until the user explicitly requests power-off.

use eframe::egui::{
    self, Align2, Color32, FontId, Id, Key, Margin, Modifiers, Rect, RichText, Sense, Stroke, vec2,
};
use openut::run::exit_io::{ExitSnapshot, ExitStage};

use super::shell::{End, Request, Response, TrialState};
use crate::ui::view;

const WIDTH: f32 = 480.0;
const CONTENT: f32 = WIDTH - 48.0;
const PANEL: Color32 = Color32::from_rgb(0x1c, 0x21, 0x2b);
const PANEL_2: Color32 = Color32::from_rgb(0x26, 0x2c, 0x38);
const LINE: Color32 = Color32::from_rgb(0x2f, 0x36, 0x44);
const INK: Color32 = Color32::from_rgb(
    crate::ui::style::INK[0],
    crate::ui::style::INK[1],
    crate::ui::style::INK[2],
);
const INK_2: Color32 = Color32::from_rgb(
    crate::ui::style::INK_2[0],
    crate::ui::style::INK_2[1],
    crate::ui::style::INK_2[2],
);
const CANCEL: &str = "キャンセル";
const RESTART: &str = "OpenUTを再起動";
const POWER_OFF: &str = "電源を切って終了";
const FINISH: &str = "終了";

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum Phase {
    #[default]
    Idle,
    Choosing,
    Powering,
    Failed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Action {
    Cancel,
    Restart,
    PowerOff,
    Finish,
}

#[derive(Default)]
pub(super) struct Dialog {
    phase: Phase,
    restore_hidden: bool,
    focus_changed: bool,
    failures: Vec<String>,
    pending: Response,
}

impl Dialog {
    pub(super) fn visible(&self) -> bool {
        self.phase != Phase::Idle
    }

    pub(super) fn request(
        &mut self,
        request: Request,
        visible: bool,
        can_power_off: bool,
    ) -> Response {
        match (self.phase, request) {
            (Phase::Powering, Request::Quit | Request::Restart) => Response::None,
            (Phase::Failed, Request::Restart) => Response::None,
            (Phase::Failed, Request::Quit | Request::Hide) => Response::End(End::UserQuit),
            (Phase::Choosing, Request::Quit) => Response::Show,
            (Phase::Choosing, Request::Hide) => self.cancel(),
            (_, Request::Restart) => Response::End(End::Restart),
            (Phase::Idle, Request::Quit) if can_power_off => {
                self.phase = Phase::Choosing;
                self.restore_hidden = !visible;
                self.focus_changed = true;
                Response::Show
            }
            (Phase::Idle, Request::Quit) => Response::End(End::UserQuit),
            (_, Request::Hide) => Response::Hide,
        }
    }

    fn cancel(&mut self) -> Response {
        self.phase = Phase::Idle;
        if std::mem::take(&mut self.restore_hidden) {
            Response::Hide
        } else {
            Response::None
        }
    }

    pub(super) fn action(&mut self, action: Action) -> bool {
        match (self.phase, action) {
            (Phase::Choosing, Action::Cancel) => self.pending = self.cancel(),
            (Phase::Choosing, Action::Restart) => self.pending = Response::End(End::Restart),
            (Phase::Choosing, Action::PowerOff) => {
                self.phase = Phase::Powering;
                self.focus_changed = true;
                return true;
            }
            (Phase::Failed, Action::Finish) => self.pending = Response::End(End::UserQuit),
            _ => {}
        }
        false
    }

    pub(super) fn rejected(&mut self) {
        if self.phase == Phase::Powering {
            self.phase = Phase::Choosing;
            self.focus_changed = true;
        }
    }

    pub(super) fn observe(&mut self, snapshot: Option<&ExitSnapshot>) -> bool {
        let Some(snapshot) = snapshot else {
            return false;
        };
        if self.phase != Phase::Powering {
            return false;
        }
        match snapshot.stage {
            ExitStage::Complete => {
                self.pending = Response::End(End::UserQuit);
                true
            }
            ExitStage::Failed if self.phase != Phase::Failed => {
                self.phase = Phase::Failed;
                self.failures = failure_names(snapshot);
                self.focus_changed = true;
                self.pending = Response::Show;
                true
            }
            ExitStage::Idle | ExitStage::Powering | ExitStage::Failed => false,
        }
    }

    pub(super) fn state(&mut self) -> TrialState {
        TrialState {
            restart_enabled: !matches!(self.phase, Phase::Powering | Phase::Failed),
            quit_enabled: self.phase != Phase::Powering,
            response: std::mem::take(&mut self.pending),
        }
    }

    pub(super) fn draw(&mut self, ui: &mut egui::Ui) -> Option<Action> {
        if self.phase == Phase::Idle {
            return None;
        }
        let phase = self.phase;
        let focus_changed = std::mem::take(&mut self.focus_changed);
        if focus_changed {
            ui.memory_mut(|memory| {
                if let Some(id) = memory.focused() {
                    memory.surrender_focus(id);
                }
            });
            // Enter held in another application must not choose a newly opened dialog.
            ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Enter));
        }
        let id = Id::unique("exit-choice");
        let response = egui::Modal::new(id)
            .area(egui::Modal::default_area(id).anchor(Align2::CENTER_TOP, vec2(0.0, 16.0)))
            .backdrop_color(Color32::from_rgba_unmultiplied(8, 10, 14, 158))
            .frame(
                egui::Frame::NONE
                    .fill(PANEL)
                    .stroke(Stroke::new(1.0, LINE))
                    .corner_radius(10)
                    // Frame includes its one-pixel stroke in the outside padding.
                    .inner_margin(Margin::same(23))
                    .shadow(egui::Shadow {
                        offset: [0, 12],
                        blur: 32,
                        spread: 0,
                        color: Color32::from_black_alpha(115),
                    }),
            )
            .show(ui.ctx(), |ui| {
                ui.set_width(CONTENT);
                ui.spacing_mut().item_spacing = vec2(8.0, 0.0);
                match phase {
                    Phase::Choosing => {
                        heading(ui, "トラッカーの電源が入っています");
                        ui.add_space(24.0);
                        buttons(
                            ui,
                            &[
                                (CANCEL, Action::Cancel, false),
                                (RESTART, Action::Restart, false),
                                (POWER_OFF, Action::PowerOff, true),
                            ],
                            false,
                        )
                    }
                    Phase::Powering => {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 10.0;
                            ui.add(egui::Spinner::new().size(20.0).color(INK_2));
                            heading(ui, "トラッカーの電源を切っています");
                        });
                        ui.ctx()
                            .request_repaint_after(std::time::Duration::from_millis(80));
                        None
                    }
                    Phase::Failed => {
                        heading(
                            ui,
                            &format!(
                                "{}台のトラッカーの電源を切れませんでした",
                                self.failures.len()
                            ),
                        );
                        ui.add_space(12.0);
                        egui::Frame::NONE
                            .fill(PANEL_2)
                            .corner_radius(6)
                            .inner_margin(Margin::symmetric(12, 6))
                            .show(ui, |ui| {
                                ui.set_width(CONTENT - 24.0);
                                for name in &self.failures {
                                    failure_row(ui, name);
                                }
                            });
                        ui.add_space(12.0);
                        ui.label(
                            RichText::new("トラッカーの電源ボタンで切ってください")
                                .font(font(14.0, false))
                                .color(INK_2)
                                .line_height(Some(20.0)),
                        );
                        ui.add_space(24.0);
                        buttons(ui, &[(FINISH, Action::Finish, true)], focus_changed)
                    }
                    Phase::Idle => None,
                }
            });
        if response.inner.is_some() {
            return response.inner;
        }
        if response.is_top_modal
            && !response.any_popup_open
            && ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape))
        {
            match phase {
                Phase::Choosing => return Some(Action::Cancel),
                Phase::Failed => return Some(Action::Finish),
                Phase::Powering | Phase::Idle => {}
            }
        }
        None
    }
}

fn failure_names(snapshot: &ExitSnapshot) -> Vec<String> {
    let shown = view::window(&snapshot.display, 60);
    shown
        .devices
        .iter()
        .enumerate()
        .filter_map(|(index, device)| {
            if !snapshot.failed_rows.contains(&index) {
                return None;
            }
            let number = device
                .name
                .strip_prefix("VIVE Ultimate Tracker ")
                .unwrap_or("");
            Some(match device.notice_tail {
                Some(tail) => format!("トラッカー{number}（…{tail}）"),
                None => format!("トラッカー{number}"),
            })
        })
        .collect()
}

fn font(size: f32, bold: bool) -> FontId {
    FontId::new(
        size,
        if bold {
            super::fonts::bold_family()
        } else {
            egui::FontFamily::Proportional
        },
    )
}

fn heading(ui: &mut egui::Ui, text: &str) {
    ui.label(
        RichText::new(text)
            .font(font(16.0, true))
            .color(INK)
            .line_height(Some(22.0)),
    );
}

fn failure_row(ui: &mut egui::Ui, name: &str) {
    let (prefix, tail) = name.find('（').map_or((name, ""), |at| name.split_at(at));
    let measure = |text: &str| {
        ui.painter()
            .layout_no_wrap(text.into(), font(14.0, false), INK)
    };
    let first = measure(prefix);
    let suffix = measure(tail);
    let prefix_width = first.size().x;
    let wrap = prefix_width + suffix.size().x > ui.available_width();
    let (row, response) = ui.allocate_exact_size(
        vec2(ui.available_width(), if wrap { 48.0 } else { 24.0 }),
        Sense::hover(),
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, name));
    ui.painter().galley(
        row.left_top() + vec2(0.0, (24.0 - first.size().y) / 2.0),
        first,
        INK,
    );
    let suffix_at = row.left_top()
        + if wrap {
            vec2(0.0, 24.0)
        } else {
            vec2(prefix_width, 0.0)
        };
    ui.painter().galley(
        suffix_at + vec2(0.0, (24.0 - suffix.size().y) / 2.0),
        suffix,
        INK,
    );
}

fn buttons(ui: &mut egui::Ui, buttons: &[(&str, Action, bool)], focus: bool) -> Option<Action> {
    let widths: Vec<_> = buttons
        .iter()
        .map(|(text, _, _)| {
            ui.painter()
                .layout_no_wrap((*text).into(), font(14.0, true), INK)
                .size()
                .x
                + 32.0
        })
        .collect();
    let total = widths.iter().sum::<f32>() + 8.0 * buttons.len().saturating_sub(1) as f32;
    let (row, _) = ui.allocate_exact_size(vec2(CONTENT, 34.0), Sense::hover());
    let mut left = row.right() - total;
    let mut chosen = None;
    for ((text, action, filled), width) in buttons.iter().zip(widths) {
        let rect = Rect::from_min_size(egui::pos2(left, row.top()), vec2(width, 34.0));
        if focus {
            ui.memory_mut(|m| m.request_focus(ui.scope_id().with(*text)));
        }
        if super::render::pill(ui, rect, text, true, *filled) {
            chosen = Some(*action);
        }
        left += width + 8.0;
    }
    chosen
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_explicit_power_choice_starts_the_power_request() {
        for action in [Action::Cancel, Action::Restart] {
            let mut dialog = Dialog::default();
            assert_eq!(dialog.request(Request::Quit, true, true), Response::Show);
            assert!(!dialog.action(action));
        }
        let mut dialog = Dialog::default();
        assert_eq!(dialog.request(Request::Quit, true, true), Response::Show);
        assert!(dialog.action(Action::PowerOff));
        assert!(!dialog.action(Action::PowerOff));
        assert_eq!(dialog.request(Request::Quit, true, true), Response::None);
        assert_eq!(dialog.request(Request::Restart, true, true), Response::None);
        let state = dialog.state();
        assert!(!state.restart_enabled && !state.quit_enabled);
        assert_eq!(dialog.request(Request::Hide, true, true), Response::Hide);
        assert_eq!(dialog.phase, Phase::Powering);
    }

    #[test]
    fn cancellation_restores_hidden_window_and_tray_restart_ignores_power_eligibility() {
        for was_visible in [false, true] {
            let mut dialog = Dialog::default();
            assert_eq!(
                dialog.request(Request::Quit, was_visible, true),
                Response::Show
            );
            assert_eq!(
                dialog.request(Request::Hide, true, true),
                if was_visible {
                    Response::None
                } else {
                    Response::Hide
                }
            );
            assert!(!dialog.visible());
        }
        for eligible in [false, true] {
            let mut dialog = Dialog::default();
            assert_eq!(
                dialog.request(Request::Restart, false, eligible),
                Response::End(End::Restart)
            );
        }
        let mut dialog = Dialog::default();
        assert_eq!(
            dialog.request(Request::Quit, true, false),
            Response::End(End::UserQuit)
        );
    }

    fn snapshot(stage: ExitStage) -> ExitSnapshot {
        ExitSnapshot {
            can_power_off: true,
            stage,
            display: view::waiting(),
            failed_rows: vec![],
        }
    }

    #[test]
    fn completed_power_exit_ends_once_and_failure_disables_restart_until_exit() {
        let mut dialog = Dialog::default();
        dialog.request(Request::Quit, true, true);
        dialog.action(Action::PowerOff);
        assert!(dialog.observe(Some(&snapshot(ExitStage::Complete))));
        assert_eq!(dialog.state().response, Response::End(End::UserQuit));
        assert_eq!(dialog.state().response, Response::None);
        let mut failed = Dialog::default();
        failed.request(Request::Quit, true, true);
        failed.action(Action::PowerOff);
        assert!(failed.observe(Some(&snapshot(ExitStage::Failed))));
        assert!(!failed.state().restart_enabled);
        assert_eq!(failed.request(Request::Restart, true, true), Response::None);
        assert_eq!(
            failed.request(Request::Quit, true, true),
            Response::End(End::UserQuit)
        );
        assert_eq!(
            failed.request(Request::Hide, true, true),
            Response::End(End::UserQuit)
        );
    }

    #[test]
    fn failed_names_follow_frozen_row_order_and_hide_full_serials() {
        use openut_core::display::DeviceRow;
        use openut_core::state::Connection;
        use openut_core::tracker::{HubNumber, Serial, TrackerLabel};
        let mut snapshot = snapshot(ExitStage::Failed);
        for (index, serial) in ["SYNTHETIC-A001", "AB12", "SYNTHETIC-B003"]
            .iter()
            .enumerate()
        {
            snapshot.display.devices.push(DeviceRow {
                label: TrackerLabel {
                    hub_number: Some(HubNumber(index as u16 + 1)),
                    serial_tail: Some(
                        if index == 1 {
                            "AB12"
                        } else if index == 0 {
                            "A001"
                        } else {
                            "B003"
                        }
                        .into(),
                    ),
                    host: false,
                },
                serial: Some(Serial((*serial).into())),
                connection: Connection::Disconnected,
                host: false,
                battery: None,
                state: None,
                firmware: None,
            });
        }
        snapshot.failed_rows = vec![2, 1, 0];
        assert_eq!(
            failure_names(&snapshot),
            vec![
                "トラッカー1（…A001）",
                "トラッカー2",
                "トラッカー3（…B003）"
            ]
        );
    }

    fn context() -> egui::Context {
        let context = egui::Context::default();
        let mut fonts = egui::FontDefinitions::default();
        let regular = fonts.families[&egui::FontFamily::Proportional].clone();
        fonts
            .families
            .insert(super::super::fonts::bold_family(), regular);
        context.set_fonts(fonts);
        context
    }

    fn frame(
        context: &egui::Context,
        dialog: &mut Dialog,
        events: Vec<egui::Event>,
    ) -> (Option<Action>, Vec<egui::epaint::ClippedShape>) {
        let mut action = None;
        let mut output = context.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(1_000.0, 600.0))),
                time: Some(context.cumulative_frame_nr() as f64),
                events,
                ..Default::default()
            },
            |ui| {
                action = dialog.draw(ui);
            },
        );
        output.textures_delta.clear();
        (action, output.shapes)
    }

    fn key(key: Key) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }
    }

    #[test]
    fn keyboard_never_chooses_a_new_dialog_and_escape_follows_each_stage() {
        let context = context();
        let mut dialog = Dialog::default();
        dialog.request(Request::Quit, true, true);
        assert_eq!(frame(&context, &mut dialog, vec![key(Key::Enter)]).0, None);
        assert!(context.memory(|memory| memory.focused()).is_none());
        assert_eq!(
            frame(&context, &mut dialog, vec![key(Key::Escape)]).0,
            Some(Action::Cancel)
        );
        dialog.action(Action::PowerOff);
        assert_eq!(frame(&context, &mut dialog, vec![key(Key::Escape)]).0, None);
        dialog.observe(Some(&snapshot(ExitStage::Failed)));
        assert_eq!(
            frame(&context, &mut dialog, vec![key(Key::Escape)]).0,
            Some(Action::Finish)
        );
        assert!(context.memory(|memory| memory.focused()).is_some());
    }

    #[test]
    fn all_dialog_stages_keep_the_same_top_edge_and_width() {
        for (phase, count) in [
            (Phase::Choosing, 0),
            (Phase::Powering, 0),
            (Phase::Failed, 2),
            (Phase::Failed, 5),
        ] {
            let context = context();
            let mut dialog = Dialog {
                phase,
                failures: (1..=count)
                    .map(|n| format!("トラッカー{n}（…000{n}）"))
                    .collect(),
                ..Default::default()
            };
            // The first frame establishes the area's measured size.
            frame(&context, &mut dialog, vec![]);
            let (_, shapes) = frame(&context, &mut dialog, vec![]);
            fn panel(shape: &egui::Shape) -> Option<Rect> {
                match shape {
                    egui::Shape::Rect(rect)
                        if rect.fill == PANEL && (rect.rect.width() - WIDTH).abs() <= 0.01 =>
                    {
                        Some(rect.rect)
                    }
                    egui::Shape::Vec(shapes) => shapes.iter().find_map(panel),
                    _ => None,
                }
            }
            let panel = shapes
                .iter()
                .find_map(|shape| panel(&shape.shape))
                .expect("one fixed-width exit panel");
            assert!((panel.top() - 16.0).abs() <= 0.01);
            assert!(panel.bottom() <= 568.0);
            let height = match phase {
                Phase::Choosing => 128.0,
                Phase::Powering => 70.0,
                Phase::Failed => 184.0 + count as f32 * 24.0,
                Phase::Idle => unreachable!(),
            };
            assert!((panel.height() - height).abs() <= 0.01);
            if phase == Phase::Choosing {
                for text in [CANCEL, RESTART, POWER_OFF] {
                    assert!(shapes.iter().any(|shape| matches!(&shape.shape, egui::Shape::Text(text_shape) if text_shape.galley.text() == text)));
                }
            }
            if phase == Phase::Powering {
                assert!(!shapes.iter().any(|shape| matches!(&shape.shape, egui::Shape::Text(text_shape) if [CANCEL, RESTART, POWER_OFF, FINISH].contains(&text_shape.galley.text()))));
            }
        }
    }
}
