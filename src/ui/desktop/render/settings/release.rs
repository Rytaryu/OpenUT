//! Release-specific settings rows; all effects are returned to the desktop adapter.

use eframe::egui::{self, Align2, Color32, Rect, Sense, Stroke, StrokeKind, pos2, vec2};

use super::super::{IDLE, INK, INK_2, LINE, MUTED, PANEL, focus_ring, font, label, pill};
use openut::language::Language;
use openut::text::{common, settings};

use crate::ui::release::{self, Action, Inline, InstallPhase, Notice, ReleaseState, Tone};
use crate::ui::view::settings::{SettingRow, SettingsState};

fn inline(language: Language, notices: &[Notice]) -> Vec<Inline> {
    notices
        .iter()
        .map(|notice| notice.inline(language))
        .collect()
}

fn height(notices: &[Inline]) -> f32 {
    notices
        .iter()
        .map(|notice| 8.0 + notice.text.lines().count() as f32 * 20.0)
        .sum()
}

fn panel(ui: &mut egui::Ui, rows: usize, notices: &[Inline]) -> Rect {
    let (rect, _) = ui.allocate_exact_size(
        vec2(ui.available_width(), rows as f32 * 52.0 + height(notices)),
        Sense::hover(),
    );
    ui.painter().rect_filled(rect, 8, PANEL);
    rect
}

pub(in crate::ui::desktop) fn notice(
    ui: &mut egui::Ui,
    language: Language,
    panel: Rect,
    top: f32,
    value: &Inline,
) {
    let center = pos2(panel.left() + 28.0, top + 10.0);
    match value.tone {
        Tone::Hint => {
            let size = 16.0;
            ui.painter()
                .circle_stroke(center, size * 0.42, Stroke::new(size * 0.12, INK_2));
            ui.painter()
                .circle_filled(center + vec2(0.0, -size * 0.19), size * 0.07, INK_2);
            ui.painter().rect_filled(
                Rect::from_min_size(
                    center + vec2(-size * 0.055, -size * 0.07),
                    vec2(size * 0.11, size * 0.29),
                ),
                size * 0.05,
                INK_2,
            );
        }
        Tone::Working => {
            ui.put(
                Rect::from_center_size(center, vec2(16.0, 16.0)),
                egui::Spinner::new().size(16.0).color(INK_2),
            );
        }
        Tone::Ok | Tone::Waiting | Tone::Fault => {
            let tone = match value.tone {
                Tone::Ok => crate::ui::view::DeviceTone::Ok,
                Tone::Waiting => crate::ui::view::DeviceTone::Waiting,
                _ => crate::ui::view::DeviceTone::Fault,
            };
            super::super::mark(
                ui.painter(),
                center,
                16.0,
                &tone,
                super::super::tone_color(&tone),
            );
        }
    }
    for (index, line) in value.text.lines().enumerate() {
        ui.painter().text(
            pos2(panel.left() + 44.0, top + index as f32 * 20.0),
            Align2::LEFT_TOP,
            line,
            font(14.0, false),
            INK_2,
        );
    }
    if value.help {
        let galley = ui.painter().layout_no_wrap(
            value.text.lines().last().unwrap_or("").to_owned(),
            font(14.0, false),
            INK_2,
        );
        let y = top + (value.text.lines().count().saturating_sub(1)) as f32 * 20.0 - 5.0;
        let x = (panel.left() + 44.0 + galley.size().x + 4.0).min(panel.right() - 118.0);
        if pill(
            ui,
            Rect::from_min_size(pos2(x, y), vec2(104.0, 30.0)),
            common::open_steps(language),
            true,
            false,
        ) {
            ui.ctx().open_url(egui::OpenUrl::new_tab(
                openut::build_info::current().driver_guide_url(),
            ));
        }
    }
}

fn notices(ui: &mut egui::Ui, language: Language, panel: Rect, rows: usize, values: &[Inline]) {
    let mut y = panel.top() + rows as f32 * 52.0 - 6.0;
    for value in values {
        notice(ui, language, panel, y, value);
        y += value.text.lines().count() as f32 * 20.0 + 8.0;
    }
}

fn button(
    ui: &mut egui::Ui,
    row: Rect,
    right: f32,
    width: f32,
    text: &str,
    enabled: bool,
    filled: bool,
) -> bool {
    pill(
        ui,
        Rect::from_min_size(
            pos2(right - width, row.center().y - 17.0),
            vec2(width, 34.0),
        ),
        text,
        enabled,
        filled,
    )
}

fn row(panel: Rect, index: usize) -> Rect {
    Rect::from_min_size(
        panel.min + vec2(0.0, index as f32 * 52.0),
        vec2(panel.width(), 52.0),
    )
}
fn name(ui: &egui::Ui, rect: Rect, text: &str) {
    label(
        ui.painter(),
        rect.left_center() + vec2(20.0, 0.0),
        text,
        14.0,
        false,
        INK,
    );
}
fn value(ui: &egui::Ui, rect: Rect, right: f32, text: &str) {
    ui.painter().text(
        pos2(right, rect.center().y),
        Align2::RIGHT_CENTER,
        text,
        font(14.0, false),
        INK_2,
    );
}

fn driver_status(ui: &egui::Ui, rect: Rect, text: &str) {
    let status_left = rect.right() - 16.0 - 112.0 - 16.0 - 176.0;
    label(
        ui.painter(),
        pos2(status_left, rect.center().y),
        text,
        14.0,
        false,
        INK_2,
    );
}
fn line(ui: &egui::Ui, rect: Rect) {
    ui.painter()
        .hline(rect.x_range(), rect.top(), Stroke::new(1.0, LINE));
}

