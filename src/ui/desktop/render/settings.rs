mod language;
pub(in crate::ui::desktop) mod release;

use eframe::egui::{self, Align2, Color32, Rect, Sense, Stroke, StrokeKind, pos2, vec2};
use openut::config::{EstimateMode, NotifyConfig, UiLanguage};
use openut::language::Language;
use openut::text::{common, settings};

use super::{BG, IDLE, INK, INK_2, LINE, PANEL, PANEL_2, focus_ring, font, label};

use crate::ui::view::settings::{
    FrequencyView, SettingRow, SettingsPage, SettingsState, pages_for,
};

/// What the settings screen shows besides the values that people change.
#[derive(Clone, Copy)]
pub(in crate::ui::desktop) struct SettingsView<'a> {
    pub(in crate::ui::desktop) language: Language,
    pub(in crate::ui::desktop) selected_language: UiLanguage,
    pub(in crate::ui::desktop) released_languages: &'a [Language],
    pub(in crate::ui::desktop) version: &'a str,
    pub(in crate::ui::desktop) rows: &'a [SettingRow],
    pub(in crate::ui::desktop) frequency: Option<FrequencyView>,
    pub(in crate::ui::desktop) voice_guide: Option<bool>,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(in crate::ui::desktop) struct SettingsResponse {
    pub(in crate::ui::desktop) closed: bool,
    pub(in crate::ui::desktop) display_language: Option<UiLanguage>,
    pub(in crate::ui::desktop) frequency: Option<u8>,
    pub(in crate::ui::desktop) estimate_mode: Option<EstimateMode>,
    pub(in crate::ui::desktop) voice_guide: Option<bool>,
    pub(in crate::ui::desktop) action: Option<crate::ui::release::Action>,
}

