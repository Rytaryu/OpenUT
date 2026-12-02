use eframe::egui::{self, Align2, Color32, Rect, Sense, Stroke, StrokeKind, pos2, vec2};
use openut::config::NotifyConfig;

use super::{BG, IDLE, INK, INK_2, LINE, PANEL, PANEL_2, focus_ring, font, label, pill};

use crate::ui::view::settings::{SAVE_ERROR_TEXT, SettingRow, SettingsPage, SettingsState, pages};

pub(in crate::ui::desktop) fn settings(
    ui: &mut egui::Ui,
    state: &mut SettingsState,
    notify: &mut NotifyConfig,
    autostart: &mut bool,
    version: &str,
    rows: &[SettingRow],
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
                for option in pages() {
                    let name = match option {
                        SettingsPage::General => "全般",
                        SettingsPage::Version => "バージョン情報",
                    };
                    if tab(ui, name, state.page == option) {
                        state.change_page(option);
                    }
                }
            });
            egui::ScrollArea::vertical().show(ui, |ui| {
                ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                    match state.page {
                        SettingsPage::General => {
                            general_settings(ui, notify, autostart, rows, state.save_error)
                        }
                        SettingsPage::Version => version_information(ui, version, state),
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
    rows: &[SettingRow],
    save_error: Option<SettingRow>,
) {
    if rows.contains(&SettingRow::Startup) {
        switches(
            ui,
            [(
                SettingRow::Startup,
                "Windowsの起動時にOpenUTを起動する",
                autostart,
            )],
            save_error,
        );
        ui.add_space(12.0);
    }
    let mut notifications = Vec::new();
    if rows.contains(&SettingRow::SteamVrNotification) {
        notifications.push((
            SettingRow::SteamVrNotification,
            "VRの中に通知を表示する",
            &mut notify.steamvr,
        ));
    }
    if rows.contains(&SettingRow::DesktopNotification) {
        notifications.push((
            SettingRow::DesktopNotification,
            "デスクトップに通知を表示する",
            &mut notify.desktop,
        ));
    }
    switches(ui, notifications, save_error);
}

fn switches<'a>(
    ui: &mut egui::Ui,
    rows: impl IntoIterator<Item = (SettingRow, &'static str, &'a mut bool)>,
    save_error: Option<SettingRow>,
) {
    let rows: Vec<_> = rows.into_iter().collect();
    if rows.is_empty() {
        return;
    }
    let extra = if rows.iter().any(|(row, _, _)| Some(*row) == save_error) {
        28.0
    } else {
        0.0
    };
    let width = ui.available_width();
    let (panel, _) = ui.allocate_exact_size(
        vec2(width, rows.len() as f32 * 52.0 + extra),
        Sense::hover(),
    );
    ui.painter().rect_filled(panel, 8, PANEL);
    let mut top = panel.top();
    for (index, (kind, name, value)) in rows.into_iter().enumerate() {
        if index > 0 {
            ui.painter()
                .hline(panel.x_range(), top, Stroke::new(1.0, LINE));
        }
        let row = Rect::from_min_size(pos2(panel.left(), top), vec2(width, 52.0));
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
        top += 52.0;
        if save_error == Some(kind) {
            inline_error(ui, row, SAVE_ERROR_TEXT);
            top += 28.0;
        }
    }
}

fn version_information(ui: &mut egui::Ui, version: &str, state: &mut SettingsState) {
    let license_error = state.license_error;
    let height = 156.0 + if license_error.is_some() { 28.0 } else { 0.0 };
    let (panel, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let p = ui.painter();
    p.rect_filled(panel, 8, PANEL);
    let left = panel.left() + 20.0;
    let right = panel.right() - 16.0;
    let top = panel.top();
    label(p, pos2(left, top + 26.0), "OpenUT", 14.0, false, INK);
    p.text(
        pos2(right, top + 26.0),
        Align2::RIGHT_CENTER,
        version,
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

    let button = Rect::from_min_size(pos2(right - 132.0, top + 113.0), vec2(132.0, 34.0));
    if pill(ui, button, "フォルダーを開く", true, false) {
        state.license_result(crate::ui::licenses::open());
        ui.ctx().request_repaint();
    }
    if let Some(error) = license_error {
        let row = Rect::from_min_size(pos2(panel.left(), top + 104.0), vec2(panel.width(), 52.0));
        inline_error(ui, row, error);
    }
}

fn inline_error(ui: &egui::Ui, row: Rect, text: &str) {
    let top = row.bottom() - 6.0;
    super::mark(
        ui.painter(),
        pos2(row.left() + 28.0, top + 10.0),
        16.0,
        &crate::ui::view::DeviceTone::Fault,
        INK_2,
    );
    ui.painter().text(
        pos2(row.left() + 44.0, top),
        Align2::LEFT_TOP,
        text,
        font(14.0, false),
        INK_2,
    );
}

#[cfg(test)]
mod tests {
    use eframe::egui::{Pos2, Shape};

    use super::*;
    use crate::ui::view::settings::{general_rows, version_text};

    fn paint(width: f32, mut state: SettingsState, trial: bool) -> Vec<egui::epaint::ClippedShape> {
        let ctx = egui::Context::default();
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
                    &mut state,
                    &mut notify,
                    &mut autostart,
                    &version_text("0.1.0", trial),
                    general_rows(trial, false, false),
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

    fn cards(shapes: &[egui::epaint::ClippedShape]) -> Vec<Rect> {
        shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                Shape::Rect(shape) if shape.fill == PANEL && shape.rect.height() > 40.0 => {
                    assert!(clipped.clip_rect.contains_rect(shape.rect));
                    Some(shape.rect)
                }
                _ => None,
            })
            .collect()
    }

    fn text_count(shapes: &[egui::epaint::ClippedShape], text: &str) -> usize {
        shapes
            .iter()
            .filter(|clipped| {
                matches!(&clipped.shape,
            Shape::Text(shape) if shape.galley.text() == text)
            })
            .count()
    }

    #[test]
    fn general_cards_keep_rows_and_one_inline_error_inside_at_supported_widths() {
        for width in [1_109.0, 1_000.0] {
            for error_row in [
                None,
                Some(SettingRow::Startup),
                Some(SettingRow::SteamVrNotification),
                Some(SettingRow::DesktopNotification),
            ] {
                let state = SettingsState {
                    save_error: error_row,
                    ..Default::default()
                };
                let shapes = paint(width, state, false);
                let panels = cards(&shapes);
                assert_eq!(panels.len(), 2);
                assert_eq!(
                    panels[0].height(),
                    52.0 + if error_row == Some(SettingRow::Startup) {
                        28.0
                    } else {
                        0.0
                    }
                );
                assert_eq!(
                    panels[1].height(),
                    104.0
                        + if matches!(
                            error_row,
                            Some(SettingRow::SteamVrNotification | SettingRow::DesktopNotification)
                        ) {
                            28.0
                        } else {
                            0.0
                        }
                );
                assert!(panels[0].bottom() < panels[1].top());
                assert_eq!(panels[0].x_range(), panels[1].x_range());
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
                    let panel = panels[usize::from(index > 0)];
                    let label = text_rect(&shapes, name);
                    assert!(panel.contains_rect(label));
                    assert!(panel.contains_rect(switch));
                    assert!(label.right() + 24.0 < switch.left());
                    assert!((label.center().y - switch.center().y).abs() < 1.0);
                }
                assert_eq!(
                    text_count(&shapes, SAVE_ERROR_TEXT),
                    usize::from(error_row.is_some())
                );
                assert_eq!(text_count(&shapes, "問題の報告"), 0);
                assert_eq!(text_count(&shapes, "電源周波数"), 0);
                if let Some(row) = error_row {
                    let error = text_rect(&shapes, SAVE_ERROR_TEXT);
                    let index = general_rows(false, false, false)
                        .iter()
                        .position(|candidate| *candidate == row)
                        .unwrap();
                    let panel = panels[usize::from(index > 0)];
                    assert!(panel.contains_rect(error));
                    assert_eq!(error.left(), panel.left() + 44.0);
                    let row_label = text_rect(&shapes, names[index]);
                    assert!(row_label.bottom() < error.top());
                    if row == SettingRow::SteamVrNotification {
                        assert!(error.bottom() < text_rect(&shapes, names[2]).top());
                    }
                    assert!(shapes.iter().any(|clipped| matches!(&clipped.shape,
                        Shape::Path(shape) if shape.fill == INK_2 && shape.points.len() == 3)));
                }
            }
        }
    }

    #[test]
    fn version_value_and_license_results_stay_inside_their_card() {
        for width in [1_109.0, 1_000.0] {
            for trial in [false, true] {
                for error in [
                    None,
                    Some("ライセンスのファイルが見つかりません"),
                    Some("ライセンスのフォルダーを開けませんでした"),
                ] {
                    let shapes = paint(
                        width,
                        SettingsState {
                            page: SettingsPage::Version,
                            save_error: Some(SettingRow::Startup),
                            license_error: error,
                        },
                        trial,
                    );
                    let panels = cards(&shapes);
                    assert_eq!(panels.len(), 1);
                    let panel = panels[0];
                    assert_eq!(
                        panel.height(),
                        156.0 + if error.is_some() { 28.0 } else { 0.0 }
                    );
                    for text in [
                        "OpenUT",
                        "使い方",
                        "ライセンス",
                        "GitHubで開く",
                        "フォルダーを開く",
                        &version_text("0.1.0", trial),
                    ] {
                        assert!(panel.contains_rect(text_rect(&shapes, text)), "{text}");
                    }
                    assert_eq!(text_count(&shapes, SAVE_ERROR_TEXT), 0);
                    if let Some(error) = error {
                        let rect = text_rect(&shapes, error);
                        assert!(panel.contains_rect(rect));
                        assert_eq!(rect.left(), panel.left() + 44.0);
                        assert!(rect.top() > text_rect(&shapes, "ライセンス").bottom());
                    }
                }
            }
        }
    }
}
