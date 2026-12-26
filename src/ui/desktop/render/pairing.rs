//! Pairing and reason dialogs in the existing desktop window.

use std::f32::consts::TAU;
use std::time::Duration;

use super::super::windows_motion::animations_enabled;
use super::*;
use eframe::egui::{self, Id, Key, Modifiers};
use openut::text::{self, dialogs};
use openut_runtime::pairing::{
    PairingAction, PairingBlock, PairingState, PairingTrackerView, PairingView,
};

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
    language: Language,
    view: &PairingView,
    serial_tail_length: usize,
    motion: &mut crate::ui::pairing::CardMotion,
    focus: bool,
    reason_visible: bool,
) -> Option<PairingAction> {
    let enabled = animations_enabled();
    let now = ui.input(|input| input.time);
    let connections: Vec<_> = view.trackers.iter().map(|tracker| tracker.conn).collect();
    motion.frame(&connections, now, enabled);
    if enabled {
        ui.ctx().request_repaint_after(Duration::from_millis(33));
    }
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
            label(
                ui.painter(),
                header.left_center(),
                common::pairing(language),
                16.0,
                true,
                INK,
            );
            let close_button =
                Rect::from_min_size(header.right_top() - vec2(12.0, 8.0), vec2(32.0, 32.0));
            let close_clicked = cross_button(
                ui,
                close_button,
                common::close(language),
                "close",
                20.0,
                PANEL_2,
            );
            ui.add_space(20.0);
            steps(ui, language, view);
            let offline_remove = offline(ui, language, view, serial_tail_length);
            let card_remove =
                if !view.trackers.is_empty() || view.waiting || view.state == PairingState::Opening
                {
                    ui.add_space(24.0);
                    cards(ui, language, view, serial_tail_length, motion, now, enabled)
                } else {
                    None
                };
            let remove = card_remove.or(offline_remove);
            ui.add_space(28.0);
            let done_clicked = primary(
                ui,
                dialogs::pairing_done(language),
                148.0,
                focus && !reason_visible,
                crate::ui::pairing::dialog_notice_text(language, view.notice),
            );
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

pub(in crate::ui::desktop) fn reason(
    ui: &mut egui::Ui,
    language: Language,
    problem: Problem,
    focus: bool,
) -> bool {
    let Some((title, body)) = reason_text(language, problem) else {
        return true;
    };
    let response = super::super::frame::show_modal(
        ui,
        modal(Id::unique("pairing-reason"), Margin::same(24)),
        |ui| {
            ui.set_width(392.0);
            ui.label(RichText::new(title).font(font(16.0, true)).color(INK));
            ui.add_space(6.0);
            ui.label(RichText::new(body).font(font(14.0, false)).color(INK_2));
            ui.add_space(24.0);
            primary(ui, common::close(language), 88.0, focus, None)
        },
    );
    response.inner || wants_escape(ui, response.is_top_modal, response.any_popup_open)
}

fn reason_text(language: Language, problem: Problem) -> Option<(&'static str, &'static str)> {
    Some(match problem {
        Problem::Blocked(PairingBlock::Conflict(running)) => {
            text::operation_running(language, running)
        }
        Problem::Blocked(PairingBlock::DongleStopped) => text::dongle_stopped(language),
        Problem::Blocked(PairingBlock::HubRunning) => text::hub_running(language),
        Problem::Blocked(PairingBlock::DongleMissing) => text::dongle_missing(language),
        Problem::Blocked(PairingBlock::CaptureOverflow) => text::dongle_fault(language),
        Problem::Blocked(PairingBlock::HubAppeared) => text::hub_started(language),
        Problem::Blocked(PairingBlock::FeatureUnavailable) => return None,
        Problem::OpenFailed => (
            dialogs::pairing_open_failed(language),
            dialogs::replug_dongle(language),
        ),
    })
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

fn primary(ui: &mut egui::Ui, text: &str, width: f32, focus: bool, notice: Option<&str>) -> bool {
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::hover());
    if let Some(notice) = notice {
        mark(
            ui.painter(),
            row.left_center() + vec2(8.0, 0.0),
            16.0,
            &DeviceTone::Fault,
            FAULT,
        );
        label(
            ui.painter(),
            row.left_center() + vec2(24.0, 0.0),
            notice,
            14.0,
            false,
            INK_2,
        );
    }
    let bounds = Rect::from_min_size(row.right_top() - vec2(width, 0.0), vec2(width, 34.0));
    let clicked = pill(ui, bounds, text, true, true);
    if focus {
        let id = ui.scope_id().with(text);
        ui.memory_mut(|memory| memory.request_focus(id));
    }
    clicked
}

fn steps(ui: &mut egui::Ui, language: Language, view: &PairingView) {
    let message = if crate::ui::pairing::admission_ended(view) {
        Some((
            dialogs::pairing_ended(language),
            dialogs::pair_again(language),
        ))
    } else if view.free == 0 {
        Some((
            dialogs::pairing_full(language),
            dialogs::unpair_unused(language),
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
            ("1", dialogs::press_power_button(language)),
            ("2", dialogs::hold_power_button(language)),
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

fn offline(
    ui: &mut egui::Ui,
    language: Language,
    view: &PairingView,
    tail_length: usize,
) -> Option<PairingAction> {
    if view.offline.is_empty() || !view.unpair_available() {
        return None;
    }
    ui.add_space(12.0);
    let (area, _) = ui.allocate_exact_size(
        vec2(ui.available_width(), 44.0 * view.offline.len() as f32),
        Sense::hover(),
    );
    ui.painter().rect_filled(area, 6, PANEL_2);
    let remove_label = common::unpair(language);
    let mut action = None;
    for (index, entry) in view.offline.iter().enumerate() {
        let row = Rect::from_min_size(
            area.min + vec2(0.0, 44.0 * index as f32),
            vec2(area.width(), 44.0),
        );
        if index > 0 {
            ui.painter()
                .line_segment([row.left_top(), row.right_top()], Stroke::new(1.0, LINE));
        }
        draw_tracker_scaled(
            ui.painter(),
            row.left_center() + vec2(12.0, -12.0),
            DARK_BODY,
            IDLE,
            2.0 / 3.0,
        );
        let serial = ui.painter().layout_job(serial_job(
            entry.serial.as_ref(),
            tail_length,
            row.width() - 228.0,
        ));
        let position = row.left_center() + vec2(54.0, -serial.size().y / 2.0);
        ui.interact(
            Rect::from_min_size(position, serial.size()),
            ui.scope_id().with(("offline-serial", entry.slot.index())),
            Sense::hover(),
        )
        .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, serial.text()));
        ui.painter().galley(position, serial, INK);
        let control = crate::ui::pairing::offline_control(entry);
        if control == UnpairControl::Busy {
            let bounds =
                Rect::from_min_size(row.right_center() - vec2(154.0, 14.0), vec2(142.0, 28.0));
            ui.painter().rect(
                bounds,
                6,
                Color32::TRANSPARENT,
                Stroke::new(1.0, LINE),
                StrokeKind::Inside,
            );
            super::unpair::busy(
                ui,
                language,
                bounds,
                16.0,
                ("offline", entry.slot.index(), entry.rev.0),
            );
        } else if let UnpairControl::Ready(remove) = control {
            let bounds =
                Rect::from_min_size(row.right_center() - vec2(154.0, 14.0), vec2(142.0, 28.0));
            let response = ui.interact(
                bounds,
                ui.scope_id()
                    .with(("offline-unpair", entry.slot.index(), entry.rev.0)),
                Sense::click(),
            );
            response
                .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, remove_label));
            ui.painter().rect(
                bounds,
                6,
                if response.hovered() {
                    LINE
                } else {
                    Color32::TRANSPARENT
                },
                Stroke::new(1.0, IDLE),
                StrokeKind::Inside,
            );
            ui.painter().text(
                bounds.center(),
                Align2::CENTER_CENTER,
                remove_label,
                font(13.0, true),
                INK,
            );
            focus_ring(ui.painter(), bounds, response.has_focus());
            if response.clicked() {
                action = Some(remove);
            }
        }
    }
    action
}

fn cards(
    ui: &mut egui::Ui,
    language: Language,
    view: &PairingView,
    tail_length: usize,
    motion: &crate::ui::pairing::CardMotion,
    now: f64,
    enabled: bool,
) -> Option<PairingAction> {
    let serials: Vec<_> = view
        .trackers
        .iter()
        .map(|tracker| {
            ui.painter().layout_job(serial_job(
                if tracker.pending {
                    None
                } else {
                    tracker.serial.as_ref()
                },
                tail_length,
                SLOT_WIDTH - 16.0,
            ))
        })
        .collect();
    let height = serials
        .iter()
        .map(|serial| 16.0 + 48.0 + 10.0 + serial.size().y + 14.0)
        .fold(SLOT_HEIGHT, f32::max);
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let mut action = None;
    for (index, tracker) in view.trackers.iter().enumerate() {
        let bounds = Rect::from_min_size(
            row.min + vec2(index as f32 * (SLOT_WIDTH + SLOT_GAP), 0.0),
            vec2(SLOT_WIDTH, height),
        );
        let mut card_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(bounds)
                .id_salt(("pairing-card", tracker.conn.0)),
        );
        card_ui.multiply_opacity(motion.opacity(tracker.conn, now));
        draw_tracker_card(&card_ui, bounds, tracker, &serials[index]);
        let button = Rect::from_min_size(bounds.right_top() + vec2(-28.0, 4.0), vec2(24.0, 24.0));
        match crate::ui::pairing::tracker_control(tracker) {
            UnpairControl::Busy => {
                super::unpair::busy(
                    &mut card_ui,
                    language,
                    button,
                    16.0,
                    ("card", tracker.rev.0),
                );
            }
            UnpairControl::Ready(remove) => {
                if unpair_button(&mut card_ui, language, button, tracker.rev.0) {
                    action = Some(remove);
                }
            }
            UnpairControl::Hidden => {}
        }
    }
    if view.waiting {
        let min = row.min + vec2(view.trackers.len() as f32 * (SLOT_WIDTH + SLOT_GAP), 0.0);
        let bounds = Rect::from_min_size(min, vec2(SLOT_WIDTH, height));
        let painter = ui.painter();
        painter.rect_filled(bounds, 8, BG);
        let outline = [
            bounds.left_top(),
            bounds.right_top(),
            bounds.right_bottom(),
            bounds.left_bottom(),
            bounds.left_top(),
        ];
        painter.extend(Shape::dashed_line(
            &outline,
            Stroke::new(2.0, WAIT),
            6.0,
            4.0,
        ));
        let light_color = if enabled {
            WAIT.gamma_multiply(0.825 + 0.175 * (TAU * (now % 1.6) as f32 / 1.6).cos())
        } else {
            WAIT
        };
        light(painter, bounds.center(), 24.0, true, light_color);
    }
    action
}