fn toggle(
    ui: &mut egui::Ui,
    language: Language,
    rect: Rect,
    text: &str,
    enabled: &mut bool,
) -> bool {
    name(ui, rect, text);
    toggle_control(ui, language, rect, text, enabled, true)
}

fn toggle_control(
    ui: &mut egui::Ui,
    language: Language,
    rect: Rect,
    text: &str,
    enabled: &mut bool,
    usable: bool,
) -> bool {
    let response = ui.interact(
        rect.shrink(3.0),
        ui.scope_id().with(text),
        if usable {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let response = if usable {
        response.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        response
    };
    response
        .widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, usable, *enabled, text));
    if response.clicked() {
        *enabled = !*enabled;
    }
    let bounds = Rect::from_min_size(rect.right_center() - vec2(56.0, 10.0), vec2(40.0, 20.0));
    ui.painter().text(
        pos2(bounds.left() - 12.0, rect.center().y),
        Align2::RIGHT_CENTER,
        if *enabled {
            settings::on(language)
        } else {
            settings::off(language)
        },
        font(14.0, false),
        if usable { INK_2 } else { MUTED },
    );
    if *enabled {
        ui.painter()
            .rect_filled(bounds, 10, if usable { INK } else { IDLE });
        ui.painter()
            .circle_filled(bounds.right_center() - vec2(10.0, 0.0), 7.0, PANEL);
    } else {
        let ink = if !usable {
            LINE
        } else if response.hovered() {
            INK_2
        } else {
            IDLE
        };
        ui.painter().rect(
            bounds,
            10,
            Color32::TRANSPARENT,
            Stroke::new(1.5, ink),
            StrokeKind::Inside,
        );
        ui.painter()
            .circle_filled(bounds.left_center() + vec2(10.0, 0.0), 6.0, ink);
    }
    focus_ring(ui.painter(), bounds, response.has_focus());
    response.clicked()
}

fn beta_toggle(
    ui: &mut egui::Ui,
    language: Language,
    rect: Rect,
    state: &ReleaseState,
) -> Option<Action> {
    let name = settings::receive_beta(language);
    ui.painter().hline(
        (rect.left() + 44.0)..=rect.right(),
        rect.top(),
        Stroke::new(1.0, LINE),
    );
    let usable = state.preferences.update_check;
    for (text, top, color) in [
        (name, 15.0, INK),
        (settings::beta_description(language), 37.0, INK_2),
    ] {
        ui.painter().text(
            rect.min + vec2(44.0, top),
            Align2::LEFT_TOP,
            text,
            font(14.0, false),
            if usable { color } else { MUTED },
        );
    }
    let mut selected = state.preferences.update_beta;
    toggle_control(ui, language, rect, name, &mut selected, usable)
        .then_some(Action::Beta(selected))
}

pub(super) fn steamvr(
    ui: &mut egui::Ui,
    language: Language,
    release: &ReleaseState,
) -> Option<Action> {
    let state = &release.driver;
    let mut result = None;
    let registration_notices = inline(language, state.registration_notice.as_slice());
    let hub_notices = inline(language, state.hub_notice.as_slice());
    let all_notices: Vec<_> = registration_notices
        .iter()
        .chain(&hub_notices)
        .copied()
        .collect();
    let group = panel(ui, 2, &all_notices);
    let first = Rect::from_min_size(
        group.min,
        vec2(group.width(), 52.0 + height(&registration_notices)),
    );
    let first_row = row(first, 0);
    name(ui, first_row, settings::openut_driver(language));
    let right = first.right() - 16.0;
    if state.startup_pending {
        driver_status(ui, first_row, common::checking(language));
    } else if !state.steamvr_available {
        driver_status(ui, first_row, common::steamvr_not_found(language));
    } else if state.registered {
        driver_status(ui, first_row, settings::driver_registered(language));
        if button(
            ui,
            first_row,
            right,
            112.0,
            settings::unregister(language),
            true,
            false,
        ) {
            result = Some(Action::Unregister);
        }
    } else {
        driver_status(ui, first_row, settings::driver_not_registered(language));
        if button(
            ui,
            first_row,
            right,
            112.0,
            settings::register(language),
            true,
            false,
        ) {
            result = Some(Action::Register);
        }
    }
    notices(ui, language, first, 1, &registration_notices);
    let second = Rect::from_min_size(
        pos2(group.left(), first.bottom()),
        vec2(group.width(), 52.0 + height(&hub_notices)),
    );
    let second_row = row(second, 0);
    line(ui, second_row);
    name(ui, second_row, settings::hub_driver(language));
    use openut::steamvr_settings::HubDriverState as H;
    let right = second.right() - 16.0;
    if state.startup_pending {
        driver_status(ui, second_row, common::checking(language));
    } else {
        match state.hub {
            H::Absent => driver_status(ui, second_row, settings::hub_driver_absent(language)),
            H::Enabled => {
                driver_status(ui, second_row, settings::hub_driver_enabled(language));
                if button(
                    ui,
                    second_row,
                    right,
                    112.0,
                    common::disable(language),
                    true,
                    false,
                ) {
                    result = Some(Action::DisableHub);
                }
            }
            H::Disabled => {
                driver_status(ui, second_row, settings::hub_driver_disabled(language));
                if button(
                    ui,
                    second_row,
                    right,
                    112.0,
                    settings::enable(language),
                    true,
                    false,
                ) {
                    result = Some(Action::RestoreHub);
                }
            }
        }
    }
    notices(ui, language, second, 1, &hub_notices);
    result
}

