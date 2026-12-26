//! Exit choices stay local to the window until the user explicitly requests power-off.

use eframe::egui::{
    self, Align2, Color32, FontId, Id, Key, Margin, Modifiers, Rect, RichText, Sense, Stroke, vec2,
};
use openut::language::Language;
use openut::run::exit_io::{ExitSnapshot, ExitStage};
use openut::text::{self, common, dialogs};
use openut_core::tracker::HubNumber;

use super::shell::{Request, Response, TrialState, WindowVisibility};
pub(super) use crate::ui::exit::Action;
use crate::ui::exit::{ActionEffect, DialogState, Phase};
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

/// A tracker that stayed on. It gets its name when the dialog is drawn.
struct Failure {
    number: Option<HubNumber>,
    tail: Option<String>,
}

impl Failure {
    fn name(&self, language: Language) -> String {
        text::tracker_name(language, self.number, self.tail.as_deref())
    }
}

#[derive(Default)]
pub(super) struct Dialog {
    state: DialogState,
    focus_changed: bool,
    failures: Vec<Failure>,
}

impl Dialog {
    pub(super) fn visible(&self) -> bool {
        self.state.visible()
    }

    pub(super) fn request(
        &mut self,
        request: Request,
        visibility: WindowVisibility,
        can_power_off: bool,
    ) -> Response {
        let response = self.state.request(request, visibility, can_power_off);
        if response == Response::Show {
            self.focus_changed = true;
        }
        response
    }

    pub(super) fn action(&mut self, action: Action) -> ActionEffect {
        let effect = self.state.action(action);
        if effect == ActionEffect::PowerOff {
            self.focus_changed = true;
        }
        effect
    }

    pub(super) fn rejected(&mut self) {
        self.state.rejected();
        self.focus_changed = true;
    }

    pub(super) fn observe(&mut self, snapshot: Option<&ExitSnapshot>) -> bool {
        let Some(snapshot) = snapshot else {
            return false;
        };
        match snapshot.stage {
            ExitStage::Complete => self.state.power_complete(),
            ExitStage::Failed if self.state.power_failed() => {
                self.failures = failures(snapshot);
                self.focus_changed = true;
                true
            }
            ExitStage::Idle | ExitStage::Powering | ExitStage::Failed => false,
        }
    }

    pub(super) fn state(&mut self) -> TrialState {
        self.state.state()
    }

    pub(super) fn update_ready(&mut self) {
        self.state.update_ready();
    }

    pub(super) fn draw(&mut self, ui: &mut egui::Ui, language: Language) -> Option<Action> {
        if matches!(self.state.phase, Phase::Idle | Phase::Ending) {
            return None;
        }
        let phase = self.state.phase;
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
            );
        let response = super::frame::show_modal(ui, response, |ui| {
            ui.set_width(CONTENT);
            ui.spacing_mut().item_spacing = vec2(8.0, 0.0);
            match phase {
                Phase::Choosing { power_off } => {
                    heading(
                        ui,
                        if power_off {
                            dialogs::trackers_are_on(language)
                        } else {
                            dialogs::quit_question(language)
                        },
                    );
                    ui.add_space(24.0);
                    buttons(
                        ui,
                        &[
                            (dialogs::cancel(language), Action::Cancel, false),
                            (dialogs::restart(language), Action::Restart, false),
                            (
                                if power_off {
                                    dialogs::power_off_and_quit(language)
                                } else {
                                    common::quit(language)
                                },
                                if power_off {
                                    Action::PowerOff
                                } else {
                                    Action::Finish
                                },
                                true,
                            ),
                        ],
                        false,
                    )
                }
                Phase::Powering => {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 10.0;
                        ui.add(egui::Spinner::new().size(20.0).color(INK_2));
                        heading(ui, common::powering_off(language));
                    });
                    ui.ctx()
                        .request_repaint_after(std::time::Duration::from_millis(80));
                    None
                }
                Phase::Failed => {
                    heading(
                        ui,
                        &match self.failures.len() {
                            1 => dialogs::power_off_failed_one(language, 1),
                            count => dialogs::power_off_failed_many(language, count),
                        },
                    );
                    ui.add_space(12.0);
                    egui::Frame::NONE
                        .fill(PANEL_2)
                        .corner_radius(6)
                        .inner_margin(Margin::symmetric(12, 6))
                        .show(ui, |ui| {
                            ui.set_width(CONTENT - 24.0);
                            for failure in &self.failures {
                                failure_row(ui, &failure.name(language));
                            }
                        });
                    ui.add_space(12.0);
                    ui.label(
                        RichText::new(common::use_power_button(language))
                            .font(font(14.0, false))
                            .color(INK_2)
                            .line_height(Some(20.0)),
                    );
                    ui.add_space(24.0);
                    buttons(
                        ui,
                        &[(common::quit(language), Action::Finish, true)],
                        focus_changed,
                    )
                }
                Phase::Idle | Phase::Ending => None,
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
                Phase::Choosing { .. } => return Some(Action::Cancel),
                Phase::Failed => return Some(Action::Finish),
                Phase::Powering | Phase::Idle | Phase::Ending => {}
            }
        }
        None
    }
}