fn draw_tracker_card(
    ui: &egui::Ui,
    bounds: Rect,
    tracker: &PairingTrackerView,
    serial: &std::sync::Arc<egui::Galley>,
) {
    let painter = ui.painter();
    painter.rect(bounds, 8, PANEL_2, Stroke::new(2.0, OK), StrokeKind::Inside);
    draw_tracker_scaled(
        painter,
        bounds.center_top() + vec2(-30.0, 16.0),
        INK,
        PANEL,
        4.0 / 3.0,
    );
    let text_bounds = Rect::from_min_size(
        pos2(
            bounds.center().x - serial.size().x / 2.0,
            bounds.top() + 74.0,
        ),
        serial.size(),
    );
    ui.interact(
        text_bounds,
        ui.scope_id().with(("pairing-serial", tracker.conn.0)),
        Sense::hover(),
    )
    .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, serial.text()));
    painter.galley(text_bounds.min, std::sync::Arc::clone(serial), INK);
}

fn serial_job(
    serial: Option<&openut_core::tracker::Serial>,
    tail_length: usize,
    width: f32,
) -> LayoutJob {
    let (prefix, tail) = serial.map_or(("—", ""), |serial| {
        crate::ui::view::serial_parts(serial, tail_length)
    });
    let mut job = LayoutJob::default();
    job.wrap.max_width = width;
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

#[cfg(test)]
fn slot_serial_job(serial: &openut_core::tracker::Serial, tail_length: usize) -> LayoutJob {
    serial_job(Some(serial), tail_length, SLOT_WIDTH - 16.0)
}

fn unpair_button(ui: &mut egui::Ui, language: Language, bounds: Rect, revision: u64) -> bool {
    let name = common::unpair(language);
    let response = hover_text(
        ui.interact(
            bounds,
            ui.scope_id().with(("unpair", revision)),
            Sense::click(),
        ),
        name,
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
    if response.hovered() {
        ui.painter().rect_filled(bounds, 4, LINE);
    }
    super::unpair::icon(
        ui.painter(),
        bounds.center(),
        16.0,
        if response.hovered() { INK } else { INK_2 },
    );
    focus_ring(ui.painter(), bounds, response.has_focus());
    response.clicked()
}

fn cross_button(
    ui: &mut egui::Ui,
    bounds: Rect,
    title: &str,
    id: impl egui::AsIdSalt,
    size: f32,
    hover: Color32,
) -> bool {
    let response = hover_text(
        ui.interact(bounds, ui.scope_id().with(id), Sense::click()),
        title,
    );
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
    use openut_runtime::pairing::PairingNotice;

    const JA: Language = Language::Ja;
    const TITLE: &str = "トラッカーのペアリング";
    const REMOVE: &str = "ペアリングを解除";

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
        use openut_runtime::pairing::PairingInput;
        use openut_runtime::pairing::{Pairing, PairingConfig};
        use openut_runtime::{ConnId, Slot};
        let mut flow = Pairing::new(PairingConfig::default());
        for (index, value) in ["W".repeat(32), "AB12".into()].into_iter().enumerate() {
            let slot = Slot::new(index as u8).unwrap();
            let conn = ConnId(index as u64 + 1);
            flow.apply(0, PairingInput::Connected { slot, conn }, Ok(()));
            flow.apply(
                1,
                PairingInput::Serial {
                    slot,
                    conn,
                    serial: Serial(value),
                },
                Ok(()),
            );
        }
        let mut view = flow.view();
        view.waiting = true;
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
                    cards(ui, JA, &view, 4, &Default::default(), 0.0, false);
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
            assert_eq!(cards.len(), 3);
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

    fn synthetic_view(count: usize, waiting: bool, all_recorded: bool) -> PairingView {
        use openut_core::tracker::Serial;
        use openut_runtime::pairing::{Pairing, PairingConfig, PairingInput};
        use openut_runtime::{ConnId, Slot};
        let mut flow = Pairing::new(PairingConfig::default());
        if all_recorded {
            flow.apply(
                0,
                PairingInput::Slots(
                    [openut_dongle::decode::SlotStatus {
                        status: 8,
                        timeout_ms: 0,
                        flags: 2,
                    }; 5],
                ),
                Ok(()),
            );
        }
        for index in 0..count {
            let slot = Slot::new(index as u8).unwrap();
            let conn = ConnId(index as u64 + 1);
            flow.apply(1, PairingInput::Connected { slot, conn }, Ok(()));
            flow.apply(
                2,
                PairingInput::Serial {
                    slot,
                    conn,
                    serial: Serial(format!("SYNTHAAAA{:04}", index + 1)),
                },
                Ok(()),
            );
        }
        let mut view = flow.view();
        view.waiting = waiting;
        view
    }

    fn render_contents(view: &PairingView) -> egui::FullOutput {
        let context = egui::Context::default();
        let mut fonts = egui::FontDefinitions::default();
        let regular = fonts.families[&egui::FontFamily::Proportional].clone();
        fonts
            .families
            .insert(super::super::fonts::bold_family(), regular);
        context.set_fonts(fonts);
        let mut output = egui::FullOutput::default();
        for _ in 0..2 {
            output = context.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(648.0, 500.0))),
                    ..Default::default()
                },
                |ui| {
                    steps(ui, JA, view);
                    offline(ui, JA, view, 4);
                    if !view.trackers.is_empty() || view.waiting {
                        cards(ui, JA, view, 4, &Default::default(), 0.0, false);
                    }
                },
            );
            output.textures_delta.clear();
        }
        output
    }

    fn render_dialog(context: &egui::Context, view: &PairingView) -> egui::FullOutput {
        let mut output = egui::FullOutput::default();
        let start = context.input(|input| input.time);
        for tick in 1..=3 {
            output = context.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 600.0))),
                    // Settle the area's sizing pass and fade before comparing exact paint colors.
                    time: Some(start + f64::from(tick)),
                    ..Default::default()
                },
                |ui| {
                    admission(ui, JA, view, 4, &mut Default::default(), false, false);
                },
            );
            output.textures_delta.clear();
        }
        output
    }

    fn dialog_bounds(output: &egui::FullOutput) -> Rect {
        fn frame_rect(shape: &Shape) -> Option<Rect> {
            match shape {
                Shape::Rect(shape) if shape.fill == PANEL && shape.rect.width() >= 720.0 => {
                    Some(shape.rect)
                }
                // egui groups a frame's shadow and rectangle into one shape.
                Shape::Vec(shapes) => shapes.iter().find_map(frame_rect),
                _ => None,
            }
        }
        output
            .shapes
            .iter()
            .find_map(|clipped| frame_rect(&clipped.shape))
            .expect("pairing dialog frame")
    }

    #[test]
    fn dialog_bounds_finds_the_actual_shadowed_frame_inside_nested_shapes() {
        let frame = modal(
            Id::unique("pairing-frame-bounds"),
            Margin::symmetric(36, 24),
        )
        .frame
        .expect("pairing modal supplies its frame");
        let content = Rect::from_min_size(pos2(100.0, 100.0), vec2(648.0, 112.0));
        let painted = frame.paint(content);
        assert!(
            matches!(&painted, Shape::Vec(_)),
            "the shadowed frame is a group"
        );
        let mut output = egui::FullOutput::default();
        output.shapes.push(egui::epaint::ClippedShape::new(
            Rect::EVERYTHING,
            Shape::Vec(vec![
                Shape::rect_filled(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 300.0)), 0, BG),
                Shape::Vec(vec![
                    Shape::rect_filled(
                        Rect::from_min_size(Pos2::ZERO, vec2(120.0, 112.0)),
                        8,
                        PANEL,
                    ),
                    painted,
                ]),
            ]),
        ));
        assert_eq!(dialog_bounds(&output), frame.widget_rect(content));
    }

    #[test]
    fn unpair_failure_shares_the_done_row_without_resizing_the_dialog() {
        let context = egui::Context::default();
        context.set_fonts(super::super::fonts::load().expect("Windows Japanese UI fonts"));
        let mut view = synthetic_view(3, true, false);
        let initial = render_dialog(&context, &view);
        let initial_bounds = dialog_bounds(&initial);
        for notice in [PairingNotice::TrackerChanged, PairingNotice::UnpairFailed] {
            view.notice = Some(notice);
            let output = render_dialog(&context, &view);
            assert_eq!(dialog_bounds(&output), initial_bounds);
            let message = output
                .shapes
                .iter()
                .find_map(|clipped| match &clipped.shape {
                    Shape::Text(shape)
                        if shape.galley.text()
                            == "ペアリングを解除できませんでした。もう一度押してください" =>
                    {
                        Some(shape)
                    }
                    _ => None,
                })
                .expect("approved unpair failure copy inside the dialog");
            assert_eq!(message.galley.rows.len(), 1);
            assert!(message.galley.job.sections.iter().all(|section| {
                section.format.font_id == font(14.0, false) && section.format.color == INK_2
            }));
            let content_left = output
                .shapes
                .iter()
                .find_map(|clipped| match &clipped.shape {
                    Shape::Text(shape) if shape.galley.text() == TITLE => Some(shape.pos.x),
                    _ => None,
                })
                .expect("dialog title");
            let done = output
                .shapes
                .iter()
                .find_map(|clipped| match &clipped.shape {
                    Shape::Rect(shape)
                        if shape.fill == INK && shape.rect.size() == vec2(148.0, 34.0) =>
                    {
                        Some(shape.rect)
                    }
                    _ => None,
                })
                .expect("done button");
            let text_bounds = Rect::from_min_size(message.pos, message.galley.size());
            assert_eq!(text_bounds.center().y, done.center().y);
            assert_eq!(text_bounds.left(), content_left + 24.0);
            assert!(text_bounds.right() <= done.left() - 16.0);
            assert!(output.shapes.iter().any(|clipped| matches!(&clipped.shape,
                Shape::Path(shape) if shape.fill == FAULT && shape.points.len() == 3
                    && shape.points[0] == pos2(content_left + 8.0, done.center().y - 16.0 * 0.42)
            )));
        }
        view.notice = None;
        let cleared = render_dialog(&context, &view);
        assert_eq!(dialog_bounds(&cleared), initial_bounds);
        assert!(
            !cleared.shapes.iter().any(|clipped| matches!(&clipped.shape,
                Shape::Text(shape) if shape.galley.text().contains("解除できませんでした")
            ))
        );
    }

    #[test]
    fn empty_opening_reserves_the_card_row_until_admission_starts() {
        use openut_dongle::decode::SlotStatus;
        use openut_runtime::SendOutcome;
        use openut_runtime::pairing::{Pairing, PairingConfig, PairingInput, PairingOutput};

        let context = egui::Context::default();
        context.set_fonts(super::super::fonts::load().expect("Windows Japanese UI fonts"));
        let mut flow = Pairing::new(PairingConfig::default());
        let sends = flow.apply(0, PairingInput::Action(PairingAction::Open), Ok(()));
        let [PairingOutput::Send(query)] = sends.as_slice() else {
            panic!("initial slot query")
        };
        let query = *query;
        let opening = flow.view();
        assert_eq!(opening.state, PairingState::Opening);
        assert!(!opening.waiting && opening.trackers.is_empty());
        let before = render_dialog(&context, &opening);
        assert!(!before.shapes.iter().any(|clipped| matches!(&clipped.shape,
            Shape::Rect(shape) if shape.fill == BG && shape.rect.width() == SLOT_WIDTH
        )));
        flow.apply(
            1,
            PairingInput::SendOutcome {
                send: query,
                outcome: SendOutcome::Sent,
            },
            Ok(()),
        );
        let opening_sends = flow.apply(
            2,
            PairingInput::QueryReply {
                seq: query.seq,
                slots: [SlotStatus {
                    status: 3,
                    timeout_ms: 0,
                    flags: 0,
                }; 5],
            },
            Ok(()),
        );
        for output in opening_sends {
            let PairingOutput::Send(send) = output else {
                panic!("admission command")
            };
            flow.apply(
                3,
                PairingInput::SendOutcome {
                    send,
                    outcome: SendOutcome::Sent,
                },
                Ok(()),
            );
        }
        let waiting = flow.view();
        assert!(waiting.waiting && waiting.trackers.is_empty());
        let after = render_dialog(&context, &waiting);
        assert_eq!(dialog_bounds(&before), dialog_bounds(&after));
        assert!(after.shapes.iter().any(|clipped| matches!(&clipped.shape,
            Shape::Rect(shape) if shape.fill == BG && shape.rect.size() == vec2(SLOT_WIDTH, SLOT_HEIGHT)
        )));
        let mut without_row = waiting.clone();
        without_row.waiting = false;
        let no_cards = render_dialog(&context, &without_row);
        assert!(
            dialog_bounds(&after).height() - dialog_bounds(&no_cards).height()
                >= 24.0 + SLOT_HEIGHT
        );
    }

    #[test]
    fn connected_cards_are_left_packed_and_only_one_blue_waiting_card_is_added() {
        for count in [0, 1, 3, 5] {
            let view = synthetic_view(count, count < 5, false);
            let output = render_contents(&view);
            let cards: Vec<_> = output
                .shapes
                .iter()
                .filter_map(|clipped| match &clipped.shape {
                    Shape::Rect(shape)
                        if shape.rect.width() == SLOT_WIDTH
                            && [BG, PANEL_2].contains(&shape.fill) =>
                    {
                        Some(shape)
                    }
                    _ => None,
                })
                .collect();
            assert_eq!(cards.len(), count + usize::from(count < 5));
            for (index, card) in cards.iter().enumerate() {
                assert_eq!(
                    card.rect.left(),
                    cards[0].rect.left() + index as f32 * (SLOT_WIDTH + SLOT_GAP)
                );
                assert_eq!(card.rect.height(), cards[0].rect.height());
                if index < count {
                    assert_eq!(card.stroke, Stroke::new(2.0, OK));
                    assert_eq!(card.stroke_kind, StrokeKind::Inside);
                } else {
                    assert_eq!(card.fill, BG);
                }
            }
            assert!(
                !output.shapes.iter().any(
                    |clipped| matches!(&clipped.shape, Shape::Circle(shape) if shape.fill == OK)
                )
            );
        }
    }

    #[test]
    fn busy_card_and_offline_entrances_show_a_spinner_without_dispatching_another_action() {
        use openut_runtime::pairing::UnpairEntry;
        for offline_list in [false, true] {
            let mut view = synthetic_view(3, false, offline_list);
            if offline_list {
                view.offline[0].unpair = UnpairEntry::Busy;
            } else {
                view.trackers[0].unpair = UnpairEntry::Busy;
            }
            let context = egui::Context::default();
            let mut fonts = egui::FontDefinitions::default();
            let regular = fonts.families[&egui::FontFamily::Proportional].clone();
            fonts
                .families
                .insert(super::super::fonts::bold_family(), regular);
            context.set_fonts(fonts);
            let frame = |events| {
                let mut action = None;
                let mut output = context.run_ui(
                    egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 400.0))),
                        time: Some(0.25),
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        action = if offline_list {
                            offline(ui, JA, &view, 4)
                        } else {
                            cards(ui, JA, &view, 4, &Default::default(), 0.0, false)
                        };
                    },
                );
                output.textures_delta.clear();
                (action, output)
            };
            frame(vec![]);
            let (_, output) = frame(vec![]);
            let button = if offline_list {
                output
                    .shapes
                    .iter()
                    .find_map(|clipped| match &clipped.shape {
                        Shape::Rect(shape)
                            if shape.rect.size() == vec2(142.0, 28.0)
                                && shape.stroke == Stroke::new(1.0, LINE) =>
                        {
                            Some(shape.rect)
                        }
                        _ => None,
                    })
                    .expect("busy offline button keeps its outlined frame")
            } else {
                let card = output
                    .shapes
                    .iter()
                    .find_map(|clipped| match &clipped.shape {
                        Shape::Rect(shape)
                            if shape.rect.width() == SLOT_WIDTH && shape.fill == PANEL_2 =>
                        {
                            Some(shape.rect)
                        }
                        _ => None,
                    })
                    .unwrap();
                Rect::from_min_size(card.right_top() + vec2(-28.0, 4.0), vec2(24.0, 24.0))
            };
            let spinner = Rect::from_center_size(button.center(), vec2(16.0, 16.0));
            assert!(output.shapes.iter().any(|clipped| matches!(&clipped.shape,
                Shape::Path(path) if path.points.len() >= 2
                    && path.points.iter().all(|point| spinner.contains(*point))
            )));
            for pressed in [true, false] {
                let (action, _) = frame(vec![
                    egui::Event::PointerMoved(button.center()),
                    egui::Event::PointerButton {
                        pos: button.center(),
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ]);
                assert_eq!(action, None);
            }
            // The other entrance retains its ordinary action and has no pending UI state.
            let other = if offline_list {
                view.offline[1].unpair_action()
            } else {
                view.trackers[1].unpair_action()
            };
            assert!(other.is_some());
        }
    }

    #[test]
    fn pending_identity_is_a_dash_without_an_unpair_icon_and_late_identity_keeps_the_card() {
        let mut view = synthetic_view(1, true, false);
        view.trackers[0].pending = true;
        let output = render_contents(&view);
        assert!(output.shapes.iter().any(
            |clipped| matches!(&clipped.shape, Shape::Text(shape) if shape.galley.text() == "—")
        ));
        assert!(!output.shapes.iter().any(|clipped| matches!(&clipped.shape, Shape::Text(shape) if shape.galley.text().starts_with("SYNTH"))));
        let unpair_strokes = |output: &egui::FullOutput| {
            output.shapes.iter().filter(|clipped| matches!(&clipped.shape, Shape::Path(shape) if (shape.stroke.width - 1.36).abs() < 0.001)).count()
        };
        assert_eq!(unpair_strokes(&output), 0);
        view.trackers[0].pending = false;
        let identified = render_contents(&view);
        assert!(unpair_strokes(&identified) > 0);
    }

    #[test]
    fn full_offline_records_are_a_separate_list_and_disabled_scope_hides_its_actions() {
        let view = synthetic_view(3, false, true);
        assert_eq!(view.offline.len(), 2);
        let output = render_contents(&view);
        let texts: Vec<_> = output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                Shape::Text(shape) => Some(shape.galley.text()),
                _ => None,
            })
            .collect();
        assert_eq!(texts.iter().filter(|&&text| text == REMOVE).count(), 2);
        assert!(texts.contains(&"使わないトラッカーのペアリングを解除してください"));
        assert!(output.shapes.iter().any(|clipped| matches!(&clipped.shape, Shape::Rect(shape) if shape.rect.height() == 88.0 && shape.rect.width() == 648.0 && shape.fill == PANEL_2)));
        let full = render_contents(&synthetic_view(5, false, false));
        assert!(full.shapes.iter().any(|clipped| matches!(&clipped.shape, Shape::Text(shape) if shape.galley.text() == "ペアリングできるのは5台までです")));
        use openut_runtime::pairing::{Pairing, PairingConfig, PairingInput};
        let mut disabled = Pairing::new(PairingConfig::default());
        disabled.apply(
            0,
            PairingInput::Slots(
                [openut_dongle::decode::SlotStatus {
                    status: 8,
                    timeout_ms: 0,
                    flags: 2,
                }; 5],
            ),
            Err(PairingBlock::FeatureUnavailable),
        );
        let hidden = render_contents(&disabled.view());
        assert!(!hidden.shapes.iter().any(
            |clipped| matches!(&clipped.shape, Shape::Text(shape) if shape.galley.text() == REMOVE)
        ));
        assert!(hidden.shapes.iter().any(|clipped| matches!(&clipped.shape, Shape::Text(shape) if shape.galley.text() == "使わないトラッカーのペアリングを解除してください")));
    }

    fn pairing_for_render_after_query(
        slots: [openut_dongle::decode::SlotStatus; 5],
    ) -> openut_runtime::pairing::Pairing {
        use openut_command::CommandId;
        use openut_runtime::SendOutcome;
        use openut_runtime::pairing::{Pairing, PairingConfig, PairingInput, PairingOutput};
        let mut flow = Pairing::new(PairingConfig::default());
        let sends = flow.apply(0, PairingInput::Action(PairingAction::Open), Ok(()));
        let query = sends
            .into_iter()
            .find_map(|output| match output {
                PairingOutput::Send(send) if send.id == CommandId::Dc04 => Some(send),
                _ => None,
            })
            .expect("opening queries the current slots");
        flow.apply(
            1,
            PairingInput::SendOutcome {
                send: query,
                outcome: SendOutcome::Sent,
            },
            Ok(()),
        );
        let sends = flow.apply(
            2,
            PairingInput::QueryReply {
                seq: query.seq,
                slots,
            },
            Ok(()),
        );
        for output in sends {
            let PairingOutput::Send(send) = output else {
                continue;
            };
            assert_eq!(send.id, CommandId::Dc03a);
            flow.apply(
                3,
                PairingInput::SendOutcome {
                    send,
                    outcome: SendOutcome::Sent,
                },
                Ok(()),
            );
        }
        flow
    }

    fn assert_ended_advice_without_waiting_or_long_press(view: &PairingView) {
        let output = render_contents(view);
        let texts: Vec<_> = output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                Shape::Text(shape) => Some(shape.galley.text()),
                _ => None,
            })
            .collect();
        assert!(texts.contains(&"ペアリングの受付が終わりました"));
        assert!(texts.contains(&"もう一度ペアリングするには、閉じてから開き直してください"));
        assert!(!texts.contains(&"電源ボタンを2秒長押ししてください"));
        assert!(!output.shapes.iter().any(|clipped| matches!(&clipped.shape,
            Shape::Rect(shape) if shape.rect.width() == SLOT_WIDTH && shape.fill == BG
        )));
    }

    #[test]
    fn refreshed_admission_end_replaces_long_press_instructions_before_timeout() {
        use openut_dongle::decode::SlotStatus;
        use openut_runtime::pairing::{PairingInput, PairingState};
        let empty = [SlotStatus {
            status: 3,
            timeout_ms: 0,
            flags: 0,
        }; 5];
        let mut flow = pairing_for_render_after_query(empty);
        let active = flow.view();
        assert_eq!(active.state, PairingState::Open);
        assert!(active.waiting);
        assert!(
            render_contents(&active)
                .shapes
                .iter()
                .any(|clipped| matches!(&clipped.shape,
                    Shape::Text(shape) if shape.galley.text() == "電源ボタンを2秒長押ししてください"
                ))
        );
        // The refreshed flags report admission closed, long before the 600-second limit.
        assert!(flow.apply(4, PairingInput::Slots(empty), Ok(())).is_empty());
        let ended = flow.view();
        assert_eq!(ended.state, PairingState::Open);
        assert_eq!(ended.notice, None);
        assert_eq!(ended.free, 5);
        assert!(!ended.waiting);
        assert_ended_advice_without_waiting_or_long_press(&ended);
    }

    #[test]
    fn reclaimed_full_records_show_end_advice_without_reopening_admission() {
        use openut_dongle::decode::SlotStatus;
        use openut_runtime::pairing::{PairingInput, PairingState};
        let mut flow = pairing_for_render_after_query(
            [SlotStatus {
                status: 5,
                timeout_ms: 0,
                flags: 2,
            }; 5],
        );
        let full = flow.view();
        assert_eq!(full.state, PairingState::Full);
        assert_eq!(full.free, 0);
        let output = render_contents(&full);
        assert!(output.shapes.iter().any(|clipped| matches!(&clipped.shape,
            Shape::Text(shape) if shape.galley.text() == "ペアリングできるのは5台までです"
        )));
        assert!(!output.shapes.iter().any(|clipped| matches!(&clipped.shape,
            Shape::Text(shape) if shape.galley.text() == "ペアリングの受付が終わりました"
        )));
        assert!(
            flow.apply(
                4,
                PairingInput::Slots(
                    [SlotStatus {
                        status: 3,
                        timeout_ms: 0,
                        flags: 0
                    }; 5]
                ),
                Ok(())
            )
            .is_empty()
        );
        let ended = flow.view();
        assert_eq!(ended.state, PairingState::Full);
        assert_eq!(ended.notice, None);
        assert_eq!(ended.free, 5);
        assert!(!ended.waiting);
        assert_ended_advice_without_waiting_or_long_press(&ended);
    }

    #[test]
    fn full_admission_always_offers_the_same_unpair_instruction() {
        for connected in [0, 3, 5] {
            let view = synthetic_view(connected, false, true);
            assert_eq!(view.free, 0);
            assert_eq!(view.offline.is_empty(), connected == 5);
            let output = render_contents(&view);
            let texts = output
                .shapes
                .iter()
                .filter_map(|clipped| match &clipped.shape {
                    Shape::Text(shape) => Some(shape.galley.text()),
                    _ => None,
                })
                .collect::<Vec<_>>();
            assert_eq!(
                texts
                    .iter()
                    .filter(|&&text| text == "ペアリングできるのは5台までです")
                    .count(),
                1
            );
            assert!(texts.contains(&"使わないトラッカーのペアリングを解除してください"));
            assert!(!texts.iter().any(|text| text.contains("VIVE Hub")));
        }
    }

    #[test]
    fn opening_query_keeps_pairing_instructions_until_admission_is_decided() {
        use openut_runtime::pairing::{Pairing, PairingConfig, PairingInput, PairingState};
        let mut flow = Pairing::new(PairingConfig::default());
        flow.apply(0, PairingInput::Action(PairingAction::Open), Ok(()));
        let opening = flow.view();
        assert_eq!(opening.state, PairingState::Opening);
        assert!(!opening.waiting);
        let output = render_contents(&opening);
        assert!(output.shapes.iter().any(|clipped| matches!(&clipped.shape,
            Shape::Text(shape) if shape.galley.text() == "電源ボタンを2秒長押ししてください"
        )));
        assert!(!output.shapes.iter().any(|clipped| matches!(&clipped.shape,
            Shape::Text(shape) if shape.galley.text() == "ペアリングの受付が終わりました"
        )));
    }

    #[test]
    fn expired_admission_has_no_waiting_card_and_explains_how_to_start_again() {
        let mut view = synthetic_view(3, false, false);
        view.notice = Some(PairingNotice::OpenExpired);
        let output = render_contents(&view);
        assert!(output.shapes.iter().any(|clipped| matches!(&clipped.shape, Shape::Text(shape) if shape.galley.text() == "ペアリングの受付が終わりました")));
        assert!(output.shapes.iter().any(|clipped| matches!(&clipped.shape, Shape::Text(shape) if shape.galley.text() == "もう一度ペアリングするには、閉じてから開き直してください")));
        assert!(!output.shapes.iter().any(|clipped| matches!(&clipped.shape, Shape::Rect(shape) if shape.rect.width() == SLOT_WIDTH && shape.fill == BG)));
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
                reason_text(JA, Problem::Blocked(PairingBlock::Conflict(conflict))),
                Some(text::operation_running(JA, conflict))
            );
        }
        assert_eq!(
            reason_text(JA, Problem::Blocked(PairingBlock::DongleStopped)),
            Some(text::dongle_stopped(JA))
        );
    }

    #[test]
    fn unavailable_pairing_closes_without_rendering_a_reason() {
        let context = egui::Context::default();
        let mut closed = false;
        let mut output = context.run_ui(Default::default(), |ui| {
            closed = reason(
                ui,
                JA,
                Problem::Blocked(PairingBlock::FeatureUnavailable),
                true,
            );
        });
        output.textures_delta.clear();
        assert!(closed);
        assert!(
            !output
                .shapes
                .iter()
                .any(|clipped| matches!(&clipped.shape, Shape::Text(_)))
        );
    }

    #[test]
    fn offline_records_with_free_space_do_not_render_cards_or_an_offline_panel() {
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
                    cards(ui, JA, &view, 4, &Default::default(), 0.0, false);
                    offline(ui, JA, &view, 4);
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
                &clipped.shape, Shape::Rect(shape) if [BG, PANEL_2].contains(&shape.fill)
            )));
        }
    }

    #[test]
    fn latched_safety_reasons_explain_the_cause_and_restart_instead_of_trial_flags() {
        for block in [PairingBlock::CaptureOverflow, PairingBlock::HubAppeared] {
            let (title, body) = reason_text(JA, Problem::Blocked(block)).unwrap();
            assert!(title.contains("操作を止めています"));
            assert!(body.contains("OpenUT") && body.contains("再起動してください"));
            assert!(!body.contains("--try"));
        }
        assert!(
            reason_text(JA, Problem::Blocked(PairingBlock::CaptureOverflow))
                .unwrap()
                .0
                .contains("ドングルとの通信に問題が起きたので")
        );
        assert!(
            reason_text(JA, Problem::Blocked(PairingBlock::HubAppeared))
                .unwrap()
                .1
                .contains("VIVE Hubを終了")
        );
        assert_eq!(
            reason_text(JA, Problem::Blocked(PairingBlock::FeatureUnavailable)),
            None
        );
        assert_eq!(
            reason_text(JA, Problem::Blocked(PairingBlock::HubRunning))
                .unwrap()
                .1,
            "VIVE Hubを終了してから、やり直してください"
        );
    }
}