pub(in crate::ui::desktop) fn settings(
    ui: &mut egui::Ui,
    view: SettingsView<'_>,
    state: &mut SettingsState,
    notify: &mut NotifyConfig,
    autostart: &mut bool,
) -> SettingsResponse {
    let language = view.language;
    let has_language_row = view.released_languages.len() > 1;
    let menu_active = ui.is_enabled()
        && has_language_row
        && state.page == SettingsPage::General
        && state.language_menu.is_some();
    let menu_input = language::MenuInput::read(ui, menu_active);
    let mut result = SettingsResponse {
        closed: !menu_active
            && ui.is_enabled()
            && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape)),
        ..Default::default()
    };
    let frame = egui::Frame::NONE
        .fill(BG)
        .inner_margin(egui::Margin::symmetric(20, 16));
    egui::CentralPanel::default().frame(frame).show(ui, |ui| {
        let (header, _) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::hover());
        let back_rect =
            Rect::from_center_size(header.left_center() + vec2(16.0, 0.0), vec2(32.0, 32.0));
        label(
            ui.painter(),
            back_rect.right_center() + vec2(8.0, 0.0),
            common::settings(language),
            22.0,
            true,
            INK,
        );
        let button = super::hover_text(
            ui.interact(back_rect, ui.scope_id().with("back"), Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand),
            common::back(language),
        );
        button.widget_info(|| {
            egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), common::back(language))
        });
        if button.hovered() {
            ui.painter().rect_filled(back_rect, 6, PANEL_2);
        }
        let ink = if button.hovered() { INK } else { INK_2 };
        let icon = back_rect.center() - vec2(10.0, 10.0);
        let tip = icon + vec2(4.5, 10.0);
        let end = icon + vec2(15.5, 10.0);
        let upper = icon + vec2(9.5, 5.0);
        let lower = icon + vec2(9.5, 15.0);
        ui.painter().line_segment([tip, end], Stroke::new(1.7, ink));
        ui.painter().add(egui::Shape::line(
            vec![upper, tip, lower],
            Stroke::new(1.7, ink),
        ));
        for point in [tip, end, upper, lower] {
            ui.painter().circle_filled(point, 0.85, ink);
        }
        focus_ring(ui.painter(), back_rect, button.has_focus());
        result.closed |= !menu_active && button.clicked();

        ui.add_space(12.0);
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing = vec2(20.0, 2.0);
            ui.vertical(|ui| {
                for &option in pages_for(state.release.integrated) {
                    let name = match option {
                        SettingsPage::General => settings::general(language),
                        SettingsPage::SteamVr => "SteamVR",
                        SettingsPage::Report => settings::report(language),
                        SettingsPage::Version => settings::version(language),
                    };
                    if tab(ui, name, state.page == option) && !menu_active {
                        state.change_page(option);
                    }
                }
            });
            egui::ScrollArea::vertical().show(ui, |ui| {
                ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                    match state.page {
                        SettingsPage::General => {
                            if has_language_row {
                                result.display_language =
                                    language::row(ui, view, state, menu_input);
                                ui.add_space(12.0);
                            }
                            let mut voice = view.voice_guide;
                            (result.frequency, result.estimate_mode) = if menu_active {
                                ui.scope(|ui| {
                                    let opacity = ui.opacity();
                                    ui.disable();
                                    ui.set_opacity(opacity);
                                    general_settings(ui, view, notify, autostart, &mut voice, state)
                                })
                                .inner
                            } else {
                                general_settings(ui, view, notify, autostart, &mut voice, state)
                            };
                            result.voice_guide =
                                voice.filter(|&enabled| Some(enabled) != view.voice_guide);
                        }
                        SettingsPage::Version => {
                            result.action = release::version(ui, language, view.version, state);
                        }
                        SettingsPage::SteamVr => {
                            result.action = release::steamvr(ui, language, &state.release);
                        }
                        SettingsPage::Report => {
                            result.action = release::report(ui, language, state);
                        }
                    }
                });
            });
        });
    });
    result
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
    view: SettingsView<'_>,
    notify: &mut NotifyConfig,
    autostart: &mut bool,
    voice: &mut Option<bool>,
    state: &SettingsState,
) -> (Option<u8>, Option<EstimateMode>) {
    let SettingsView {
        language,
        rows,
        frequency,
        ..
    } = view;
    let save_error = state.save_error;
    if rows.contains(&SettingRow::Startup) {
        switches(
            ui,
            language,
            [(
                SettingRow::Startup,
                settings::start_with_windows(language),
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
            settings::notify_in_vr(language),
            &mut notify.steamvr,
        ));
    }
    if rows.contains(&SettingRow::DesktopNotification) {
        notifications.push((
            SettingRow::DesktopNotification,
            settings::notify_on_desktop(language),
            &mut notify.desktop,
        ));
    }
    if let Some(enabled) = voice {
        notifications.push((
            SettingRow::SetupVoiceGuide,
            settings::setup_voice_guide(language),
            enabled,
        ));
    }
    switches(ui, language, notifications, save_error);
    let estimate = rows.contains(&SettingRow::EstimateMode);
    let power = rows.contains(&SettingRow::PowerFrequency);
    if !estimate && !power {
        return (None, None);
    }
    let frequency = frequency.unwrap_or(FrequencyView {
        hz: 60,
        pending: false,
    });
    ui.add_space(12.0);
    let lines = usize::from(estimate && save_error == Some(SettingRow::EstimateMode))
        + usize::from(power && save_error == Some(SettingRow::PowerFrequency))
        + usize::from(power && frequency.pending);
    let height = 52.0 * (usize::from(estimate) + usize::from(power)) as f32 + 28.0 * lines as f32;
    let (panel, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    ui.painter().rect_filled(panel, 8, PANEL);
    let mut top = panel.top();
    let selected = if estimate {
        let row = Rect::from_min_size(panel.min, vec2(panel.width(), 52.0));
        let mut enabled = state.estimate_mode == EstimateMode::Estimate;
        switch_row(
            ui,
            language,
            row,
            settings::estimate_position(language),
            &mut enabled,
        );
        top += 52.0;
        if save_error == Some(SettingRow::EstimateMode) {
            inline_error(ui, row, common::save_failed(language));
            top += 28.0;
        }
        let next = if enabled {
            EstimateMode::Estimate
        } else {
            EstimateMode::Hold
        };
        (next != state.estimate_mode).then_some(next)
    } else {
        None
    };
    let frequency = if power {
        if estimate {
            ui.painter()
                .hline(panel.x_range(), top, Stroke::new(1.0, LINE));
        }
        let row = Rect::from_min_size(pos2(panel.left(), top), vec2(panel.width(), 52.0));
        frequency_controls(
            ui,
            language,
            row,
            frequency,
            save_error == Some(SettingRow::PowerFrequency),
        )
    } else {
        None
    };
    (frequency, selected)
}

fn frequency_controls(
    ui: &mut egui::Ui,
    language: Language,
    row: Rect,
    frequency: FrequencyView,
    save_error: bool,
) -> Option<u8> {
    let name = settings::power_frequency(language);
    label(
        ui.painter(),
        row.left_center() + vec2(20.0, 0.0),
        name,
        14.0,
        false,
        INK,
    );
    let choices = Rect::from_min_size(row.right_center() - vec2(144.0, 17.0), vec2(128.0, 34.0));
    let selected_hz = if frequency.hz == 50 { 50 } else { 60 };
    let group = ui.interact(
        choices,
        ui.scope_id().with("frequency_group"),
        Sense::focusable_noninteractive(),
    );
    group.widget_info(|| egui::WidgetInfo::labeled(egui::Role::RadioGroup, true, name));
    let ids = [
        ui.scope_id().with(("frequency", 50_u8)),
        ui.scope_id().with(("frequency", 60_u8)),
    ];
    let mut selected = None;
    for (index, hz) in [50_u8, 60_u8].into_iter().enumerate() {
        let rect = Rect::from_min_size(
            choices.min + vec2(index as f32 * 64.0, 0.0),
            vec2(64.0, 34.0),
        );
        let response = ui
            .interact(rect, ids[index], Sense::CLICK)
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        let text = if hz == 50 {
            settings::power_frequency_50(language)
        } else {
            settings::power_frequency_60(language)
        };
        let active = hz == selected_hz;
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::Role::RadioButton, true, active, text)
        });
        let corners = if index == 0 {
            egui::CornerRadius {
                nw: 6,
                ne: 0,
                sw: 6,
                se: 0,
            }
        } else {
            egui::CornerRadius {
                nw: 0,
                ne: 6,
                sw: 0,
                se: 6,
            }
        };
        if active || response.hovered() {
            ui.painter()
                .rect_filled(rect, corners, if active { INK } else { PANEL_2 });
        }
        ui.painter().text(
            rect.center(),
            Align2::CENTER_CENTER,
            text,
            font(14.0, true),
            if active {
                Color32::from_rgb(0x10, 0x13, 0x1a)
            } else {
                INK
            },
        );
        if response.clicked()
            && (!response.clicked_by(egui::PointerButton::Primary)
                || response
                    .interact_pointer_pos()
                    .is_some_and(|point| rect.contains(point)))
        {
            selected = Some(hz);
        }
        if response.clicked() || response.is_pointer_button_down_on() {
            group.request_focus();
        }
    }
    ui.painter()
        .rect_stroke(choices, 6, Stroke::new(1.0, IDLE), StrokeKind::Inside);
    ui.painter().vline(
        choices.center().x,
        choices.y_range(),
        Stroke::new(1.0, IDLE),
    );
    focus_ring(ui.painter(), choices, group.has_focus());
    if group.has_focus() {
        ui.memory_mut(|memory| {
            memory.set_focus_lock_filter(
                group.id,
                egui::EventFilter {
                    horizontal_arrows: true,
                    ..Default::default()
                },
            );
        });
        if ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowLeft)) {
            selected = Some(50);
        }
        if ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowRight)) {
            selected = Some(60);
        }
    }
    let mut note_row = row;
    if save_error {
        inline_error(ui, note_row, common::save_failed(language));
        note_row = note_row.translate(vec2(0.0, 28.0));
    }
    if let Some(text) = frequency.pending_notice(language) {
        inline_notice(ui, note_row, text, crate::ui::view::DeviceTone::Waiting);
    }
    selected
}

fn switches<'a>(
    ui: &mut egui::Ui,
    language: Language,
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
        switch_row(ui, language, row, name, value);
        top += 52.0;
        if save_error == Some(kind) {
            inline_error(ui, row, common::save_failed(language));
            top += 28.0;
        }
    }
}

