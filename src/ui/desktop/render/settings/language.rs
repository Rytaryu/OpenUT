use eframe::egui::{
    self, Color32, Key, Modifiers, Pos2, Rect, Sense, Stroke, StrokeKind, pos2, vec2,
};
use openut::config::UiLanguage;
use openut::language::Language;
use openut::text::{common, settings};

use super::{
    IDLE, INK, INK_2, LINE, PANEL, PANEL_2, SettingsView, focus_ring, font, inline_error, label,
};
use crate::ui::view::settings::{SettingRow, SettingsState};

const ROW_HEIGHT: f32 = 52.0;
const CHOICE_HEIGHT: f32 = 32.0;

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum MenuInput {
    None,
    Dismiss,
    Move(isize),
    Pick,
}

impl MenuInput {
    pub(super) fn read(ui: &egui::Ui, open: bool) -> Self {
        if !open {
            return Self::None;
        }
        let action = ui.input_mut(|input| {
            // Tab and Shift+Tab dismiss without moving focus out of the control.
            if input.consume_key(Modifiers::NONE, Key::Escape)
                | input.consume_key(Modifiers::NONE, Key::Tab)
            {
                Self::Dismiss
            } else if input.consume_key(Modifiers::NONE, Key::ArrowUp) {
                Self::Move(-1)
            } else if input.consume_key(Modifiers::NONE, Key::ArrowDown) {
                Self::Move(1)
            } else if input.consume_key(Modifiers::NONE, Key::Enter)
                | input.consume_key(Modifiers::NONE, Key::Space)
            {
                Self::Pick
            } else {
                Self::None
            }
        });
        if action != Self::None {
            ui.memory_mut(|memory| memory.move_focus(egui::FocusDirection::None));
        }
        action
    }
}

pub(super) fn row(
    ui: &mut egui::Ui,
    view: SettingsView<'_>,
    state: &mut SettingsState,
    input: MenuInput,
) -> Option<UiLanguage> {
    let name = settings::language(view.language);
    let auto = settings::language_auto(view.language);
    let save_error = state.save_error == Some(SettingRow::Language);
    let notes = usize::from(state.language_font_failed) + usize::from(save_error);
    let (panel, _) = ui.allocate_exact_size(
        vec2(ui.available_width(), ROW_HEIGHT + 28.0 * notes as f32),
        Sense::hover(),
    );
    let row = Rect::from_min_size(panel.min, vec2(panel.width(), ROW_HEIGHT));
    let painter = ui.painter();
    painter.rect_filled(panel, 8, PANEL);
    label(
        painter,
        row.left_center() + vec2(20.0, 0.0),
        name,
        14.0,
        false,
        INK,
    );

    let auto_width = painter
        .layout_no_wrap(auto.to_owned(), font(14.0, false), INK)
        .size()
        .x;
    let width = 240.0_f32.max((auto_width + 68.0).ceil());
    let rect = Rect::from_min_size(
        row.right_center() - vec2(width + 16.0, 17.0),
        vec2(width, 34.0),
    );
    let response = ui
        .interact(rect, ui.scope_id().with("display-language"), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    response.widget_info(|| {
        let mut info = egui::WidgetInfo::labeled(egui::Role::ComboBox, ui.is_enabled(), name);
        info.current_text_value = Some(choice_name(view.selected_language, auto).to_owned());
        info
    });

    let choices = choices(view.released_languages);
    let mut picked = None;
    if ui.is_enabled() {
        let was_open = state.language_menu.is_some();
        if was_open && (input == MenuInput::Dismiss || response.clicked()) {
            state.language_menu = None;
            response.request_focus();
        } else if !was_open {
            let arrow_open = response.has_focus()
                && ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::ArrowDown));
            if arrow_open || response.clicked() {
                ui.memory_mut(|memory| memory.move_focus(egui::FocusDirection::None));
                state.language_menu = Some(
                    choices
                        .clone()
                        .position(|item| item == view.selected_language)
                        .unwrap_or(0),
                );
                response.request_focus();
            }
        }

        if let Some(mut highlighted) = state.language_menu {
            if let MenuInput::Move(direction) = input {
                highlighted = highlighted
                    .saturating_add_signed(direction)
                    .min(view.released_languages.len());
            }
            let popup = popup(&response, view, highlighted);
            highlighted = popup.highlighted;
            picked = popup.picked.or_else(|| {
                if input == MenuInput::Pick {
                    choices.clone().nth(highlighted)
                } else {
                    None
                }
            });
            if popup.open && picked.is_none() {
                state.language_menu = Some(highlighted);
            } else {
                state.language_menu = None;
                response.request_focus();
                // The popup was already painted in this pass.
                ui.ctx().request_repaint();
            }
        }
    }

    ui.ctx().accesskit_node_builder(response.id, |node| {
        node.set_has_popup(egui::accesskit::HasPopup::Listbox);
        node.set_expanded(state.language_menu.is_some());
    });
    let painter = ui.painter();
    let fill = if response.hovered() || state.language_menu.is_some() {
        PANEL_2
    } else {
        PANEL
    };
    painter.rect(rect, 6, fill, Stroke::new(1.0, IDLE), StrokeKind::Inside);
    globe(painter, rect.left_center() + vec2(20.0, 0.0));
    draw_choice(
        ui,
        rect.left_center() + vec2(36.0, 0.0),
        view.selected_language,
        auto,
    );
    rounded_line(
        painter,
        rect.right_center() - vec2(24.0, 6.0),
        [(2.5, 4.25), (6.0, 7.75), (9.5, 4.25)],
        Stroke::new(1.6, INK_2),
    );
    focus_ring(painter, rect, response.has_focus());

    if state.language_font_failed {
        inline_error(ui, row, settings::language_font_failed(view.language));
    }
    if save_error {
        let row = row.translate(vec2(
            0.0,
            if state.language_font_failed {
                28.0
            } else {
                0.0
            },
        ));
        inline_error(ui, row, common::save_failed(view.language));
    }
    picked.filter(|&choice| choice != view.selected_language)
}