fn failures(snapshot: &ExitSnapshot) -> Vec<Failure> {
    // Only the numbers and the serial tails are read, the same in every language.
    let shown = view::window(Language::Ja, &snapshot.display, 60);
    shown
        .devices
        .iter()
        .enumerate()
        .filter(|(index, _)| snapshot.failed_rows.contains(index))
        .map(|(_, device)| Failure {
            number: device.number,
            tail: device.notice_tail.map(str::to_owned),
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
    // The serial tail moves to a line of its own when the name does not fit.
    let (prefix, tail) = name
        .find(['（', '('])
        .map_or((name, ""), |at| name.split_at(at));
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

    const JA: Language = Language::Ja;
    const CANCEL: &str = "キャンセル";
    const RESTART: &str = "OpenUTを再起動";
    const POWER_OFF: &str = "電源を切って終了";
    const FINISH: &str = "終了";

    fn snapshot(stage: ExitStage) -> ExitSnapshot {
        ExitSnapshot {
            can_power_off: true,
            stage,
            display: view::waiting(),
            failed_rows: vec![],
        }
    }

    #[test]
    fn failed_names_follow_frozen_row_order_and_hide_full_serials() {
        use openut_core::display::DeviceRow;
        use openut_core::state::Connection;
        use openut_core::tracker::{Serial, TrackerLabel};
        let mut snapshot = snapshot(ExitStage::Failed);
        for (index, serial) in ["SYNTHETIC-A001", "AB12", "SYNTHETIC-B003"]
            .iter()
            .enumerate()
        {
            snapshot.display.devices.push(DeviceRow {
                identify_stalled: false,
                position_estimated: false,
                standby: false,
                tracking_loss_ms: None,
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
            failures(&snapshot)
                .iter()
                .map(|failure| failure.name(JA))
                .collect::<Vec<_>>(),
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
                action = dialog.draw(ui, JA);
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
        dialog.request(Request::Quit, WindowVisibility::Visible, true);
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
            (Phase::Choosing { power_off: true }, 0),
            (Phase::Choosing { power_off: false }, 0),
            (Phase::Powering, 0),
            (Phase::Failed, 2),
            (Phase::Failed, 5),
        ] {
            let context = context();
            let mut state = DialogState::default();
            state.phase = phase;
            let mut dialog = Dialog {
                state,
                failures: (1..=count)
                    .map(|n| Failure {
                        number: Some(HubNumber(n)),
                        tail: Some(format!("000{n}")),
                    })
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
                Phase::Choosing { .. } => 128.0,
                Phase::Powering => 70.0,
                Phase::Failed => 184.0 + f32::from(count) * 24.0,
                Phase::Idle | Phase::Ending => unreachable!(),
            };
            assert!((panel.height() - height).abs() <= 0.01);
            if let Phase::Choosing { power_off } = phase {
                for text in [CANCEL, RESTART, if power_off { POWER_OFF } else { FINISH }] {
                    assert!(shapes.iter().any(|shape| matches!(&shape.shape, egui::Shape::Text(text_shape) if text_shape.galley.text() == text)));
                }
            }
            if phase == Phase::Powering {
                assert!(!shapes.iter().any(|shape| matches!(&shape.shape, egui::Shape::Text(text_shape) if [CANCEL, RESTART, POWER_OFF, FINISH].contains(&text_shape.galley.text()))));
            }
        }
    }
}
