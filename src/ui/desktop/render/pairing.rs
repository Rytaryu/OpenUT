//! Pairing and reason dialogs in the existing desktop window.

use std::f32::consts::TAU;
use std::time::Duration;

use super::super::windows_motion::animations_enabled;
use super::*;
use eframe::egui::{self, Id, Key, Modifiers};
use openut_runtime::pairing::{
    PairingAction, PairingBlock, PairingNotice, PairingSlotState, PairingSlotView, PairingState,
    PairingView,
};

const TITLE: &str = "トラッカーのペアリング";
const DONE: &str = "これで完了です";
const REMOVE: &str = "ペアリングを解除";
const CLOSE: &str = "閉じる";
const SLOT_WIDTH: f32 = 120.0;
const SLOT_HEIGHT: f32 = 112.0;
const SLOT_GAP: f32 = 12.0;
const WAIT: Color32 = Color32::from_rgb(0x4b, 0xa3, 0xff);
const OK: Color32 = Color32::from_rgb(0x45, 0xc4, 0x86);

#[derive(Clone, Copy)]
pub(in crate::ui::desktop) enum Problem {
    Blocked(PairingBlock),
    OpenFailed,
}

pub(in crate::ui::desktop) fn admission(
    ui: &mut egui::Ui,
    view: &PairingView,
    serial_tail_length: usize,
    focus: bool,
    reason_visible: bool,
) -> Option<PairingAction> {
    let id = Id::unique("tracker-pairing");
    let response = super::super::frame::show_modal(
        ui,
        modal(
            id,
            Margin {
                left: 36,
                right: 36,
                top: 24,
                bottom: 28,
            },
        ),
        |ui| {
            ui.set_width(648.0);
            let (header, _) = ui.allocate_exact_size(vec2(648.0, 32.0), Sense::hover());
            label(ui.painter(), header.left_center(), TITLE, 16.0, true, INK);
            let close_button =
                Rect::from_min_size(header.right_top() - vec2(32.0, 0.0), vec2(32.0, 32.0));
            let close_clicked = cross_button(ui, close_button, CLOSE, "close", 20.0, PANEL_2);
            ui.add_space(20.0);
            steps(ui, view);
            ui.add_space(24.0);
            let remove = slots(ui, view, serial_tail_length);
            ui.add_space(28.0);
            let done_clicked = primary(ui, DONE, 148.0, focus && !reason_visible);
            if close_clicked || done_clicked {
                Some(PairingAction::Close)
            } else {
                remove
            }
        },
    );
    if !reason_visible && wants_escape(ui, response.is_top_modal, response.any_popup_open) {
        Some(PairingAction::Close)
    } else {
        response.inner
    }
}

pub(in crate::ui::desktop) fn reason(ui: &mut egui::Ui, problem: Problem, focus: bool) -> bool {
    let (title, body) = reason_text(problem);
    let response = super::super::frame::show_modal(
        ui,
        modal(Id::unique("pairing-reason"), Margin::same(24)),
        |ui| {
            ui.set_width(392.0);
            ui.label(RichText::new(title).font(font(16.0, true)).color(INK));
            ui.add_space(6.0);
            ui.label(RichText::new(body).font(font(14.0, false)).color(INK_2));
            ui.add_space(24.0);
            primary(ui, CLOSE, 88.0, focus)
        },
    );
    response.inner || wants_escape(ui, response.is_top_modal, response.any_popup_open)
}

