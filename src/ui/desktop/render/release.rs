//! Informational release cards and the explicit VIVE Hub choice.

use eframe::egui::{self, Color32, Id, Margin, Rect, RichText, Sense, Stroke, pos2, vec2};

use openut::language::Language;
use openut::text::{common, dialogs};

use super::{INK, INK_2, LINE, PANEL, font, pill};
use crate::ui::release::{Card, HubChoice, HubQuestion, Tone};

pub(super) fn cards(ui: &mut egui::Ui, language: Language, cards: &[Card]) {
    for card in cards {
        ui.add_space(8.0);
        let available = ui.available_width();
        let right_button = if card.help { 116.0 } else { 0.0 };
        let headline = ui.painter().layout(
            card.headline.clone(),
            font(14.0, true),
            INK,
            (available - 56.0 - right_button).max(1.0),
        );
        let action = card.action.map(|text| {
            ui.painter().layout(
                text.to_owned(),
                font(14.0, false),
                INK_2,
                (available - 56.0 - right_button).max(1.0),
            )
        });
        let height =
            32.0 + headline.size().y + action.as_ref().map_or(0.0, |action| action.size().y + 6.0);
        let (bounds, _) = ui.allocate_exact_size(vec2(available, height), Sense::hover());
        ui.painter().rect_filled(bounds, 8, PANEL);
        let marker = bounds.min + vec2(20.0, 24.0);
        let tone = match card.tone {
            Tone::Ok => crate::ui::view::DeviceTone::Ok,
            Tone::Waiting => crate::ui::view::DeviceTone::Waiting,
            _ => crate::ui::view::DeviceTone::Fault,
        };
        super::mark(ui.painter(), marker, 16.0, &tone, INK_2);
        let top = bounds.min + vec2(40.0, 16.0);
        let headline_height = headline.size().y;
        ui.painter().galley(top, headline, INK);
        if let Some(action) = action {
            ui.painter()
                .galley(top + vec2(0.0, headline_height + 6.0), action, INK_2);
        }
        if card.help
            && pill(
                ui,
                Rect::from_min_size(
                    pos2(bounds.right() - 120.0, bounds.top() + 11.0),
                    vec2(104.0, 30.0),
                ),
                common::open_steps(language),
                true,
                false,
            )
        {
            ui.ctx().open_url(egui::OpenUrl::new_tab(
                openut::build_info::current().driver_guide_url(),
            ));
        }
    }
}

pub(in crate::ui::desktop) fn hub_question(
    ui: &mut egui::Ui,
    language: Language,
    state: &HubQuestion,
) -> Option<HubChoice> {
    let modal = egui::Modal::new(Id::unique("release-hub-question"))
        .backdrop_color(Color32::from_rgba_unmultiplied(8, 10, 14, 158))
        .frame(
            egui::Frame::NONE
                .fill(PANEL)
                .stroke(Stroke::new(1.0, LINE))
                .corner_radius(10)
                .inner_margin(Margin::same(24)),
        );
    let result = super::super::frame::show_modal(ui, modal, |ui| {
        ui.set_width(432.0);
        ui.label(
            RichText::new(dialogs::hub_driver_is_on(language))
                .font(font(16.0, true))
                .color(INK),
        );
        ui.add_space(8.0);
        ui.add(
            egui::Label::new(
                RichText::new(dialogs::hub_driver_explained(language))
                    .font(font(14.0, false))
                    .color(INK_2),
            )
            .wrap(),
        );
        if let Some(notice) = state.notice {
            let notice = notice.inline(language);
            ui.add_space(12.0);
            let height = notice.text.lines().count() as f32 * 20.0;
            let (bounds, _) = ui.allocate_exact_size(vec2(432.0, height), Sense::hover());
            super::settings::release::notice(
                ui,
                language,
                Rect::from_min_size(bounds.min - vec2(16.0, 0.0), bounds.size()),
                bounds.top(),
                &notice,
            );
        }
        ui.add_space(24.0);
        let (row, _) = ui.allocate_exact_size(vec2(432.0, 34.0), Sense::hover());
        let mut action = None;
        let mut right = row.right();
        for (text, width, choice, primary) in [
            (common::disable(language), 104.0, HubChoice::Disable, true),
            (dialogs::not_now(language), 98.0, HubChoice::Later, false),
            (
                dialogs::never_ask(language),
                130.0,
                HubChoice::NeverAsk,
                false,
            ),
        ] {
            let bounds = Rect::from_min_size(pos2(right - width, row.top()), vec2(width, 34.0));
            if pill(ui, bounds, text, true, primary) {
                action = Some(choice);
            }
            right -= width + 8.0;
        }
        action
    });
    if result.is_top_modal
        && !result.any_popup_open
        && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
    {
        Some(HubChoice::Later)
    } else {
        result.inner
    }
}