pub(super) fn report(
    ui: &mut egui::Ui,
    language: Language,
    state: &SettingsState,
) -> Option<Action> {
    let mut result = None;
    let report = &state.release.report;
    let feedback = inline(language, &report.notices);
    let group = panel(ui, 2, &feedback);
    let first = Rect::from_min_size(group.min, vec2(group.width(), 52.0 + height(&feedback)));
    let first_row = row(first, 0);
    name(ui, first_row, settings::report_file(language));
    if button(
        ui,
        first_row,
        first.right() - 16.0,
        60.0,
        settings::create_report(language),
        !report.working,
        false,
    ) {
        result = Some(Action::CreateReport);
    }
    notices(ui, language, first, 1, &feedback);
    let second = Rect::from_min_size(
        pos2(group.left(), first.bottom()),
        vec2(group.width(), 52.0),
    );
    let second_row = row(second, 0);
    line(ui, second_row);
    name(ui, second_row, settings::send_report(language));
    if button(
        ui,
        second_row,
        second.right() - 16.0,
        120.0,
        settings::open_github(language),
        true,
        false,
    ) {
        ui.ctx()
            .open_url(egui::OpenUrl::new_tab(release::ISSUE_URL));
    }
    result
}

fn newer(ui: &mut egui::Ui, language: Language, state: &ReleaseState) -> Option<Action> {
    let latest = state.displayed_release()?;
    let mut result = None;
    let feedback = inline(language, state.update_notice.as_slice());
    let notes = latest.notes.as_deref().unwrap_or("");
    let notes_width = (ui.available_width() - 36.0).max(1.0);
    let notes_galley = ui
        .painter()
        .layout(notes.to_owned(), font(14.0, false), INK_2, notes_width);
    let notes_height = if notes.is_empty() {
        0.0
    } else {
        notes_galley.size().y + 16.0
    };
    let (bounds, _) = ui.allocate_exact_size(
        vec2(
            ui.available_width(),
            52.0 + height(&feedback) + notes_height,
        ),
        Sense::hover(),
    );
    ui.painter().rect_filled(bounds, 8, PANEL);
    let header = row(bounds, 0);
    let heading = settings::new_version(language);
    name(ui, header, heading);
    let title = ui
        .painter()
        .layout_no_wrap(heading.to_owned(), font(14.0, false), INK);
    label(
        ui.painter(),
        header.left_center() + vec2(32.0 + title.size().x, 0.0),
        &latest.version,
        14.0,
        true,
        INK,
    );
    let right = bounds.right() - 16.0;
    match state.install_phase {
        InstallPhase::Idle => {
            if state.can_offer_install() {
                if button(
                    ui,
                    header,
                    right,
                    132.0,
                    settings::update_and_restart(language),
                    true,
                    true,
                ) {
                    result = Some(Action::Update);
                }
                if button(
                    ui,
                    header,
                    right - 140.0,
                    200.0,
                    settings::open_download_page(language),
                    true,
                    false,
                ) {
                    ui.ctx().open_url(egui::OpenUrl::new_tab(&latest.page_url));
                }
            } else if button(
                ui,
                header,
                right,
                200.0,
                settings::open_download_page(language),
                true,
                true,
            ) {
                ui.ctx().open_url(egui::OpenUrl::new_tab(&latest.page_url));
            }
        }
        InstallPhase::Downloading { read, total } => {
            if button(ui, header, right, 76.0, common::stop(language), true, false) {
                result = Some(Action::CancelUpdate);
            }
            let count_right = right - 88.0;
            value(
                ui,
                header,
                count_right,
                &format!(
                    "{:.1} / {:.1} MB",
                    read as f64 / 1_048_576.0,
                    total as f64 / 1_048_576.0
                ),
            );
            progress(
                ui,
                Rect::from_center_size(
                    pos2(count_right - 220.0, header.center().y),
                    vec2(160.0, 6.0),
                ),
                if total == 0 {
                    0.0
                } else {
                    read as f32 / total as f32
                },
            );
        }
        InstallPhase::Preparing => {
            if button(ui, header, right, 76.0, common::stop(language), true, false) {
                result = Some(Action::CancelUpdate);
            }
            value(
                ui,
                header,
                right - 88.0,
                settings::preparing_update(language),
            );
            progress(
                ui,
                Rect::from_center_size(pos2(right - 270.0, header.center().y), vec2(160.0, 6.0)),
                1.0,
            );
        }
        InstallPhase::Restarting => {
            ui.put(
                Rect::from_center_size(pos2(right - 147.0, header.center().y), vec2(20.0, 20.0)),
                egui::Spinner::new().size(20.0).color(INK_2),
            );
            value(ui, header, right, settings::restarting(language));
        }
    }
    notices(ui, language, bounds, 1, &feedback);
    if !notes.is_empty() {
        ui.painter().galley(
            pos2(
                bounds.left() + 20.0,
                bounds.top() + 52.0 + height(&feedback),
            ),
            notes_galley,
            INK_2,
        );
    }
    ui.add_space(12.0);
    result
}