fn reason_text(problem: Problem) -> (&'static str, &'static str) {
    match problem {
        Problem::Blocked(PairingBlock::Conflict(reason)) => {
            crate::ui::operation_reason::conflict(reason)
        }
        Problem::Blocked(PairingBlock::DongleStopped) => {
            crate::ui::operation_reason::DONGLE_STOPPED
        }
        Problem::Blocked(PairingBlock::HubRunning) => (
            "VIVE Hubが起動しています",
            "VIVE Hubを終了してから、やり直してください",
        ),
        Problem::Blocked(PairingBlock::DongleMissing) => (
            "ドングルが接続されていません",
            "ドングルをPCに接続してから、やり直してください",
        ),
        Problem::Blocked(PairingBlock::CaptureOverflow) => (
            "データを取りこぼしたので、操作を止めています",
            "OpenUTを起動し直してください",
        ),
        Problem::Blocked(PairingBlock::HubAppeared) => (
            "VIVE Hubが起動したので、操作を止めています",
            "VIVE Hubを終了してから、OpenUTを起動し直してください",
        ),
        Problem::Blocked(PairingBlock::TrialDisabled) => {
            crate::ui::operation_reason::TRIAL_DISABLED
        }
        Problem::OpenFailed => (
            "ペアリングを始められませんでした",
            "ドングルを差し直すか、OpenUTを起動し直してください",
        ),
    }
}

fn wants_escape(ui: &egui::Ui, top_modal: bool, popup_open: bool) -> bool {
    top_modal
        && !popup_open
        && ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape))
}

fn modal(id: Id, margin: Margin) -> egui::Modal {
    egui::Modal::new(id)
        .backdrop_color(Color32::from_rgba_unmultiplied(8, 10, 14, 158))
        .frame(
            egui::Frame::NONE
                .fill(PANEL)
                .stroke(Stroke::new(1.0, LINE))
                .corner_radius(10)
                .inner_margin(margin)
                .shadow(egui::Shadow {
                    offset: [0, 12],
                    blur: 32,
                    spread: 0,
                    color: Color32::from_black_alpha(115),
                }),
        )
}

fn primary(ui: &mut egui::Ui, text: &str, width: f32, focus: bool) -> bool {
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::hover());
    let bounds = Rect::from_min_size(row.right_top() - vec2(width, 0.0), vec2(width, 34.0));
    let clicked = pill(ui, bounds, text, true, true);
    if focus {
        let id = ui.scope_id().with(text);
        ui.memory_mut(|memory| memory.request_focus(id));
    }
    clicked
}

fn steps(ui: &mut egui::Ui, view: &PairingView) {
    let message = if view.notice == Some(PairingNotice::OpenExpired) {
        Some((
            "受け付けを終えました",
            "もう一度ペアリングするには、閉じてから開き直してください",
        ))
    } else if view.state == PairingState::Full {
        Some((
            "空きがありません",
            "使わないトラッカーのペアリングを解除してください",
        ))
    } else {
        None
    };
    let (area, _) = ui.allocate_exact_size(vec2(ui.available_width(), 56.0), Sense::hover());
    let painter = ui.painter();
    if let Some((title, body)) = message {
        label(
            painter,
            area.left_top() + vec2(0.0, 14.0),
            title,
            14.0,
            true,
            INK,
        );
        label(
            painter,
            area.left_top() + vec2(0.0, 42.0),
            body,
            14.0,
            false,
            INK_2,
        );
    } else {
        for (index, (number, text)) in [
            ("1", "電源ボタンを押して、電源を入れてください"),
            ("2", "電源ボタンを2秒長押ししてください"),
        ]
        .into_iter()
        .enumerate()
        {
            let left = area.left_top() + vec2(0.0, 14.0 + 28.0 * index as f32);
            light(painter, left + vec2(8.0, 0.0), 16.0, index == 1, WAIT);
            label(painter, left + vec2(28.0, 0.0), number, 14.0, true, INK_2);
            label(painter, left + vec2(50.0, 0.0), text, 14.0, false, INK);
        }
    }
}

