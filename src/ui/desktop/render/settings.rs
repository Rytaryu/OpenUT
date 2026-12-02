use eframe::egui::{self, Align2, Color32, Rect, Sense, Stroke, StrokeKind, pos2, vec2};
use openut::config::NotifyConfig;

use super::{BG, IDLE, INK, INK_2, LINE, PANEL, PANEL_2, focus_ring, font, label, pill};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::ui::desktop) enum SettingsPage {
    General,
    Version,
}

pub(in crate::ui::desktop) fn settings(
    ui: &mut egui::Ui,
    page: &mut SettingsPage,
    notify: &mut NotifyConfig,
    autostart: &mut bool,
    autostart_error: Option<&str>,
    error: Option<&str>,
) -> bool {
    let mut close =
        ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
    let frame = egui::Frame::NONE
        .fill(BG)
        .inner_margin(egui::Margin::symmetric(20, 16));
    egui::CentralPanel::default().frame(frame).show(ui, |ui| {
        let (header, _) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::hover());
        label(ui.painter(), header.left_center(), "設定", 22.0, true, INK);
        let close_rect =
            Rect::from_min_size(header.right_top() - vec2(32.0, -4.0), vec2(32.0, 32.0));
        let button = ui
            .interact(close_rect, ui.scope_id().with("close"), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text("閉じる");
        button.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "閉じる"));
        if button.hovered() {
            ui.painter().rect_filled(close_rect, 6, PANEL_2);
        }
        let center = close_rect.center();
        for delta in [vec2(6.0, 6.0), vec2(-6.0, 6.0)] {
            ui.painter()
                .line_segment([center - delta, center + delta], Stroke::new(1.6, INK_2));
        }
        focus_ring(ui.painter(), close_rect, button.has_focus());
        close |= button.clicked();

        ui.add_space(12.0);
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing = vec2(20.0, 2.0);
            ui.vertical(|ui| {
                for (label, option) in [
                    ("全般", SettingsPage::General),
                    ("バージョン情報", SettingsPage::Version),
                ] {
                    if tab(ui, label, *page == option) {
                        *page = option;
                    }
                }
            });
            egui::ScrollArea::vertical().show(ui, |ui| {
                ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                    match page {
                        SettingsPage::General => {
                            general_settings(ui, notify, autostart, autostart_error)
                        }
                        SettingsPage::Version => version_information(ui),
                    }
                    if let Some(error) = error {
                        ui.add_space(8.0);
                        ui.label(egui::RichText::new(error).size(14.0).color(super::FAULT));
                    }
                });
            });
        });
    });
    close
}

fn tab(ui: &mut egui::Ui, name: &str, selected: bool) -> bool {
    let (rect, response) = ui.allocate_exact_size(vec2(200.0, 40.0), Sense::click());
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Tab, true, selected, name));
    let p = ui.painter();
    if selected || response.hovered() {
        p.rect_filled(rect, 6, PANEL);
    }
    if selected {
        p.rect_filled(
            Rect::from_min_size(rect.left_center() - vec2(0.0, 9.0), vec2(3.0, 18.0)),
            2,
            INK,
        );
    }
    label(
        p,
        rect.left_center() + vec2(16.0, 0.0),
        name,
        14.0,
        selected,
        if selected { INK } else { INK_2 },
    );
    focus_ring(p, rect.shrink(2.0), response.has_focus());
    response.clicked()
}

fn general_settings(
    ui: &mut egui::Ui,
    notify: &mut NotifyConfig,
    autostart: &mut bool,
    autostart_error: Option<&str>,
) {
    switches(ui, [("Windowsの起動時にOpenUTを起動する", autostart)]);
    if let Some(error) = autostart_error {
        ui.add_space(8.0);
        ui.label(egui::RichText::new(error).size(14.0).color(super::FAULT));
    }
    ui.add_space(12.0);
    switches(
        ui,
        [
            ("VRの中に通知を表示する", &mut notify.steamvr),
            ("デスクトップに通知を表示する", &mut notify.desktop),
        ],
    );
}