fn progress(ui: &egui::Ui, bounds: Rect, fraction: f32) {
    ui.painter().rect_filled(bounds, 3, LINE);
    ui.painter().rect_filled(
        Rect::from_min_size(
            bounds.min,
            vec2(bounds.width() * fraction.clamp(0.0, 1.0), bounds.height()),
        ),
        3,
        INK,
    );
}

pub(super) fn version(
    ui: &mut egui::Ui,
    language: Language,
    version: &str,
    state: &mut SettingsState,
) -> Option<Action> {
    let mut action = newer(ui, language, &state.release);
    let beta_visible = release::beta_row_visible(version);
    let beta_waiting = state.release.beta_waiting(version);
    let errors = if matches!(
        state.save_error,
        Some(SettingRow::UpdateCheck | SettingRow::UpdateBeta)
    ) {
        inline(language, &[Notice::SaveFailed])
    } else {
        Vec::new()
    };
    let row_height = 104.0 + if beta_visible { 72.0 } else { 0.0 };
    let (current, _) = ui.allocate_exact_size(
        vec2(
            ui.available_width(),
            row_height + height(&errors) + if beta_waiting { 28.0 } else { 0.0 },
        ),
        Sense::hover(),
    );
    ui.painter().rect_filled(current, 8, PANEL);
    let first = row(current, 0);
    name(ui, first, "OpenUT");
    value(ui, first, current.right() - 16.0, version);
    let check_row = row(current, 1);
    line(ui, check_row);
    if toggle(
        ui,
        language,
        check_row,
        settings::check_for_updates(language),
        &mut state.release.preferences.update_check,
    ) {
        action = Some(Action::Check(state.release.preferences.update_check));
    }
    if beta_visible {
        let beta = Rect::from_min_size(current.min + vec2(0.0, 104.0), vec2(current.width(), 72.0));
        if let Some(selected) = beta_toggle(ui, language, beta, &state.release) {
            action = Some(selected);
        }
    }
    let mut feedback_y = current.top() + row_height - 6.0;
    let beta_panel = Rect::from_min_max(current.min + vec2(24.0, 0.0), current.max);
    if beta_waiting {
        let waiting = settings::beta_waiting(language);
        notice(
            ui,
            language,
            beta_panel,
            feedback_y,
            &Inline::new(Tone::Hint, waiting),
        );
        let text = ui
            .painter()
            .layout_no_wrap(waiting.to_owned(), font(14.0, false), INK_2);
        let x = beta_panel.left() + 44.0 + text.size().x + 4.0;
        if pill(
            ui,
            Rect::from_min_size(pos2(x, feedback_y - 5.0), vec2(160.0, 30.0)),
            settings::open_stable_page(language),
            true,
            false,
        ) {
            ui.ctx()
                .open_url(egui::OpenUrl::new_tab(openut::update::STABLE_RELEASE_PAGE));
        }
        feedback_y += 28.0;
    }
    for error in &errors {
        notice(
            ui,
            language,
            if state.save_error == Some(SettingRow::UpdateBeta) {
                beta_panel
            } else {
                current
            },
            feedback_y,
            error,
        );
        feedback_y += 28.0;
    }
    ui.add_space(12.0);
    let license_errors: Vec<_> = state
        .license_error
        .map(|error| Inline::new(Tone::Fault, error.text(language)))
        .into_iter()
        .collect();
    let links = panel(ui, 2, &license_errors);
    let help = row(links, 0);
    name(ui, help, settings::help(language));
    if button(
        ui,
        help,
        links.right() - 16.0,
        120.0,
        settings::open_github(language),
        true,
        false,
    ) {
        ui.ctx().open_url(egui::OpenUrl::new_tab(
            openut::build_info::current().guide_url(),
        ));
    }
    let license = row(links, 1);
    line(ui, license);
    name(ui, license, settings::licenses(language));
    if button(
        ui,
        license,
        links.right() - 16.0,
        132.0,
        settings::open_folder(language),
        true,
        false,
    ) {
        state.license_result(crate::ui::licenses::open());
    }
    notices(ui, language, links, 2, &license_errors);
    action
}

#[cfg(test)]
mod recording_preference_tests {
    use super::*;

    const JA: Language = Language::Ja;

    #[test]
    fn report_page_keeps_report_actions_without_one_shot_recording_controls() {
        use egui::epaint::Shape;

        fn collect_text(shape: &Shape, text: &mut String) {
            match shape {
                Shape::Text(shape) => text.push_str(shape.galley.text()),
                Shape::Vec(shapes) => {
                    for shape in shapes {
                        collect_text(shape, text);
                    }
                }
                _ => {}
            }
        }

        for working in [false, true] {
            let context = egui::Context::default();
            let mut fonts = egui::FontDefinitions::default();
            let regular = fonts.families[&egui::FontFamily::Proportional].clone();
            fonts
                .families
                .insert(crate::ui::desktop::fonts::bold_family(), regular);
            context.set_fonts(fonts);
            context.set_visuals(super::super::super::visuals());
            let mut state = SettingsState::default();
            state.release.report.working = working;
            let mut shapes = Vec::new();
            for frame in 0..2 {
                let mut output = context.run_ui(
                    egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(
                            egui::Pos2::ZERO,
                            vec2(1000.0, 600.0),
                        )),
                        time: Some(frame as f64),
                        ..Default::default()
                    },
                    |ui| assert_eq!(report(ui, JA, &state), None),
                );
                // This text-only check does not upload textures to a renderer.
                output.textures_delta.clear();
                shapes = output.shapes;
            }
            let mut text = String::new();
            for clipped in shapes {
                collect_text(&clipped.shape, &mut text);
            }
            assert!(text.contains("報告用のファイル"));
            assert!(text.contains("作成"));
            assert!(text.contains("GitHubで開く"));
            assert!(!text.contains("次の起動"));
            assert!(!text.contains("記録を取ります"));
        }
    }
}