fn slots(ui: &mut egui::Ui, view: &PairingView, tail_length: usize) -> Option<PairingAction> {
    let serials: Vec<_> = view
        .slots
        .iter()
        .map(|slot| slot_serial(ui.painter(), slot, tail_length))
        .collect();
    let height = serials
        .iter()
        .flatten()
        .map(|serial| 16.0 + 48.0 + 10.0 + serial.size().y + 14.0)
        .fold(SLOT_HEIGHT, f32::max);
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let light_color = if view.slots.iter().any(|slot| slot.first_waiting) && animations_enabled() {
        ui.ctx().request_repaint_after(Duration::from_millis(33));
        let time = ui.input(|input| input.time);
        WAIT.gamma_multiply(0.825 + 0.175 * (TAU * (time % 1.6) as f32 / 1.6).cos())
    } else {
        WAIT
    };
    let mut action = None;
    for (index, slot) in view.slots.iter().enumerate() {
        let min = row.min + vec2(index as f32 * (SLOT_WIDTH + SLOT_GAP), 0.0);
        let bounds = Rect::from_min_size(min, vec2(SLOT_WIDTH, height));
        draw_slot(
            ui,
            bounds,
            index,
            slot,
            serials[index].as_ref(),
            light_color,
        );
        if let Some(remove) = slot.unpair_action() {
            let button =
                Rect::from_min_size(bounds.right_top() + vec2(-28.0, 4.0), vec2(24.0, 24.0));
            if cross_button(ui, button, REMOVE, (index, slot.rev.0), 14.0, LINE) {
                action = Some(remove);
            }
        }
    }
    action
}

fn draw_slot(
    ui: &egui::Ui,
    bounds: Rect,
    index: usize,
    slot: &PairingSlotView,
    serial: Option<&std::sync::Arc<egui::Galley>>,
    light_color: Color32,
) {
    let painter = ui.painter();
    match slot.state {
        PairingSlotState::Empty | PairingSlotState::Waiting => {
            painter.rect_filled(bounds, 8, BG);
            let stroke = if slot.first_waiting {
                Stroke::new(2.0, WAIT)
            } else {
                Stroke::new(1.5, IDLE)
            };
            let outline = [
                bounds.left_top(),
                bounds.right_top(),
                bounds.right_bottom(),
                bounds.left_bottom(),
                bounds.left_top(),
            ];
            painter.extend(Shape::dashed_line(&outline, stroke, 6.0, 4.0));
            if slot.first_waiting {
                light(painter, bounds.center(), 24.0, true, light_color);
            }
        }
        PairingSlotState::PairedConnected | PairingSlotState::PairedDisconnected => {
            let connected = slot.state == PairingSlotState::PairedConnected;
            let edge = if slot.just_paired {
                Stroke::new(2.0, OK)
            } else {
                Stroke::NONE
            };
            painter.rect(bounds, 8, PANEL_2, edge, StrokeKind::Inside);
            let icon_origin = bounds.center_top() + vec2(-30.0, 16.0);
            draw_tracker_scaled(
                painter,
                icon_origin,
                if connected { INK } else { DARK_BODY },
                if connected { PANEL } else { IDLE },
                4.0 / 3.0,
            );
            if connected {
                let mark = icon_origin + vec2(51.0, 41.0);
                painter.circle_filled(mark, 8.0, PANEL_2);
                painter.circle_filled(mark, 6.0, OK);
            }
            if let Some(serial) = serial {
                let text_bounds = Rect::from_min_size(
                    pos2(
                        bounds.center().x - serial.size().x / 2.0,
                        bounds.top() + 74.0,
                    ),
                    serial.size(),
                );
                ui.interact(
                    text_bounds,
                    ui.scope_id().with(("pairing-serial", index)),
                    Sense::hover(),
                )
                .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, serial.text()));
                painter.galley(text_bounds.min, std::sync::Arc::clone(serial), INK);
            }
        }
    }
}

fn slot_serial(
    painter: &egui::Painter,
    slot: &PairingSlotView,
    tail_length: usize,
) -> Option<std::sync::Arc<egui::Galley>> {
    Some(painter.layout_job(slot_serial_job(slot.serial.as_ref()?, tail_length)))
}

fn slot_serial_job(serial: &openut_core::tracker::Serial, tail_length: usize) -> LayoutJob {
    let (prefix, tail) = crate::ui::view::serial_parts(serial, tail_length);
    let mut job = LayoutJob::default();
    job.wrap.max_width = SLOT_WIDTH - 16.0;
    job.wrap.break_anywhere = true;
    for (text, bold, color) in [(prefix, false, INK_2), (tail, true, INK)] {
        job.append(
            text,
            0.0,
            egui::TextFormat {
                font_id: font(13.0, bold),
                color,
                line_height: Some(18.0),
                ..Default::default()
            },
        );
    }
    job
}