fn switches<const N: usize>(ui: &mut egui::Ui, rows: [(&str, &mut bool); N]) {
    let width = ui.available_width();
    let (panel, _) = ui.allocate_exact_size(vec2(width, N as f32 * 52.0), Sense::hover());
    ui.painter().rect_filled(panel, 8, PANEL);
    for (index, (name, value)) in rows.into_iter().enumerate() {
        if index > 0 {
            ui.painter().hline(
                panel.x_range(),
                panel.top() + index as f32 * 52.0,
                Stroke::new(1.0, LINE),
            );
        }
        let row = Rect::from_min_size(
            panel.min + vec2(0.0, index as f32 * 52.0),
            vec2(width, 52.0),
        );
        let toggle = Rect::from_min_size(row.right_center() - vec2(56.0, 10.0), vec2(40.0, 20.0));
        let response = ui
            .interact(row.shrink(3.0), ui.scope_id().with(name), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        if response.clicked() {
            *value = !*value;
        }
        response
            .widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, true, *value, name));
        let p = ui.painter();
        label(
            p,
            row.left_center() + vec2(20.0, 0.0),
            name,
            14.0,
            false,
            INK,
        );
        let word = if *value { "オン" } else { "オフ" };
        p.text(
            pos2(toggle.left() - 12.0, toggle.center().y),
            Align2::RIGHT_CENTER,
            word,
            font(14.0, false),
            INK_2,
        );
        if *value {
            p.rect_filled(toggle, 10, INK);
            p.circle_filled(toggle.right_center() - vec2(10.0, 0.0), 7.0, PANEL);
        } else {
            let color = if response.hovered() { INK_2 } else { IDLE };
            p.rect(
                toggle,
                10,
                Color32::TRANSPARENT,
                Stroke::new(1.5, color),
                StrokeKind::Inside,
            );
            p.circle_filled(toggle.left_center() + vec2(10.0, 0.0), 6.0, color);
        }
        focus_ring(p, toggle, response.has_focus());
    }
}