#[cfg(test)]
mod steamvr_startup_tests {
    use super::*;
    use egui::epaint::Shape;
    use openut::steamvr_settings::HubDriverState;

    const JA: Language = Language::Ja;

    fn render(state: &ReleaseState) -> egui::FullOutput {
        let context = egui::Context::default();
        let mut fonts = egui::FontDefinitions::default();
        let regular = fonts.families[&egui::FontFamily::Proportional].clone();
        fonts
            .families
            .insert(crate::ui::desktop::fonts::bold_family(), regular);
        context.set_fonts(fonts);
        let mut output = egui::FullOutput::default();
        for _ in 0..2 {
            output = context.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(740.0, 300.0))),
                    ..Default::default()
                },
                |ui| assert_eq!(steamvr(ui, JA, state), None),
            );
            output.textures_delta.clear();
        }
        output
    }

    #[test]
    fn startup_values_stay_in_the_status_column_without_buttons_or_premature_absence() {
        let mut release = ReleaseState::new(true, false, Default::default());
        // Even retained values must not be presented as the pending check's result.
        release.driver.steamvr_available = true;
        release.driver.registered = true;
        release.driver.hub = HubDriverState::Enabled;
        let pending = render(&release);
        let values: Vec<_> = pending
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                Shape::Text(shape) if shape.galley.text() == "確認中" => Some(shape.pos),
                _ => None,
            })
            .collect();
        assert_eq!(values.len(), 2);
        assert_eq!(values[0].x, values[1].x);
        assert!(!pending.shapes.iter().any(|clipped| {
            match &clipped.shape {
                Shape::Text(shape) => [
                    "SteamVRが見つかりません",
                    "なし",
                    "登録済み",
                    "有効",
                    "登録",
                    "登録を解除",
                    "無効にする",
                ]
                .contains(&shape.galley.text()),
                Shape::Rect(shape) => shape.rect.size() == vec2(112.0, 34.0),
                _ => false,
            }
        }));
        release.startup_finished(true, true, HubDriverState::Enabled, false, None);
        let ready = render(&release);
        let statuses: Vec<_> = ready
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                Shape::Text(shape) if ["登録済み", "有効"].contains(&shape.galley.text()) => {
                    Some(shape.pos)
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            statuses, values,
            "pending and confirmed values share the same column"
        );
        let buttons: Vec<_> = ready
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                Shape::Rect(shape) if shape.rect.size() == vec2(112.0, 34.0) => Some(shape.rect),
                _ => None,
            })
            .collect();
        assert_eq!(buttons.len(), 2);
        assert_eq!(buttons[0].left() - values[0].x, 176.0 + 16.0);
        assert_eq!(buttons[0].left(), buttons[1].left());

        release.startup_finished(false, false, HubDriverState::Absent, false, None);
        let absent = render(&release);
        for text in ["SteamVRが見つかりません", "なし"] {
            assert!(absent.shapes.iter().any(|clipped| matches!(&clipped.shape,
                Shape::Text(shape) if shape.galley.text() == text
            )));
        }
    }
}

#[cfg(test)]
mod grouped_rows_tests {
    use super::*;
    use egui::epaint::Shape;
    use openut::steamvr_settings::HubDriverError;

    const JA: Language = Language::Ja;