fn cross_button(
    ui: &mut egui::Ui,
    bounds: Rect,
    title: &str,
    id: impl egui::AsIdSalt,
    size: f32,
    hover: Color32,
) -> bool {
    let response = ui
        .interact(bounds, ui.scope_id().with(id), Sense::click())
        .on_hover_text(title);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, title));
    let painter = ui.painter();
    if response.hovered() {
        painter.rect_filled(bounds, 4, hover);
    }
    let center = bounds.center();
    let arm = size / 4.0;
    let stroke = Stroke::new(
        1.7 * size / 20.0,
        if response.hovered() { INK } else { INK_2 },
    );
    painter.line_segment([center + vec2(-arm, -arm), center + vec2(arm, arm)], stroke);
    painter.line_segment([center + vec2(-arm, arm), center + vec2(arm, -arm)], stroke);
    focus_ring(painter, bounds, response.has_focus());
    response.clicked()
}

fn light(painter: &Painter, center: Pos2, size: f32, blinking: bool, color: Color32) {
    painter.circle_filled(center, size * if blinking { 0.2 } else { 0.3 }, color);
    if blinking {
        for quadrant in 0..4 {
            let start = (quadrant as f32 * 90.0 - 25.0).to_radians();
            let points = (0..=6)
                .map(|step| {
                    center
                        + Vec2::angled(start + (step as f32 * 50.0 / 6.0).to_radians())
                            * (size * 0.42)
                })
                .collect();
            painter.add(Shape::line(
                points,
                Stroke::new((size * 0.09).max(1.4), color),
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_pairing_serials_use_regular_prefix_bold_suffix_and_bounded_wrapping() {
        use egui::epaint::text::ByteRangeExt;
        use openut_core::tracker::Serial;
        let serial = Serial("SYNTHAAAA0001".into());
        let job = slot_serial_job(&serial, 5);
        assert_eq!(job.text, serial.0);
        assert_eq!(job.sections[0].byte_range.slice(&job.text), "SYNTHAAA");
        assert_eq!(job.sections[1].byte_range.slice(&job.text), "A0001");
        assert_eq!(job.sections[0].format.font_id, font(13.0, false));
        assert_eq!(job.sections[1].format.font_id, font(13.0, true));
        assert_eq!(job.wrap.max_width, 104.0);
        assert!(job.wrap.break_anywhere);

        let short = slot_serial_job(&Serial("AB12".into()), 4);
        assert_eq!(short.text, "AB12");
        assert!(
            short
                .sections
                .iter()
                .filter(|section| !section.byte_range.is_empty())
                .all(|section| section.format.font_id == font(13.0, true))
        );
    }

    #[test]
    fn long_pairing_serials_wrap_inside_equal_height_cards() {
        use openut_core::tracker::Serial;
        use openut_runtime::pairing::{Pairing, PairingConfig};
        let mut view = Pairing::new(PairingConfig::default()).view();
        view.slots[0].state = PairingSlotState::PairedConnected;
        view.slots[0].serial = Some(Serial("W".repeat(32)));
        view.slots[1].state = PairingSlotState::PairedDisconnected;
        view.slots[1].serial = Some(Serial("AB12".into()));
        let context = egui::Context::default();
        let mut fonts = egui::FontDefinitions::default();
        let regular = fonts.families[&egui::FontFamily::Proportional].clone();
        fonts
            .families
            .insert(super::super::fonts::bold_family(), regular);
        context.set_fonts(fonts);
        for _ in 0..2 {
            let mut output = context.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 300.0))),
                    ..Default::default()
                },
                |ui| {
                    slots(ui, &view, 4);
                },
            );
            output.textures_delta.clear();
            let cards: Vec<_> = output
                .shapes
                .iter()
                .filter_map(|clipped| match &clipped.shape {
                    Shape::Rect(shape)
                        if shape.rect.width() == SLOT_WIDTH
                            && [BG, PANEL_2].contains(&shape.fill) =>
                    {
                        Some(shape.rect)
                    }
                    _ => None,
                })
                .collect();
            assert_eq!(cards.len(), 5);
            assert!(cards[0].height() > SLOT_HEIGHT);
            assert!(cards.iter().all(|card| card.height() == cards[0].height()));
            for text in ["W".repeat(32), "AB12".into()] {
                let serial = output
                    .shapes
                    .iter()
                    .find_map(|clipped| match &clipped.shape {
                        Shape::Text(shape) if shape.galley.text() == text => Some(shape),
                        _ => None,
                    })
                    .unwrap();
                assert!(serial.galley.size().x <= 104.001);
                assert!(serial.pos.y + serial.galley.size().y <= cards[0].bottom() - 14.0 + 0.001);
            }
        }
    }

    #[test]
    fn operation_conflicts_and_dongle_stop_use_shared_reason_text() {
        use openut_runtime::operations::Conflict;
        for conflict in [
            Conflict::Pairing,
            Conflict::Setup,
            Conflict::Power,
            Conflict::Unpair,
        ] {
            assert_eq!(
                reason_text(Problem::Blocked(PairingBlock::Conflict(conflict))),
                crate::ui::operation_reason::conflict(conflict)
            );
        }
        assert_eq!(
            reason_text(Problem::Blocked(PairingBlock::DongleStopped)),
            crate::ui::operation_reason::DONGLE_STOPPED
        );
    }

    #[test]
    fn registered_offline_slots_leave_unknown_identity_blank_without_connected_indicator() {
        use openut_dongle::decode::SlotStatus;
        use openut_runtime::pairing::{Pairing, PairingConfig, PairingInput};

        let mut pairing = Pairing::new(PairingConfig::default());
        let mut snapshot = [SlotStatus {
            status: 3,
            timeout_ms: 0,
            flags: 0,
        }; 5];
        for index in [0, 1, 3] {
            snapshot[index] = SlotStatus {
                status: 8,
                timeout_ms: 0,
                flags: 50,
            };
        }
        assert!(
            pairing
                .apply(0, PairingInput::Slots(snapshot), Ok(()))
                .is_empty()
        );
        let view = pairing.view();
        let context = egui::Context::default();
        for _ in 0..2 {
            let mut output = context.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 200.0))),
                    ..Default::default()
                },
                |ui| {
                    slots(ui, &view, 4);
                },
            );
            output.textures_delta.clear();
            assert!(
                !output
                    .shapes
                    .iter()
                    .any(|clipped| matches!(&clipped.shape, Shape::Text(_)))
            );
            assert!(!output.shapes.iter().any(|clipped| matches!(
                &clipped.shape, Shape::Circle(shape) if shape.fill == OK
            )));
        }
    }

    #[test]
    fn latched_safety_reasons_explain_the_cause_and_restart_instead_of_trial_flags() {
        for block in [PairingBlock::CaptureOverflow, PairingBlock::HubAppeared] {
            let (title, body) = reason_text(Problem::Blocked(block));
            assert!(title.contains("操作を止めています"));
            assert!(body.contains("OpenUT") && body.contains("起動し直してください"));
            assert!(!body.contains("--try"));
        }
        assert!(
            reason_text(Problem::Blocked(PairingBlock::CaptureOverflow))
                .0
                .contains("データを取りこぼしたので")
        );
        assert!(
            reason_text(Problem::Blocked(PairingBlock::HubAppeared))
                .1
                .contains("VIVE Hubを終了")
        );
        assert!(
            reason_text(Problem::Blocked(PairingBlock::TrialDisabled))
                .1
                .contains("--try MVP")
        );
        assert_eq!(
            reason_text(Problem::Blocked(PairingBlock::HubRunning)).1,
            "VIVE Hubを終了してから、やり直してください"
        );
    }
}