fn switch_row(
    ui: &mut egui::Ui,
    language: Language,
    row: Rect,
    name: &'static str,
    value: &mut bool,
) {
    let toggle = Rect::from_min_size(row.right_center() - vec2(56.0, 10.0), vec2(40.0, 20.0));
    let response = ui
        .interact(row.shrink(3.0), ui.scope_id().with(name), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    if response.clicked() {
        *value = !*value;
    }
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, true, *value, name));
    let p = ui.painter();
    label(
        p,
        row.left_center() + vec2(20.0, 0.0),
        name,
        14.0,
        false,
        INK,
    );
    let word = if *value {
        settings::on(language)
    } else {
        settings::off(language)
    };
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

fn inline_error(ui: &egui::Ui, row: Rect, text: &str) {
    inline_notice(ui, row, text, crate::ui::view::DeviceTone::Fault);
}

fn inline_notice(ui: &egui::Ui, row: Rect, text: &str, tone: crate::ui::view::DeviceTone) {
    let top = row.bottom() - 6.0;
    super::mark(
        ui.painter(),
        pos2(row.left() + 28.0, top + 10.0),
        16.0,
        &tone,
        super::tone_color(&tone),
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
    use crate::ui::licenses::OpenError;
    use crate::ui::view::settings::{general_rows, version_text};

    const JA: Language = Language::Ja;
    const SAVE_ERROR_TEXT: &str = "設定を保存できませんでした";
    const FREQUENCY_PENDING_TEXT: &str = "トラッカーの電源を入れ直すと切り替わります";
    const ESTIMATE_LABEL: &str = "トラッキング喪失時にトラッカー位置を推定する";

    fn view<'a>(
        version: &'a str,
        rows: &'a [SettingRow],
        frequency: Option<FrequencyView>,
    ) -> SettingsView<'a> {
        SettingsView {
            language: JA,
            selected_language: UiLanguage::Auto,
            released_languages: &[JA],
            version,
            rows,
            frequency,
            voice_guide: None,
        }
    }

    fn version_info(development: bool) -> openut::build_info::BuildInfo<'static> {
        use openut::build_info::{BuildInfo, BuildKind};
        BuildInfo {
            version: "0.1.0",
            commit: "1234567",
            kind: if development {
                BuildKind::Development
            } else {
                BuildKind::Release
            },
        }
    }

    #[test]
    fn settings_behind_exit_preserves_errors_and_leaves_escape_for_the_exit_dialog() {
        let ctx = egui::Context::default();
        let mut state = SettingsState {
            save_error: Some(SettingRow::Startup),
            ..Default::default()
        };
        let before = state.clone();
        let mut notify = NotifyConfig::default();
        let mut autostart = false;
        let mut output = ctx.run_ui(
            egui::RawInput {
                events: vec![egui::Event::Key {
                    key: egui::Key::Escape,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }],
                ..Default::default()
            },
            |ui| {
                let response = ui
                    .add_enabled_ui(false, |ui| {
                        settings(
                            ui,
                            view("0.1.0", general_rows(false, false, false), None),
                            &mut state,
                            &mut notify,
                            &mut autostart,
                        )
                    })
                    .inner;
                assert!(!response.closed);
                assert!(ui.input_mut(|input| {
                    input.consume_key(egui::Modifiers::NONE, egui::Key::Escape)
                }));
            },
        );
        output.textures_delta.clear();
        assert_eq!(state, before);
    }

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
                let rows = general_rows(state.release.integrated, false, false);
                settings(
                    ui,
                    view(&version_text(version_info(trial)), rows, None),
                    &mut state,
                    &mut notify,
                    &mut autostart,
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

    fn language_frame(
        ctx: &egui::Context,
        state: &mut SettingsState,
        view: SettingsView<'_>,
        events: Vec<egui::Event>,
    ) -> (SettingsResponse, egui::FullOutput) {
        let mut result = SettingsResponse::default();
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1_000.0, 600.0))),
                events,
                ..Default::default()
            },
            |ui| {
                result = settings(ui, view, state, &mut NotifyConfig::default(), &mut false);
            },
        );
        output.textures_delta.clear();
        (result, output)
    }

    #[test]
    fn voice_guidance_is_the_third_notification_switch_and_accepts_keyboard_input() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut state = SettingsState::default();
        state.release.integrated = true;
        let view = SettingsView {
            voice_guide: Some(true),
            ..view("0.1.0", general_rows(true, true, true), None)
        };
        let name = settings::setup_voice_guide(JA);
        let (_, output) = language_frame(&ctx, &mut state, view, Vec::new());
        let label = text_rect(&output.shapes, name);
        let vr = text_rect(&output.shapes, settings::notify_in_vr(JA));
        let desktop = text_rect(&output.shapes, settings::notify_on_desktop(JA));
        assert_eq!(desktop.center().y - vr.center().y, 52.0);
        assert_eq!(label.center().y - desktop.center().y, 52.0);
        let notifications = cards(&output.shapes)
            .into_iter()
            .find(|panel| panel.contains_rect(label))
            .expect("notification switch group");
        assert!(notifications.contains_rect(vr) && notifications.contains_rect(desktop));
        assert_eq!(notifications.height(), 3.0 * 52.0);
        let tree = output.platform_output.accesskit_update.unwrap();
        let voice = tree
            .nodes
            .iter()
            .find(|(_, node)| node.label() == Some(name))
            .expect("voice guidance has a named accessibility node");
        assert_eq!(voice.1.role(), egui::Role::CheckBox);
        assert_eq!(voice.1.toggled(), Some(egui::accesskit::Toggled::True));

        let toggle = Rect::from_center_size(
            pos2(notifications.right() - 36.0, notifications.top() + 130.0),
            vec2(40.0, 20.0),
        );
        let focused = (0..12).any(|_| {
            let mut tab = key(egui::Key::Tab);
            tab.push(egui::Event::Key {
                key: egui::Key::Tab,
                physical_key: None,
                pressed: false,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            });
            let (_, output) = language_frame(&ctx, &mut state, view, tab);
            output.shapes.iter().any(|clipped| {
                matches!(&clipped.shape,
                    Shape::Rect(shape) if shape.rect == toggle.expand(2.0)
                        && shape.stroke == Stroke::new(2.0, INK))
            })
        });
        assert!(focused, "voice guidance is reachable by Tab");
        assert_eq!(
            language_frame(&ctx, &mut state, view, key(egui::Key::Space))
                .0
                .voice_guide,
            Some(false)
        );

        state.save_result(SettingRow::SetupVoiceGuide, false);
        let (_, output) = language_frame(&ctx, &mut state, view, Vec::new());
        let error = text_rect(&output.shapes, SAVE_ERROR_TEXT);
        assert!(error.top() > label.bottom());
        assert!(cards(&output.shapes).iter().any(|panel| {
            panel.contains_rect(label)
                && panel.contains_rect(error)
                && panel.height() == 3.0 * 52.0 + 28.0
        }));

        let hidden = SettingsView {
            voice_guide: None,
            ..view
        };
        let (response, output) = language_frame(&ctx, &mut state, hidden, Vec::new());
        assert_eq!(response.voice_guide, None);
        assert_eq!(text_count(&output.shapes, name), 0);
        assert_eq!(text_count(&output.shapes, SAVE_ERROR_TEXT), 0);
    }

    fn combo_bounds(output: &egui::FullOutput) -> Rect {
        output
            .shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                Shape::Rect(shape)
                    if shape.rect.height() == 34.0 && shape.stroke == Stroke::new(1.0, IDLE) =>
                {
                    Some(shape.rect)
                }
                _ => None,
            })
            .expect("language control")
    }

    fn assert_combo_focus(output: &egui::FullOutput, bounds: Rect) {
        assert!(output.shapes.iter().any(|clipped| matches!(&clipped.shape,
            Shape::Rect(shape) if shape.rect == bounds.expand(2.0) && shape.stroke == Stroke::new(2.0, INK))));
    }

    #[test]
    fn language_row_requires_two_released_languages_and_keeps_failures_under_the_row() {
        for integrated in [false, true] {
            let ctx = egui::Context::default();
            let mut state = SettingsState {
                language_font_failed: true,
                save_error: Some(SettingRow::Language),
                ..Default::default()
            };
            state.release.integrated = integrated;
            let closed = view("0.1.0", general_rows(integrated, false, false), None);
            let (_, hidden) = language_frame(&ctx, &mut state, closed, Vec::new());
            assert_eq!(text_count(&hidden.shapes, settings::language(JA)), 0);
            assert_eq!(
                text_count(&hidden.shapes, settings::language_font_failed(JA)),
                0
            );
            let (_, visible) = language_frame(
                &ctx,
                &mut state,
                SettingsView {
                    released_languages: &[JA, Language::En],
                    ..closed
                },
                Vec::new(),
            );
            let shapes = &visible.shapes;
            let first = cards(shapes)[0];
            let label = text_rect(shapes, settings::language(JA));
            let font_error = text_rect(shapes, settings::language_font_failed(JA));
            let save_error = text_rect(shapes, common::save_failed(JA));
            assert!(first.contains_rect(label));
            assert!(first.contains_rect(font_error));
            assert!(first.contains_rect(save_error));
            assert!(label.bottom() < font_error.top() && font_error.bottom() < save_error.top());
            assert!(first.bottom() < cards(shapes)[1].top());
        }
    }

    #[test]
    fn language_menu_handles_focus_keys_outside_click_and_selection() {
        use egui::Key;

        let ctx = egui::Context::default();
        let mut state = SettingsState::default();
        let choices = SettingsView {
            released_languages: &Language::ALL,
            ..view("0.1.0", general_rows(false, false, false), None)
        };
        let mut frame = |events| language_frame(&ctx, &mut state, choices, events);
        let (_, output) = frame(Vec::new());
        let bounds = combo_bounds(&output);
        frame(pointer(bounds.center(), true));
        frame(pointer(bounds.center(), false));
        let (response, escaped) = frame(key(Key::Escape));
        assert_eq!(response, SettingsResponse::default());
        assert_combo_focus(&escaped, bounds);

        frame(key(Key::ArrowDown));
        let (response, tabbed) = frame(key(Key::Tab));
        assert_eq!(response, SettingsResponse::default());
        assert_combo_focus(&tabbed, bounds);

        frame(key(Key::Enter));
        frame(Vec::new());
        // A click on another settings control only dismisses the menu.
        let back = pos2(36.0, 36.0);
        frame(pointer(back, true));
        let (response, outside) = frame(pointer(back, false));
        assert_eq!(response, SettingsResponse::default());
        assert_combo_focus(&outside, bounds);

        frame(key(Key::Space));
        frame(key(Key::ArrowDown));
        frame(key(Key::ArrowDown));
        frame(key(Key::ArrowUp));
        let (selected, output) = frame(key(Key::Enter));
        assert_eq!(selected.display_language, Some(UiLanguage::Manual(JA)));
        assert_combo_focus(&output, bounds);

        frame(key(Key::ArrowDown));
        frame(Vec::new());
        let auto = pos2(bounds.center().x, bounds.bottom() + 4.0 + 4.0 + 16.0);
        frame(pointer(auto, true));
        let (same, output) = frame(pointer(auto, false));
        assert_eq!(same, SettingsResponse::default());
        assert_combo_focus(&output, bounds);

        frame(key(Key::ArrowDown));
        frame(Vec::new());
        let english = auto + vec2(0.0, 64.0);
        frame(pointer(english, true));
        let (selected, output) = frame(pointer(english, false));
        assert_eq!(
            selected.display_language,
            Some(UiLanguage::Manual(Language::En))
        );
        assert_combo_focus(&output, bounds);
        assert!(frame(key(Key::Escape)).0.closed);
    }

    #[test]
    fn language_image_choices_expose_native_names_and_manual_value_to_screen_readers() {
        use egui::Role;

        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut state = SettingsState {
            language_menu: Some(4),
            ..Default::default()
        };
        let choices = SettingsView {
            language: Language::En,
            selected_language: UiLanguage::Manual(Language::ZhHant),
            released_languages: &Language::ALL,
            ..view("0.1.0", general_rows(false, false, false), None)
        };
        language_frame(&ctx, &mut state, choices, Vec::new());
        let (_, output) = language_frame(&ctx, &mut state, choices, Vec::new());
        let tree = output
            .platform_output
            .accesskit_update
            .expect("accessibility tree");
        let combo = tree
            .nodes
            .iter()
            .find_map(|(_, node)| (node.role() == Role::ComboBox).then_some(node))
            .expect("combo box");
        assert_eq!(combo.label(), Some(settings::language(Language::En)));
        assert_eq!(combo.value(), Some("繁體中文"));
        let mut options: Vec<_> = tree
            .nodes
            .iter()
            .filter(|(_, node)| node.role() == Role::ListBoxOption)
            .collect();
        options.sort_by_key(|(_, node)| node.bounds().map(|bounds| bounds.y0 as i32));
        let expected = [
            settings::language_auto(Language::En),
            "日本語",
            "English",
            "简体中文",
            "繁體中文",
            "한국어",
        ];
        assert_eq!(options.len(), expected.len());
        for ((id, node), name) in options.into_iter().zip(expected) {
            assert_eq!(node.label(), Some(name));
            assert_eq!(node.is_selected(), Some(name == "繁體中文"));
            assert_eq!(combo.active_descendant() == Some(*id), name == "繁體中文");
        }
        assert_eq!(text_count(&output.shapes, "繁體中文"), 0);
    }

    #[test]
    fn language_menu_references_resolve_in_the_consumer_on_every_frame() {
        use accesskit_consumer::{NodeRef, Tree, TreeChangeHandler};
        use egui::{Key, Role};

        struct IgnoreChanges;
        impl TreeChangeHandler for IgnoreChanges {
            fn node_added(&mut self, _: &NodeRef<'_>) {}
            fn node_updated(&mut self, _: &NodeRef<'_>, _: &NodeRef<'_>) {}
            fn focus_moved(&mut self, _: Option<&NodeRef<'_>>, _: Option<&NodeRef<'_>>) {}
            fn node_removed(&mut self, _: &NodeRef<'_>) {}
        }

        fn check(node: NodeRef<'_>) -> Option<NodeRef<'_>> {
            let local_id =
                |target: NodeRef<'_>| node.tree_state.locate_node(target.id()).unwrap().0;
            assert_eq!(
                node.controls().map(local_id).collect::<Vec<_>>(),
                node.data().controls()
            );
            assert_eq!(
                node.active_descendant().map(local_id),
                node.data().active_descendant()
            );
            let mut combo = (node.role() == Role::ComboBox).then_some(node);
            for child in node.children() {
                let child_combo = check(child);
                combo = combo.or(child_combo);
            }
            combo
        }

        for (index, selected) in std::iter::once(UiLanguage::Auto)
            .chain(Language::ALL.into_iter().map(UiLanguage::Manual))
            .enumerate()
        {
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            let mut state = SettingsState::default();
            let initial = if index == 0 {
                UiLanguage::Manual(Language::Ja)
            } else {
                UiLanguage::Auto
            };
            let choices = SettingsView {
                selected_language: initial,
                released_languages: &Language::ALL,
                ..view("0.1.0", general_rows(false, false, false), None)
            };
            let mut tree: Option<Tree> = None;
            let mut frame = |events| {
                let (result, mut output) = language_frame(&ctx, &mut state, choices, events);
                let update = output.platform_output.accesskit_update.take().unwrap();
                let tree = match &mut tree {
                    Some(tree) => {
                        tree.update_and_process_changes(update, &mut IgnoreChanges);
                        tree
                    }
                    slot => slot.insert(Tree::new(update, true)),
                };
                let combo = check(tree.state().root()).expect("language combo box");
                let controls: Vec<_> = combo.controls().map(|node| node.role()).collect();
                let active = combo.active_descendant().map(|node| node.role());
                (result, output, combo.data().is_expanded(), controls, active)
            };

            let (_, closed, expanded, controls, active) = frame(Vec::new());
            assert_eq!(expanded, Some(false));
            assert!(controls.is_empty() && active.is_none());
            let position = combo_bounds(&closed).center();
            frame(pointer(position, true));
            assert_eq!(frame(pointer(position, false)).2, Some(true));
            let (_, _, expanded, controls, active) = frame(Vec::new());
            assert_eq!(expanded, Some(true));
            assert_eq!(controls, [Role::ListBox]);
            assert_eq!(active, Some(Role::ListBoxOption));
            let (_, _, expanded, controls, active) = frame(key(Key::Escape));
            assert_eq!(expanded, Some(false));
            assert!(controls.is_empty() && active.is_none());

            assert_eq!(frame(key(Key::ArrowDown)).2, Some(true));
            frame(Vec::new());
            if selected == UiLanguage::Auto {
                frame(key(Key::ArrowUp));
            } else {
                for _ in 0..index {
                    frame(key(Key::ArrowDown));
                }
            }
            let (response, _, expanded, _, _) = frame(key(Key::Enter));
            assert_eq!(response.display_language, Some(selected));
            assert_eq!(expanded, Some(false));
            let (_, _, expanded, controls, active) = frame(Vec::new());
            assert_eq!(expanded, Some(false));
            assert!(controls.is_empty() && active.is_none());
        }
    }

    fn frequency_frame(
        ctx: &egui::Context,
        width: f32,
        state: &mut SettingsState,
        frequency: FrequencyView,
        events: Vec<egui::Event>,
    ) -> (SettingsResponse, Vec<egui::epaint::ClippedShape>) {
        let mut result = SettingsResponse::default();
        let mut notify = NotifyConfig::default();
        let mut autostart = false;
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 600.0))),
                events,
                ..Default::default()
            },
            |ui| {
                result = settings(
                    ui,
                    view(
                        "0.1.0（試し用）",
                        general_rows(true, true, true),
                        Some(frequency),
                    ),
                    state,
                    &mut notify,
                    &mut autostart,
                );
            },
        );
        output.textures_delta.clear();
        (result, output.shapes)
    }

    #[test]
    fn english_frequency_choices_fit_their_segments() {
        let ctx = egui::Context::default();
        let row = Rect::from_min_size(Pos2::new(20.0, 20.0), vec2(400.0, 60.0));
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1_000.0, 600.0))),
                ..Default::default()
            },
            |ui| {
                frequency_controls(
                    ui,
                    Language::En,
                    row,
                    FrequencyView {
                        hz: 50,
                        pending: false,
                    },
                    false,
                );
            },
        );
        output.textures_delta.clear();
        let left = row.right() - 144.0;
        let mid = left + 64.0;
        let right = mid + 64.0;
        let fifty = text_rect(&output.shapes, settings::power_frequency_50(Language::En));
        let sixty = text_rect(&output.shapes, settings::power_frequency_60(Language::En));
        assert!(left <= fifty.left() && fifty.right() <= mid);
        assert!(mid <= sixty.left() && sixty.right() <= right);
    }

    #[test]
    fn frequency_choices_and_independent_notices_stay_inside_their_card() {
        for width in [1_109.0, 1_000.0] {
            for hz in [50, 60] {
                for pending in [false, true] {
                    for error_row in [
                        None,
                        Some(SettingRow::Startup),
                        Some(SettingRow::PowerFrequency),
                    ] {
                        let mut state = SettingsState {
                            save_error: error_row,
                            ..Default::default()
                        };
                        let (_, shapes) = frequency_frame(
                            &egui::Context::default(),
                            width,
                            &mut state,
                            FrequencyView { hz, pending },
                            Vec::new(),
                        );
                        let panels = cards(&shapes);
                        assert_eq!(panels.len(), 3);
                        let panel = panels[2];
                        assert_eq!(
                            panel.height(),
                            104.0
                                + 28.0
                                    * (usize::from(pending)
                                        + usize::from(
                                            error_row == Some(SettingRow::PowerFrequency)
                                        )) as f32
                        );
                        assert!(panels[1].bottom() < panel.top());
                        let label = text_rect(&shapes, "電源周波数");
                        assert_eq!(label.left(), panel.left() + 20.0);
                        let choices: Vec<_> = shapes
                            .iter()
                            .filter_map(|clipped| match &clipped.shape {
                                Shape::Rect(shape)
                                    if shape.fill == INK
                                        && shape.rect.size() == vec2(64.0, 34.0) =>
                                {
                                    Some(shape.rect)
                                }
                                _ => None,
                            })
                            .collect();
                        assert_eq!(choices.len(), 1);
                        assert_eq!(
                            choices[0].right(),
                            panel.right() - if hz == 60 { 16.0 } else { 80.0 }
                        );
                        for text in ["50Hz", "60Hz"] {
                            assert!(panel.contains_rect(text_rect(&shapes, text)));
                        }
                        assert!(label.right() + 24.0 < text_rect(&shapes, "50Hz").left());
                        assert_eq!(
                            text_count(&shapes, FREQUENCY_PENDING_TEXT),
                            usize::from(pending)
                        );
                        assert_eq!(
                            text_count(&shapes, SAVE_ERROR_TEXT),
                            usize::from(error_row.is_some())
                        );
                        if pending {
                            let notice = text_rect(&shapes, FREQUENCY_PENDING_TEXT);
                            assert!(panel.contains_rect(notice));
                            assert_eq!(notice.left(), panel.left() + 44.0);
                            let wait = Color32::from_rgb(0x4b, 0xa3, 0xff);
                            let center = pos2(panel.left() + 28.0, notice.top() + 10.0);
                            assert!(shapes.iter().any(|clipped| matches!(&clipped.shape,
                                Shape::Path(shape) if shape.fill == wait && shape.points.len() == 13
                                    && shape.points.iter().all(|point| (point.distance(center) - 16.0 * 0.42).abs() < 0.001))));
                            assert!(shapes.iter().any(|clipped| matches!(&clipped.shape,
                                Shape::Circle(shape) if shape.center == center
                                    && (shape.radius - (16.0 * 0.42 - 0.75)).abs() < 0.001
                                    && shape.stroke == Stroke::new(1.5, wait))));
                        }
                        if error_row == Some(SettingRow::PowerFrequency) {
                            let error = text_rect(&shapes, SAVE_ERROR_TEXT);
                            assert!(panel.contains_rect(error));
                            if pending {
                                assert!(
                                    error.bottom()
                                        < text_rect(&shapes, FREQUENCY_PENDING_TEXT).top()
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn estimate_switch_shares_the_tracking_card_above_frequency_with_only_failure_feedback() {
        for width in [1_109.0, 1_000.0] {
            for mode in [EstimateMode::Estimate, EstimateMode::Hold] {
                for pending in [false, true] {
                    for failed in [false, true] {
                        let mut state = SettingsState {
                            estimate_mode: mode,
                            save_error: failed.then_some(SettingRow::EstimateMode),
                            ..Default::default()
                        };
                        let (_, shapes) = frequency_frame(
                            &egui::Context::default(),
                            width,
                            &mut state,
                            FrequencyView { hz: 50, pending },
                            Vec::new(),
                        );
                        let panels = cards(&shapes);
                        assert_eq!(panels.len(), 3);
                        let panel = panels[2];
                        assert_eq!(
                            panel.height(),
                            104.0 + 28.0 * (usize::from(pending) + usize::from(failed)) as f32
                        );
                        let name =
                            text_rect(&shapes, "トラッキング喪失時にトラッカー位置を推定する");
                        let frequency = text_rect(&shapes, "電源周波数");
                        assert!(panel.contains_rect(name));
                        assert_eq!(name.left(), panel.left() + 20.0);
                        assert!(name.right() + 24.0 < panel.right() - 100.0);
                        assert_eq!(
                            frequency.center().y - name.center().y,
                            52.0 + 28.0 * usize::from(failed) as f32
                        );
                        let toggle = Rect::from_min_size(
                            pos2(panel.right() - 56.0, panel.top() + 16.0),
                            vec2(40.0, 20.0),
                        );
                        assert!(shapes.iter().any(|clipped| matches!(&clipped.shape,
                            Shape::Rect(shape) if shape.rect == toggle
                                && (shape.fill == INK) == (mode == EstimateMode::Estimate))));
                        assert_eq!(text_count(&shapes, SAVE_ERROR_TEXT), usize::from(failed));
                        if failed {
                            let error = text_rect(&shapes, SAVE_ERROR_TEXT);
                            assert!(name.bottom() < error.top());
                            assert!(error.bottom() < frequency.top());
                        }
                        assert_eq!(state.estimate_mode, mode);
                    }
                }
            }
        }
    }

    #[test]
    fn integrated_without_frequency_has_one_switch_card_and_monitor_has_no_tracking_group() {
        for integrated in [false, true] {
            for failed in [false, true] {
                let mut state = SettingsState {
                    save_error: failed.then_some(SettingRow::EstimateMode),
                    ..Default::default()
                };
                state.release.integrated = integrated;
                let shapes = paint(1_000.0, state, false);
                let panels = cards(&shapes);
                assert_eq!(panels.len(), 2 + usize::from(integrated));
                assert_eq!(text_count(&shapes, ESTIMATE_LABEL), usize::from(integrated));
                assert_eq!(text_count(&shapes, "電源周波数"), 0);
                assert_eq!(
                    text_count(&shapes, SAVE_ERROR_TEXT),
                    usize::from(integrated && failed)
                );
                if integrated {
                    assert_eq!(panels[2].height(), 52.0 + 28.0 * usize::from(failed) as f32);
                }
            }
        }
    }

    #[test]
    fn estimate_click_and_keyboard_request_a_mode_without_overwriting_the_saved_value() {
        for mode in [EstimateMode::Estimate, EstimateMode::Hold] {
            let ctx = egui::Context::default();
            let mut state = SettingsState {
                estimate_mode: mode,
                ..Default::default()
            };
            let frequency = FrequencyView {
                hz: 60,
                pending: false,
            };
            let (_, shapes) = frequency_frame(&ctx, 1_000.0, &mut state, frequency, Vec::new());
            let target = text_rect(&shapes, ESTIMATE_LABEL).center();
            let (pressed, _) =
                frequency_frame(&ctx, 1_000.0, &mut state, frequency, pointer(target, true));
            assert_eq!(pressed.estimate_mode, None);
            let (released, _) =
                frequency_frame(&ctx, 1_000.0, &mut state, frequency, pointer(target, false));
            let next = if mode == EstimateMode::Estimate {
                EstimateMode::Hold
            } else {
                EstimateMode::Estimate
            };
            assert_eq!(released.estimate_mode, Some(next));
            assert_eq!(state.estimate_mode, mode);
            state.save_result(SettingRow::EstimateMode, false);
            let (_, shapes) = frequency_frame(&ctx, 1_000.0, &mut state, frequency, Vec::new());
            assert_eq!(text_count(&shapes, SAVE_ERROR_TEXT), 1);
            assert_eq!(state.estimate_mode, mode);
            let panel = cards(&shapes)[2];
            let toggle = Rect::from_min_size(
                pos2(panel.right() - 56.0, panel.top() + 16.0),
                vec2(40.0, 20.0),
            );
            // Pointer clicks do not assign keyboard focus in egui. Reach this
            // switch through the same Tab navigation a keyboard user uses.
            let mut focused = false;
            for _ in 0..10 {
                let mut tab = key(egui::Key::Tab);
                tab.push(egui::Event::Key {
                    key: egui::Key::Tab,
                    physical_key: None,
                    pressed: false,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                });
                let (_, shapes) = frequency_frame(&ctx, 1_000.0, &mut state, frequency, tab);
                focused = shapes.iter().any(|clipped| {
                    matches!(&clipped.shape,
                    Shape::Rect(shape) if shape.rect == toggle.expand(2.0)
                        && shape.stroke == Stroke::new(2.0, INK))
                });
                if focused {
                    break;
                }
            }
            assert!(focused, "estimate switch must be reachable with Tab");
            let (keyboard, _) =
                frequency_frame(&ctx, 1_000.0, &mut state, frequency, key(egui::Key::Space));
            assert_eq!(keyboard.estimate_mode, Some(next));
            assert_eq!(state.estimate_mode, mode);
        }
    }

    fn pointer(pos: Pos2, pressed: bool) -> Vec<egui::Event> {
        vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            },
        ]
    }

    fn key(key: egui::Key) -> Vec<egui::Event> {
        vec![egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }]
    }

    #[test]
    fn back_header_matches_the_design_and_returns_from_both_settings_pages() {
        for page in [SettingsPage::General, SettingsPage::Version] {
            let ctx = egui::Context::default();
            let mut state = SettingsState {
                page,
                save_error: Some(SettingRow::Startup),
                ..Default::default()
            };
            let before = state.clone();
            let frequency = FrequencyView {
                hz: 60,
                pending: false,
            };
            frequency_frame(&ctx, 1000.0, &mut state, frequency, Vec::new());
            let (_, shapes) = frequency_frame(
                &ctx,
                1000.0,
                &mut state,
                frequency,
                vec![egui::Event::PointerMoved(pos2(36.0, 36.0))],
            );
            let title = text_rect(&shapes, "設定");
            assert_eq!(title.left(), 60.0);
            assert!((title.center().y - 36.0).abs() <= 0.01);
            assert!(shapes.iter().any(|shape| matches!(&shape.shape,
                Shape::Rect(rect) if rect.fill == PANEL_2
                    && rect.rect == Rect::from_min_size(pos2(20.0, 20.0), vec2(32.0, 32.0))
                    && rect.corner_radius == egui::CornerRadius::same(6)
            )));
            assert!(shapes.iter().any(|shape| matches!(&shape.shape,
                Shape::LineSegment { points, stroke }
                    if *points == [pos2(30.5, 36.0), pos2(41.5, 36.0)]
                        && *stroke == Stroke::new(1.7, INK)
            )));
            // The former right-hand close target no longer closes the settings.
            for pressed in [true, false] {
                let (response, _) = frequency_frame(
                    &ctx,
                    1000.0,
                    &mut state,
                    frequency,
                    pointer(pos2(964.0, 36.0), pressed),
                );
                assert!(!response.closed);
            }
            for pressed in [true, false] {
                let (response, _) = frequency_frame(
                    &ctx,
                    1000.0,
                    &mut state,
                    frequency,
                    pointer(pos2(36.0, 36.0), pressed),
                );
                assert_eq!(response.closed, !pressed);
            }
            let (response, _) =
                frequency_frame(&ctx, 1000.0, &mut state, frequency, key(egui::Key::Escape));
            assert!(response.closed);
            assert_eq!(state, before);
        }
    }

    #[test]
    fn clicking_the_selected_frequency_still_requests_a_save_and_arrows_choose_either_side() {
        let ctx = egui::Context::default();
        let mut state = SettingsState::default();
        let frequency = FrequencyView {
            hz: 60,
            pending: false,
        };
        let (_, shapes) = frequency_frame(&ctx, 1000.0, &mut state, frequency, Vec::new());
        let sixty = text_rect(&shapes, "60Hz").center();
        let (pressed, _) =
            frequency_frame(&ctx, 1000.0, &mut state, frequency, pointer(sixty, true));
        assert_eq!(pressed.frequency, None);
        let (released, _) =
            frequency_frame(&ctx, 1000.0, &mut state, frequency, pointer(sixty, false));
        assert_eq!(released.frequency, Some(60));
        let (left, shapes) = frequency_frame(
            &ctx,
            1000.0,
            &mut state,
            frequency,
            key(egui::Key::ArrowLeft),
        );
        assert_eq!(left.frequency, Some(50));
        assert!(shapes.iter().any(|clipped| matches!(&clipped.shape,
            Shape::Rect(shape) if shape.rect.size() == vec2(132.0, 38.0)
                && shape.stroke.width == 2.0 && shape.stroke.color == INK)));
        let (right, _) = frequency_frame(
            &ctx,
            1000.0,
            &mut state,
            FrequencyView {
                hz: 50,
                pending: false,
            },
            key(egui::Key::ArrowRight),
        );
        assert_eq!(right.frequency, Some(60));
    }

    #[test]
    fn clicking_outside_frequency_choices_does_not_request_a_save() {
        let ctx = egui::Context::default();
        let mut state = SettingsState::default();
        let frequency = FrequencyView {
            hz: 50,
            pending: true,
        };
        let (_, shapes) = frequency_frame(&ctx, 1000.0, &mut state, frequency, Vec::new());
        let name = text_rect(&shapes, "電源周波数").center();
        let choices = shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                Shape::Rect(shape)
                    if shape.rect.size() == vec2(128.0, 34.0)
                        && shape.stroke.width == 1.0
                        && shape.stroke.color == IDLE =>
                {
                    Some(shape.rect)
                }
                _ => None,
            })
            .unwrap();
        for outside in [name, pos2(choices.right() + 1.0, choices.center().y)] {
            frequency_frame(&ctx, 1000.0, &mut state, frequency, pointer(outside, true));
            let (result, _) =
                frequency_frame(&ctx, 1000.0, &mut state, frequency, pointer(outside, false));
            assert_eq!(result.frequency, None);
            assert!(!result.closed);
        }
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
                        Shape::Path(shape) if shape.fill == super::super::FAULT && shape.points.len() == 3)));
                }
            }
        }
    }

    #[test]
    fn autostart_on_has_no_explanatory_line_in_either_launch_mode() {
        for integrated in [false, true] {
            let mut state = SettingsState::default();
            state.release.integrated = integrated;
            let shapes = paint(1_000.0, state, integrated);
            let panels = cards(&shapes);
            assert_eq!(panels[0].height(), 52.0);
            assert!(
                panels[0].contains_rect(text_rect(&shapes, "Windowsの起動時にOpenUTを起動する"))
            );
            assert!(!shapes.iter().any(|clipped| matches!(&clipped.shape,
                Shape::Text(shape) if shape.galley.text().contains("サインインすると")
                    || shape.galley.text().contains("トレイで始まり")
            )));
        }
    }

    #[test]
    fn inline_marks_use_state_colors_while_the_copy_stays_secondary_ink() {
        let context = egui::Context::default();
        for (tone, ink) in [
            (
                crate::ui::view::DeviceTone::Waiting,
                super::super::tone_color(&crate::ui::view::DeviceTone::Waiting),
            ),
            (crate::ui::view::DeviceTone::Fault, super::super::FAULT),
        ] {
            let mut output = context.run_ui(Default::default(), |ui| {
                inline_notice(
                    ui,
                    Rect::from_min_size(Pos2::ZERO, vec2(740.0, 52.0)),
                    SAVE_ERROR_TEXT,
                    tone,
                );
            });
            output.textures_delta.clear();
            assert!(output.shapes.iter().any(|clipped| match &clipped.shape {
                Shape::Path(shape) => shape.fill == ink,
                Shape::Circle(shape) => shape.stroke.color == ink || shape.fill == ink,
                _ => false,
            }));
            assert!(output.shapes.iter().any(|clipped| matches!(&clipped.shape,
                Shape::Text(shape) if shape.galley.job.sections.iter().all(|section| section.format.color == INK_2)
            )));
        }
    }

    #[test]
    fn version_value_and_license_results_stay_inside_their_card() {
        for width in [1_109.0, 1_000.0] {
            for trial in [false, true] {
                for error in [
                    None,
                    Some((OpenError::Missing, "ライセンスのファイルが見つかりません")),
                    Some((
                        OpenError::NotOpened,
                        "ライセンスのフォルダーを開けませんでした",
                    )),
                ] {
                    let shapes = paint(
                        width,
                        SettingsState {
                            page: SettingsPage::Version,
                            save_error: Some(SettingRow::Startup),
                            license_error: error.map(|(error, _)| error),
                            ..Default::default()
                        },
                        trial,
                    );
                    let panels = cards(&shapes);
                    assert_eq!(panels.len(), 2);
                    let panel = panels[0];
                    let links = panels[1];
                    assert_eq!(panel.height(), 104.0);
                    assert_eq!(
                        links.height(),
                        104.0 + if error.is_some() { 28.0 } else { 0.0 }
                    );
                    for text in ["OpenUT", "0.1.0"] {
                        assert!(panel.contains_rect(text_rect(&shapes, text)), "{text}");
                    }
                    for text in ["ヘルプ", "ライセンス", "GitHubで開く", "フォルダーを開く"]
                    {
                        assert!(links.contains_rect(text_rect(&shapes, text)), "{text}");
                    }
                    assert!(panel.contains_rect(text_rect(&shapes, "新しいバージョンを確認する")));
                    let version = text_rect(&shapes, "0.1.0");
                    assert!((panel.right() - version.right() - 16.0).abs() < 0.01);
                    for text in ["開発版", "リリース", "コミット 1234567"] {
                        assert_eq!(text_count(&shapes, text), 0);
                    }
                    assert_eq!(text_count(&shapes, "確かめる前の命令を使う"), 0);
                    assert_eq!(text_count(&shapes, SAVE_ERROR_TEXT), 0);
                    if let Some((_, error)) = error {
                        let rect = text_rect(&shapes, error);
                        assert!(links.contains_rect(rect));
                        assert_eq!(rect.left(), links.left() + 44.0);
                        assert!(rect.top() > text_rect(&shapes, "ライセンス").bottom());
                    }
                }
            }
        }
    }
}