    #[test]
    fn steamvr_and_report_rows_share_one_panel_and_divider_after_the_first_rows_notices() {
        for report_page in [false, true] {
            for feedback in [false, true] {
                let context = egui::Context::default();
                let mut fonts = egui::FontDefinitions::default();
                let regular = fonts.families[&egui::FontFamily::Proportional].clone();
                fonts
                    .families
                    .insert(crate::ui::desktop::fonts::bold_family(), regular);
                context.set_fonts(fonts);
                let mut state = SettingsState::default();
                if feedback {
                    if report_page {
                        state.release.report.notices = vec![Notice::CreatingReport];
                    } else {
                        state.release.driver.registration_notice = Some(Notice::UnregisterFailed);
                        state.release.driver.hub_notice =
                            Some(Notice::HubDriver(HubDriverError::SteamVrRunning));
                    }
                }
                let mut output = egui::FullOutput::default();
                for _ in 0..2 {
                    output = context.run_ui(
                        egui::RawInput {
                            screen_rect: Some(Rect::from_min_size(
                                egui::Pos2::ZERO,
                                vec2(740.0, 400.0),
                            )),
                            ..Default::default()
                        },
                        |ui| {
                            if report_page {
                                report(ui, JA, &state);
                            } else {
                                steamvr(ui, JA, &state.release);
                            }
                        },
                    );
                    output.textures_delta.clear();
                }
                let panels: Vec<_> = output
                    .shapes
                    .iter()
                    .filter_map(|clipped| match &clipped.shape {
                        Shape::Rect(shape)
                            if shape.fill == PANEL
                                && shape.rect.width() > 500.0
                                && shape.corner_radius == egui::CornerRadius::same(8) =>
                        {
                            Some(shape.rect)
                        }
                        _ => None,
                    })
                    .collect();
                assert_eq!(panels.len(), 1);
                let panel = panels[0];
                let first_extra = if feedback { 28.0 } else { 0.0 };
                assert_eq!(
                    panel.height(),
                    104.0 + first_extra + if feedback && !report_page { 28.0 } else { 0.0 }
                );
                let divider = panel.top() + 52.0 + first_extra;
                assert!(output.shapes.iter().any(|clipped| matches!(&clipped.shape,
                    Shape::LineSegment { points, stroke } if points == &[pos2(panel.left(), divider), pos2(panel.right(), divider)] && *stroke == Stroke::new(1.0, LINE)
                )));
                for clipped in &output.shapes {
                    if let Shape::Text(shape) = &clipped.shape {
                        assert!(
                            panel
                                .contains_rect(Rect::from_min_size(shape.pos, shape.galley.size()))
                        );
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod beta_tests {
    use super::*;
    use egui::epaint::{ClippedShape, Shape};

    const JA: Language = Language::Ja;
    const SAVE_ERROR_TEXT: &str = "設定を保存できませんでした";
    const BETA_LABEL: &str = "ベータ版を受け取る";
    const BETA_DESCRIPTION: &str = "試験的な機能を先に使えますが、不具合が残っていることがあります";
    const BETA_WAITING: &str = "次の安定版が出たら通知します";
    const STABLE_PAGE_LABEL: &str = "安定版のページを開く";

    fn context() -> egui::Context {
        let context = egui::Context::default();
        context.set_fonts(crate::ui::desktop::fonts::load().expect("Windows Japanese UI fonts"));
        context.set_visuals(super::super::super::visuals());
        context
    }

    fn frame(
        context: &egui::Context,
        state: &mut SettingsState,
        running: &str,
        events: Vec<egui::Event>,
    ) -> (Option<Action>, egui::FullOutput) {
        let mut action = None;
        let mut output = context.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(1_000.0, 650.0))),
                events,
                ..Default::default()
            },
            |ui| action = version(ui, JA, running, state),
        );
        output.textures_delta.clear();
        (action, output)
    }

    fn text<'a>(shapes: &'a [ClippedShape], value: &str) -> &'a egui::epaint::TextShape {
        shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                Shape::Text(text) if text.galley.text() == value => Some(text),
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing UI text: {value}"))
    }

    fn has_text(shapes: &[ClippedShape], value: &str) -> bool {
        shapes
            .iter()
            .any(|shape| matches!(&shape.shape, Shape::Text(text) if text.galley.text() == value))
    }