struct PopupResult {
    open: bool,
    highlighted: usize,
    picked: Option<UiLanguage>,
}

fn popup(response: &egui::Response, view: SettingsView<'_>, mut highlighted: usize) -> PopupResult {
    let width = response.rect.width();
    let name = settings::language(view.language);
    let auto = settings::language_auto(view.language);
    let frame = egui::Frame::NONE
        .fill(PANEL_2)
        .stroke(Stroke::new(1.0, LINE))
        .corner_radius(6)
        .inner_margin(egui::Margin::same(3))
        .shadow(egui::Shadow {
            offset: [0, 8],
            blur: 24,
            spread: 0,
            color: Color32::from_black_alpha(102),
        });
    let mut open = true;
    let mut picked = None;
    let popup_id = egui::Popup::default_response_id(response);
    let pointer_moved = response
        .ctx
        .input(|input| input.pointer.delta() != egui::Vec2::ZERO);
    let popup = egui::Popup::from_response(response)
        .open_bool(&mut open)
        .align(egui::RectAlign::BOTTOM_END)
        .align_alternatives(&[])
        .gap(4.0)
        .width(width)
        .frame(frame)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .accessible_name(name)
        .show(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let rows: Vec<_> = choices(view.released_languages)
                .enumerate()
                .map(|(index, choice)| {
                    let (rect, _) =
                        ui.allocate_exact_size(vec2(width - 8.0, CHOICE_HEIGHT), Sense::hover());
                    let option = ui
                        .interact(rect, popup_id.with(index), Sense::click())
                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                    let checked = choice == view.selected_language;
                    option.widget_info(|| {
                        egui::WidgetInfo::labeled(
                            egui::Role::ListBoxOption,
                            ui.is_enabled(),
                            choice_name(choice, auto),
                        )
                    });
                    ui.ctx()
                        .accesskit_node_builder(option.id, |node| node.set_selected(checked));
                    if pointer_moved && option.hovered() {
                        highlighted = index;
                    }
                    if option.clicked() {
                        picked = Some(choice);
                    }
                    (rect, choice, checked)
                })
                .collect();
            let painter = ui.painter();
            for (index, (rect, choice, checked)) in rows.into_iter().enumerate() {
                if index == highlighted {
                    painter.rect_filled(rect, 4, LINE);
                }
                if checked {
                    rounded_line(
                        painter,
                        rect.left_center() + vec2(8.0, -8.0),
                        [(4.48, 8.32), (7.04, 10.88), (11.84, 5.76)],
                        Stroke::new(1.6, INK),
                    );
                }
                draw_choice(ui, rect.left_center() + vec2(32.0, 0.0), choice, auto);
            }
        });
    let ctx = &response.ctx;
    // The popup can be open during egui's invisible sizing pass. The
    // consumer resolves every controls ID, so only link to emitted nodes.
    if popup.is_some()
        && open
        && picked.is_none()
        && ctx
            .accesskit_node_builder(popup_id, |node| node.set_role(egui::Role::ListBox))
            .is_some()
    {
        let option_id = popup_id.with(highlighted);
        let has_option = ctx.has_accesskit_node(option_id);
        ctx.accesskit_node_builder(response.id, |node| {
            node.set_controls(vec![popup_id.accesskit_id()]);
            if has_option {
                node.set_active_descendant(option_id.accesskit_id());
            }
        });
    }
    PopupResult {
        open,
        highlighted,
        picked,
    }
}

