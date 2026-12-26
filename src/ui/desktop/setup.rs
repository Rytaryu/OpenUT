//! The existing setup-entry reason dialog shared by all trials.

use super::{fonts, render};
use crate::ui::setup::model;
use eframe::egui;
use openut::language::Language;
use openut::text::common;
use openut_runtime::setup::Failure;

pub(super) fn blocked_dialog(
    ui: &mut egui::Ui,
    language: Language,
    reason: Failure,
    focus: bool,
) -> bool {
    let message = model::blocked(language, reason);
    let close = common::close(language);
    let modal = egui::Modal::new(egui::Id::unique("setup-entry-blocked"))
        .backdrop_color(egui::Color32::from_rgba_unmultiplied(8, 10, 14, 158))
        .frame(
            egui::Frame::NONE
                .corner_radius(8)
                .fill(egui::Color32::from_rgb(0x1c, 0x21, 0x2b))
                .inner_margin(24),
        );
    let modal = super::frame::show_modal(ui, modal, |ui| {
        ui.set_width(392.0);
        let font = |size, family| egui::FontId::new(size, family);
        ui.label(
            egui::RichText::new(message.heading.replace('|', ""))
                .font(font(16.0, fonts::bold_family())),
        );
        ui.add_space(6.0);
        ui.label(
            egui::RichText::new(message.detail.replace('|', ""))
                .font(font(14.0, egui::FontFamily::Proportional))
                .color(egui::Color32::from_rgb(0xa2, 0xab, 0xba)),
        );
        ui.add_space(24.0);
        let (row, _) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), 34.0), egui::Sense::hover());
        let rect = egui::Rect::from_min_size(
            row.right_top() - egui::vec2(88.0, 0.0),
            egui::vec2(88.0, 34.0),
        );
        if focus {
            ui.memory_mut(|memory| memory.request_focus(ui.scope_id().with(close)));
        }
        render::pill(ui, rect, close, true, true)
    });
    modal.inner
        || modal.is_top_modal
            && !modal.any_popup_open
            && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
}