    fn current_panel(shapes: &[ClippedShape]) -> Rect {
        let title = text(shapes, "OpenUT").pos;
        shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                Shape::Rect(shape)
                    if shape.fill == PANEL
                        && shape.rect.width() > 700.0
                        && shape.rect.contains(title) =>
                {
                    Some(shape.rect)
                }
                _ => None,
            })
            .unwrap()
    }

    fn pointer(pos: egui::Pos2, pressed: bool) -> Vec<egui::Event> {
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
        [true, false]
            .into_iter()
            .map(|pressed| egui::Event::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            })
            .collect()
    }

    #[test]
    fn approved_report_copy_fits_japanese_fonts_and_keeps_the_sixty_point_button() {
        for outcome in [None, Some(Ok(true)), Some(Err(()))] {
            let context = context();
            let mut state = SettingsState::default();
            assert!(state.release.report.begin());
            if let Some(outcome) = outcome {
                state.release.report.finished(outcome);
            }
            let mut output = egui::FullOutput::default();
            for _ in 0..2 {
                output = context.run_ui(
                    egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(
                            egui::Pos2::ZERO,
                            vec2(740.0, 400.0),
                        )),
                        ..Default::default()
                    },
                    |ui| assert_eq!(report(ui, JA, &state), None),
                );
                output.textures_delta.clear();
            }
            let button = output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    Shape::Rect(shape) if shape.rect.size() == vec2(60.0, 34.0) => Some(shape.rect),
                    _ => None,
                })
                .unwrap();
            let label = text(&output.shapes, "作成");
            assert_eq!(label.galley.rows.len(), 1);
            assert!(button.contains_rect(Rect::from_min_size(label.pos, label.galley.size())));
            assert_eq!(
                label.fallback_color,
                if outcome.is_none() { MUTED } else { INK }
            );
            let expected = match outcome {
                None => "ファイルを作成しています",
                Some(Ok(_)) => "匿名化した報告用のファイルを作成しました",
                Some(Err(_)) => "ファイルを作成できませんでした",
            };
            let notice = text(&output.shapes, expected);
            let panel = output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    Shape::Rect(shape) if shape.fill == PANEL => Some(shape.rect),
                    _ => None,
                })
                .unwrap();
            assert_eq!(notice.galley.rows.len(), 1);
            assert!(panel.contains_rect(Rect::from_min_size(notice.pos, notice.galley.size())));
            assert!(!has_text(&output.shapes, "作る"));
        }
    }

    #[test]
    fn approved_update_failures_fit_one_japanese_notice_line() {
        for (failure, expected) in [
            (
                release::UpdateFailure::NotInstalled,
                "ダウンロードページからインストールしてください",
            ),
            (
                release::UpdateFailure::Location,
                "更新できませんでした。ダウンロードページからインストールしてください",
            ),
            (
                release::UpdateFailure::InvalidFile,
                "ダウンロードしたファイルが正規のものか確認できませんでした",
            ),
            (
                release::UpdateFailure::Clock,
                "PCの日付と時刻を合わせてから、もう一度押してください",
            ),
        ] {
            let context = context();
            let mut state = SettingsState::default();
            state.release.available = Some(release::AvailableRelease {
                version: "1.0.1".to_owned(),
                page_url: "https://github.com/Rytaryu/OpenUT/releases/tag/v1.0.1".to_owned(),
                notes: None,
                installable: true,
            });
            state.release.install_failed(failure);
            let (_, output) = frame(&context, &mut state, "1.0.0", Vec::new());
            let notice = text(&output.shapes, expected);
            let panel = output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    Shape::Rect(shape)
                        if shape.fill == PANEL && shape.rect.contains(notice.pos) =>
                    {
                        Some(shape.rect)
                    }
                    _ => None,
                })
                .unwrap();
            assert_eq!(notice.galley.rows.len(), 1);
            assert!(panel.contains_rect(Rect::from_min_size(notice.pos, notice.galley.size())));
        }
    }

    #[test]
    fn rechecking_after_disabling_beta_keeps_the_actual_download_heading_notes_and_progress() {
        let context = context();
        let mut state = SettingsState::default();
        state.release.integrated = true;
        state.release.installed = true;
        state.release.preferences.update_beta = true;
        let response = br#"[{"draft":false,"prerelease":false,"tag_name":"v1.0.1","body":"stable notes"},{"draft":false,"prerelease":true,"tag_name":"v1.1.0-beta.1","body":"beta notes"}]"#;
        let selected = |beta| {
            openut::update::select_release("1.0.0", beta, response)
                .unwrap()
                .map(|notice| crate::ui::release::AvailableRelease {
                    version: notice.version,
                    page_url: notice.page_url,
                    notes: notice.notes,
                    installable: true,
                })
        };
        state.release.checked(selected(true));
        assert!(
            state
                .release
                .begin_install(crate::ui::release::Busy::default())
        );
        state.release.install_phase = InstallPhase::Downloading {
            read: 25,
            total: 100,
        };
        let (_, before) = frame(&context, &mut state, "1.0.0", Vec::new());
        state.release.beta_enabled(false);
        state.release.checked(selected(false));
        assert_eq!(state.release.available.as_ref().unwrap().version, "1.0.1");
        let (_, after) = frame(&context, &mut state, "1.0.0", Vec::new());
        for output in [&before, &after] {
            assert!(has_text(&output.shapes, "1.1.0-beta.1"));
            assert!(has_text(&output.shapes, "beta notes"));
            assert!(!has_text(&output.shapes, "1.0.1"));
            assert!(!has_text(&output.shapes, "stable notes"));
            assert!(has_text(&output.shapes, "0.0 / 0.0 MB"));
            let bar = output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    Shape::Rect(shape)
                        if shape.fill == LINE && shape.rect.size() == vec2(160.0, 6.0) =>
                    {
                        Some(shape.rect)
                    }
                    _ => None,
                })
                .unwrap();
            assert!(output.shapes.iter().any(|shape| matches!(&shape.shape,
                Shape::Rect(shape) if shape.fill == INK && shape.rect == Rect::from_min_size(bar.min, vec2(40.0, 6.0)))));
        }
        assert_eq!(
            state.release.install_phase,
            InstallPhase::Downloading {
                read: 25,
                total: 100
            }
        );
        assert!(state.release.install_worker_active);
        for phase in [InstallPhase::Preparing, InstallPhase::Restarting] {
            state.release.install_phase = phase;
            let (_, output) = frame(&context, &mut state, "1.0.0", Vec::new());
            assert!(has_text(&output.shapes, "1.1.0-beta.1"));
            assert!(has_text(&output.shapes, "beta notes"));
            assert!(!has_text(&output.shapes, "1.0.1"));
        }
        state.release.cancel_install();
        let (_, output) = frame(&context, &mut state, "1.0.0", Vec::new());
        assert!(has_text(&output.shapes, "1.0.1"));
        assert!(has_text(&output.shapes, "stable notes"));
        assert!(!has_text(&output.shapes, "1.1.0-beta.1"));
    }

    #[test]
    fn beta_row_has_approved_copy_height_indent_and_disabled_switch_palette() {
        for check in [false, true] {
            for beta in [false, true] {
                let context = context();
                let mut state = SettingsState::default();
                state.release.preferences.update_check = check;
                state.release.preferences.update_beta = beta;
                let (_, output) = frame(&context, &mut state, "1.0.0", Vec::new());
                let panel = current_panel(&output.shapes);
                assert_eq!(panel.height(), 104.0 + 72.0);
                let title = text(&output.shapes, BETA_LABEL);
                let description = text(&output.shapes, BETA_DESCRIPTION);
                assert_eq!(title.pos, panel.min + vec2(44.0, 104.0 + 15.0));
                assert_eq!(description.pos, title.pos + vec2(0.0, 22.0));
                assert_eq!(
                    title.galley.job.sections[0].format.color,
                    if check { INK } else { MUTED }
                );
                assert_eq!(
                    description.galley.job.sections[0].format.color,
                    if check { INK_2 } else { MUTED }
                );
                assert!(output.shapes.iter().any(|shape| matches!(&shape.shape,
                    Shape::LineSegment { points, stroke } if *points == [panel.min + vec2(44.0, 104.0), pos2(panel.right(), panel.top() + 104.0)] && *stroke == Stroke::new(1.0, LINE))));
                let switch = Rect::from_min_size(
                    pos2(panel.right() - 56.0, panel.top() + 104.0 + 26.0),
                    vec2(40.0, 20.0),
                );
                assert_eq!(switch.right(), panel.right() - 16.0);
                assert!(output.shapes.iter().any(|shape| matches!(&shape.shape,
                    Shape::Rect(shape) if shape.rect == switch && if beta { shape.fill == if check { INK } else { IDLE } }
                    else { shape.stroke.color == if check { IDLE } else { LINE } })));
            }
        }
        let context = context();
        let mut state = SettingsState::default();
        let (_, output) = frame(&context, &mut state, "0.9.3", Vec::new());
        assert!(!has_text(&output.shapes, BETA_LABEL));
        assert_eq!(current_panel(&output.shapes).height(), 104.0);
    }

    #[test]
    fn beta_clicks_and_tab_only_request_a_value_when_checks_are_enabled() {
        for check in [false, true] {
            for beta in [false, true] {
                for label in [BETA_LABEL, BETA_DESCRIPTION] {
                    let context = context();
                    let mut state = SettingsState::default();
                    state.release.preferences.update_check = check;
                    state.release.preferences.update_beta = beta;
                    let (_, output) = frame(&context, &mut state, "1.0.0", Vec::new());
                    let panel = current_panel(&output.shapes);
                    let pos = text(&output.shapes, label).pos + vec2(5.0, 5.0);
                    assert_eq!(
                        frame(&context, &mut state, "1.0.0", pointer(pos, true)).0,
                        None
                    );
                    assert_eq!(
                        frame(&context, &mut state, "1.0.0", pointer(pos, false)).0,
                        check.then_some(Action::Beta(!beta))
                    );
                    assert_eq!(state.release.preferences.update_beta, beta);
                    let switch = Rect::from_min_size(
                        pos2(panel.right() - 56.0, panel.top() + 130.0),
                        vec2(40.0, 20.0),
                    );
                    let mut focused = false;
                    for _ in 0..8 {
                        let (_, output) = frame(&context, &mut state, "1.0.0", key(egui::Key::Tab));
                        if output.shapes.iter().any(|shape| matches!(&shape.shape,
                            Shape::Rect(shape) if shape.rect == switch.expand(2.0) && shape.stroke == Stroke::new(2.0, INK))) {
                            focused = true;
                            break;
                        }
                    }
                    assert_eq!(focused, check, "disabled beta row must be skipped by Tab");
                    if focused {
                        assert_eq!(
                            frame(&context, &mut state, "1.0.0", key(egui::Key::Space)).0,
                            Some(Action::Beta(!beta))
                        );
                    }
                    assert_eq!(state.release.preferences.update_beta, beta);
                }
            }
        }
    }

    #[test]
    fn stable_waiting_notice_precedes_save_failure_and_opens_only_the_latest_stable_page() {
        let context = context();
        let mut state = SettingsState {
            save_error: Some(SettingRow::UpdateBeta),
            ..Default::default()
        };
        let (_, output) = frame(&context, &mut state, "1.1.0-beta.2", Vec::new());
        let panel = current_panel(&output.shapes);
        let hint = text(&output.shapes, BETA_WAITING);
        let error = text(&output.shapes, SAVE_ERROR_TEXT);
        assert_eq!(hint.pos.x, panel.left() + 68.0);
        assert_eq!(error.pos.y - hint.pos.y, 28.0);
        assert!(text(&output.shapes, STABLE_PAGE_LABEL).pos.y < hint.pos.y + 20.0);
        assert!(output.shapes.iter().any(|shape| matches!(&shape.shape,
            Shape::Circle(circle) if circle.center == pos2(panel.left() + 52.0, hint.pos.y + 10.0)
                && circle.stroke == Stroke::new(16.0 * 0.12, INK_2))));
        let button = text(&output.shapes, STABLE_PAGE_LABEL).pos + vec2(5.0, 5.0);
        frame(&context, &mut state, "1.1.0-beta.2", pointer(button, true));
        let (_, output) = frame(&context, &mut state, "1.1.0-beta.2", pointer(button, false));
        assert!(output.platform_output.commands.iter().any(|command| matches!(command,
            egui::OutputCommand::OpenUrl(url) if url.url == "https://github.com/Rytaryu/OpenUT/releases/latest")));
        state.release.preferences.update_check = false;
        let (_, output) = frame(&context, &mut state, "1.1.0-beta.2", Vec::new());
        assert!(!has_text(&output.shapes, BETA_WAITING));
        state.release.preferences.update_check = true;
        state.release.available = Some(crate::ui::release::AvailableRelease {
            version: "1.1.0-beta.3".to_owned(),
            page_url: String::new(),
            notes: None,
            installable: false,
        });
        let (_, output) = frame(&context, &mut state, "1.1.0-beta.2", Vec::new());
        assert!(!has_text(&output.shapes, BETA_WAITING));
        assert!(has_text(&output.shapes, "新しいバージョン"));
        assert!(has_text(&output.shapes, "1.1.0-beta.3"));
        assert!(
            !output
                .shapes
                .iter()
                .any(|shape| matches!(&shape.shape, Shape::Text(text)
            if text.galley.text().contains("（ベータ版）")))
        );
        assert_eq!(
            openut::text::main_window::new_version(JA),
            "新しいバージョンがあります"
        );
    }
}