fn choice_name(choice: UiLanguage, auto: &str) -> &str {
    match choice {
        UiLanguage::Auto => auto,
        UiLanguage::Manual(language) => language.name(),
    }
}

fn choices(released: &[Language]) -> impl Iterator<Item = UiLanguage> + Clone + '_ {
    std::iter::once(UiLanguage::Auto).chain(released.iter().copied().map(UiLanguage::Manual))
}

fn draw_choice(ui: &egui::Ui, left: Pos2, choice: UiLanguage, auto: &str) {
    match choice {
        UiLanguage::Auto => label(ui.painter(), left, auto, 14.0, false, INK),
        UiLanguage::Manual(language) => {
            let (width, texture) = name_texture(ui.ctx(), language);
            let min = left - vec2(0.0, 10.0);
            let scale = ui.pixels_per_point();
            let min = pos2(
                (min.x * scale).round() / scale,
                (min.y * scale).round() / scale,
            );
            ui.painter().image(
                texture.id(),
                Rect::from_min_size(min, vec2(width, 20.0)),
                Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)),
                INK,
            );
        }
    }
}

fn globe(painter: &egui::Painter, center: Pos2) {
    let stroke = Stroke::new(1.3, INK_2);
    painter.circle_stroke(center, 6.35, stroke);
    painter.add(egui::Shape::ellipse_stroke(center, vec2(2.8, 6.35), stroke));
    painter.line_segment([center - vec2(6.35, 0.0), center + vec2(6.35, 0.0)], stroke);
}

fn rounded_line(painter: &egui::Painter, origin: Pos2, points: [(f32, f32); 3], stroke: Stroke) {
    let points = points.map(|(x, y)| origin + vec2(x, y));
    painter.add(egui::Shape::line(points.to_vec(), stroke));
    for point in points {
        painter.circle_filled(point, stroke.width / 2.0, stroke.color);
    }
}

const HEIGHTS: [u32; 8] = [20, 25, 30, 35, 40, 50, 60, 80];

macro_rules! pngs {
    ($tag:literal; $($height:literal),+ $(,)?) => {
        [$(include_bytes!(concat!("../../../../../docs/design/ui/icons/lang-", $tag, "-", $height, ".png")).as_slice()),+]
    };
    ($tag:literal) => { pngs!($tag; 20, 25, 30, 35, 40, 50, 60, 80) };
}

fn name_asset(language: Language, scale: f32) -> (f32, u32, &'static [u8]) {
    let (width, pngs) = match language {
        Language::Ja => (44.0, pngs!("ja")),
        Language::En => (48.0, pngs!("en")),
        Language::ZhHans => (56.0, pngs!("zh-Hans")),
        Language::ZhHant => (56.0, pngs!("zh-Hant")),
        Language::Ko => (40.0, pngs!("ko")),
    };
    let index = HEIGHTS
        .iter()
        .position(|&height| height as f32 >= 20.0 * scale)
        .unwrap_or(HEIGHTS.len() - 1);
    (width, HEIGHTS[index], pngs[index])
}

fn name_texture(ctx: &egui::Context, language: Language) -> (f32, egui::TextureHandle) {
    let (width, height, bytes) = name_asset(language, ctx.pixels_per_point() / ctx.zoom_factor());
    let id = egui::Id::unique(("display-language-image", language.tag()));
    if let Some((_, texture)) = ctx
        .data(|data| data.get_temp::<(u32, egui::TextureHandle)>(id))
        .filter(|(size, _)| *size == height)
    {
        return (width, texture);
    }
    let png = eframe::icon_data::from_png_bytes(bytes).expect("bundled language name PNG");
    let image = egui::ColorImage::from_rgba_unmultiplied(
        [png.width as usize, png.height as usize],
        &png.rgba,
    );
    let texture = ctx.load_texture(
        format!("language-name-{}-{height}", language.tag()),
        image,
        egui::TextureOptions::LINEAR,
    );
    ctx.data_mut(|data| data.insert_temp(id, (height, texture.clone())));
    (width, texture)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_language_name_uses_a_native_size_and_the_next_size_when_between() {
        for language in Language::ALL {
            for (scale, expected_height) in [
                (1.0, 20),
                (1.2, 25),
                (1.25, 25),
                (1.5, 30),
                (1.75, 35),
                (1.8, 40),
                (2.5, 50),
                (3.0, 60),
                (3.1, 80),
                (4.5, 80),
            ] {
                let (width, height, bytes) = name_asset(language, scale);
                let image = eframe::icon_data::from_png_bytes(bytes).unwrap();
                assert_eq!(height, expected_height);
                assert_eq!(image.height, expected_height);
                assert_eq!(
                    image.width,
                    (width * expected_height as f32 / 20.0).ceil() as u32
                );
            }
        }
    }
}