fn version_information(ui: &mut egui::Ui) {
    let (panel, _) = ui.allocate_exact_size(vec2(ui.available_width(), 156.0), Sense::hover());
    let p = ui.painter();
    p.rect_filled(panel, 8, PANEL);
    let left = panel.left() + 20.0;
    let right = panel.right() - 16.0;
    let top = panel.top();
    label(p, pos2(left, top + 26.0), "OpenUT", 14.0, false, INK);
    p.text(
        pos2(right, top + 26.0),
        Align2::RIGHT_CENTER,
        openut::VERSION,
        font(14.0, false),
        INK_2,
    );
    p.hline(panel.x_range(), top + 52.0, Stroke::new(1.0, LINE));
    label(p, pos2(left, top + 78.0), "使い方", 14.0, false, INK);
    p.hline(panel.x_range(), top + 104.0, Stroke::new(1.0, LINE));
    label(p, pos2(left, top + 130.0), "ライセンス", 14.0, false, INK);
    let button = Rect::from_min_size(pos2(right - 132.0, top + 61.0), vec2(132.0, 34.0));
    if pill(ui, button, "GitHubで開く", true, false) {
        ui.ctx()
            .open_url(egui::OpenUrl::new_tab("https://github.com/Rytaryu/OpenUT"));
    }

    let error_id = ui.make_persistent_id("licenses-open-error");
    let button = Rect::from_min_size(pos2(right - 132.0, top + 113.0), vec2(132.0, 34.0));
    if pill(ui, button, "表示する", true, false) {
        let error = crate::ui::licenses::open().err();
        ui.ctx().data_mut(|data| data.insert_temp(error_id, error));
    }
    if let Some(error) = ui
        .ctx()
        .data(|data| data.get_temp::<Option<&'static str>>(error_id).flatten())
    {
        ui.add_space(8.0);
        ui.label(egui::RichText::new(error).size(14.0).color(super::FAULT));
    }
}

#[cfg(test)]
mod tests {
    use eframe::egui::{Pos2, Shape};

    use super::*;

    fn paint(width: f32, page: SettingsPage, errors: bool) -> Vec<egui::epaint::ClippedShape> {
        let ctx = egui::Context::default();
        let mut page = page;
        let mut notify = NotifyConfig::default();
        let mut autostart = true;
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 600.0))),
                ..Default::default()
            },
            |ui| {
                settings(
                    ui,
                    &mut page,
                    &mut notify,
                    &mut autostart,
                    errors.then_some("起動時の設定を保存できませんでした"),
                    errors.then_some("通知の設定を保存できませんでした"),
                );
            },
        );
        output.textures_delta.clear();
        output.shapes
    }

    fn text_rect(shapes: &[egui::epaint::ClippedShape], text: &str) -> Rect {
        shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                Shape::Text(shape) if shape.galley.text() == text => {
                    assert_eq!(shape.galley.rows.len(), 1, "{text}");
                    let rect = Rect::from_min_size(shape.pos, shape.galley.size());
                    assert!(clipped.clip_rect.contains_rect(rect), "{text}: {rect:?}");
                    Some(rect)
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing text: {text}"))
    }

    #[test]
    fn general_cards_contain_their_labels_and_switches_at_supported_widths() {
        for width in [1_109.0, 1_000.0] {
            for errors in [false, true] {
                let shapes = paint(width, SettingsPage::General, errors);
                let cards: Vec<_> = shapes
                    .iter()
                    .filter_map(|clipped| match &clipped.shape {
                        Shape::Rect(shape)
                            if shape.fill == PANEL
                                && [52.0, 104.0].contains(&shape.rect.height()) =>
                        {
                            assert!(clipped.clip_rect.contains_rect(shape.rect));
                            Some(shape.rect)
                        }
                        _ => None,
                    })
                    .collect();
                assert_eq!(cards.len(), 2, "width={width}, errors={errors}");
                assert!(cards[0].bottom() < cards[1].top());
                assert_eq!(cards[0].x_range(), cards[1].x_range());
                let names = [
                    "Windowsの起動時にOpenUTを起動する",
                    "VRの中に通知を表示する",
                    "デスクトップに通知を表示する",
                ];
                let switches: Vec<_> = shapes
                    .iter()
                    .filter_map(|clipped| match &clipped.shape {
                        Shape::Rect(shape)
                            if shape.fill == INK && shape.rect.size() == vec2(40.0, 20.0) =>
                        {
                            Some(shape.rect)
                        }
                        _ => None,
                    })
                    .collect();
                assert_eq!(switches.len(), 3);
                for (index, (name, switch)) in names.into_iter().zip(switches).enumerate() {
                    let card = cards[usize::from(index > 0)];
                    let label = text_rect(&shapes, name);
                    assert!(card.contains_rect(label), "{name}: {label:?} in {card:?}");
                    assert!(card.contains_rect(switch));
                    assert!(label.right() < switch.left());
                    assert!((label.center().y - switch.center().y).abs() < 1.0);
                }
                if errors {
                    let autostart = text_rect(&shapes, "起動時の設定を保存できませんでした");
                    let notification = text_rect(&shapes, "通知の設定を保存できませんでした");
                    assert!(cards[0].bottom() < autostart.top());
                    assert!(autostart.bottom() < cards[1].top());
                    assert!(cards[1].bottom() < notification.top());
                    assert_eq!(autostart.left(), cards[0].left());
                    assert_eq!(notification.left(), cards[0].left());
                }
            }
        }
    }

    #[test]
    fn version_error_appears_below_the_card_at_supported_widths() {
        for width in [1_109.0, 1_000.0] {
            let shapes = paint(width, SettingsPage::Version, true);
            let card = shapes
                .iter()
                .find_map(|clipped| match &clipped.shape {
                    Shape::Rect(shape) if shape.fill == PANEL && shape.rect.height() == 156.0 => {
                        Some(shape.rect)
                    }
                    _ => None,
                })
                .expect("version card");
            let error = text_rect(&shapes, "通知の設定を保存できませんでした");
            assert!(card.bottom() < error.top());
            assert_eq!(card.left(), error.left());
        }
    }
}
