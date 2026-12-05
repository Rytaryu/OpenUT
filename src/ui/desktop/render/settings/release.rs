//! Release-specific settings rows; all effects are returned to the desktop adapter.

use eframe::egui::{self, Align2, Color32, Rect, Sense, Stroke, StrokeKind, pos2, vec2};

use super::super::{IDLE, INK, INK_2, LINE, PANEL, PANEL_2, focus_ring, font, label, pill};
use crate::ui::release::{self, Action, Inline, InstallPhase, ReleaseState, Tone};
use crate::ui::view::settings::{SAVE_ERROR_TEXT, SettingRow, SettingsState};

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

pub(in crate::ui::desktop) fn notice(ui: &mut egui::Ui, panel: Rect, top: f32, value: &Inline) {
    let center = pos2(panel.left() + 28.0, top + 10.0);
    match value.tone {
        Tone::Info => info(ui.painter(), center, 16.0),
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
            super::super::mark(ui.painter(), center, 16.0, &tone, INK_2);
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
            "手順を開く",
            true,
            false,
        ) {
            ui.ctx().open_url(egui::OpenUrl::new_tab(
                openut::build_info::current().guide_url(),
            ));
        }
    }
}

fn notices(ui: &mut egui::Ui, panel: Rect, rows: usize, values: &[Inline]) {
    let mut y = panel.top() + rows as f32 * 52.0 - 6.0;
    for value in values {
        notice(ui, panel, y, value);
        y += value.text.lines().count() as f32 * 20.0 + 8.0;
    }
}

pub(in crate::ui::desktop) fn info(painter: &egui::Painter, center: egui::Pos2, size: f32) {
    painter.circle_stroke(center, size * 0.42, Stroke::new(size * 0.12, INK_2));
    painter.circle_filled(center + vec2(0.0, -size * 0.19), size * 0.07, INK_2);
    painter.rect_filled(
        Rect::from_min_size(
            center + vec2(-size * 0.055, -size * 0.07),
            vec2(size * 0.11, size * 0.29),
        ),
        size * 0.05,
        INK_2,
    );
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
fn line(ui: &egui::Ui, rect: Rect) {
    ui.painter()
        .hline(rect.x_range(), rect.top(), Stroke::new(1.0, LINE));
}

fn toggle(ui: &mut egui::Ui, rect: Rect, text: &str, enabled: &mut bool) -> bool {
    let response = ui
        .interact(rect.shrink(3.0), ui.scope_id().with(text), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::CheckBox, ui.is_enabled(), *enabled, text)
    });
    if response.clicked() {
        *enabled = !*enabled;
    }
    name(ui, rect, text);
    let bounds = Rect::from_min_size(rect.right_center() - vec2(56.0, 10.0), vec2(40.0, 20.0));
    value(
        ui,
        rect,
        bounds.left() - 12.0,
        if *enabled { "オン" } else { "オフ" },
    );
    if *enabled {
        ui.painter().rect_filled(bounds, 10, INK);
        ui.painter()
            .circle_filled(bounds.right_center() - vec2(10.0, 0.0), 7.0, PANEL);
    } else {
        let ink = if response.hovered() { INK_2 } else { IDLE };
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

pub(super) fn steamvr(ui: &mut egui::Ui, release: &ReleaseState) -> Option<Action> {
    let state = &release.driver;
    let mut result = None;
    let registration_notices: Vec<_> = state.registration_notice.clone().into_iter().collect();
    let first = panel(ui, 1, &registration_notices);
    let first_row = row(first, 0);
    name(ui, first_row, "OpenUTのドライバー");
    let right = first.right() - 16.0;
    if !state.steamvr_available {
        value(ui, first_row, right, "SteamVRが見つかりません");
    } else if state.registered {
        value(ui, first_row, right - 228.0, "登録済み");
        if button(
            ui,
            first_row,
            right - 110.0,
            104.0,
            "登録し直す",
            true,
            false,
        ) {
            result = Some(Action::Register);
        }
        if button(ui, first_row, right, 102.0, "登録を解除", true, false) {
            result = Some(Action::Unregister);
        }
    } else {
        value(ui, first_row, right - 114.0, "未登録");
        if button(ui, first_row, right, 98.0, "登録する", true, false) {
            result = Some(Action::Register);
        }
    }
    notices(ui, first, 1, &registration_notices);
    ui.add_space(0.0);
    let hub_notices: Vec<_> = state.hub_notice.clone().into_iter().collect();
    let second = panel(ui, 1, &hub_notices);
    let second_row = row(second, 0);
    name(ui, second_row, "VIVE Hubのドライバー");
    use openut::steamvr_settings::HubDriverState as H;
    let right = second.right() - 16.0;
    match state.hub {
        H::Absent => value(ui, second_row, right, "なし"),
        H::Enabled => {
            value(ui, second_row, right - 120.0, "有効");
            if button(ui, second_row, right, 104.0, "無効にする", true, false) {
                result = Some(Action::DisableHub);
            }
        }
        H::Disabled => {
            value(ui, second_row, right - 150.0, "無効");
            if button(ui, second_row, right, 134.0, "VIVE Hubに戻す", true, false) {
                result = Some(Action::RestoreHub);
            }
        }
    }
    notices(ui, second, 1, &hub_notices);
    result
}

pub(super) fn report(ui: &mut egui::Ui, state: &mut SettingsState) -> Option<Action> {
    let mut result = None;
    let report = &state.release.report;
    let first = panel(ui, 1, &report.notices);
    let first_row = row(first, 0);
    name(ui, first_row, "報告用のファイル");
    if button(
        ui,
        first_row,
        first.right() - 16.0,
        60.0,
        "作る",
        !report.working,
        false,
    ) {
        result = Some(Action::CreateReport);
    }
    notices(ui, first, 1, &report.notices);
    let second = panel(ui, 1, &[]);
    let second_row = row(second, 0);
    name(ui, second_row, "報告する");
    if button(
        ui,
        second_row,
        second.right() - 16.0,
        120.0,
        "GitHubで開く",
        true,
        false,
    ) {
        ui.ctx()
            .open_url(egui::OpenUrl::new_tab(release::ISSUE_URL));
    }
    ui.add_space(12.0);
    let mut values = Vec::new();
    if state.save_error == Some(SettingRow::RecordNextStart) {
        values.push(Inline::new(Tone::Fault, SAVE_ERROR_TEXT));
    }
    if state.release.preferences.record_next_start {
        values.push(Inline::new(Tone::Waiting, release::NEXT_RECORD_NOTICE));
    }
    let third = panel(ui, 1, &values);
    if toggle(
        ui,
        row(third, 0),
        "次の起動のときだけ、ドングルの記録を残す",
        &mut state.release.preferences.record_next_start,
    ) {
        result = Some(Action::Record(state.release.preferences.record_next_start));
    }
    notices(ui, third, 1, &values);
    result
}

fn newer(ui: &mut egui::Ui, state: &mut ReleaseState) -> Option<Action> {
    let latest = state.available.as_ref().or(state.install_target.as_ref())?;
    let mut result = None;
    let feedback: Vec<_> = state.update_notice.clone().into_iter().collect();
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
    name(ui, header, "新しいバージョン");
    let title = ui
        .painter()
        .layout_no_wrap("新しいバージョン".to_owned(), font(14.0, false), INK);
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
                if button(ui, header, right, 132.0, "更新して再起動", true, true) {
                    result = Some(Action::Update);
                }
                if button(
                    ui,
                    header,
                    right - 140.0,
                    200.0,
                    "ダウンロードページを開く",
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
                "ダウンロードページを開く",
                true,
                true,
            ) {
                ui.ctx().open_url(egui::OpenUrl::new_tab(&latest.page_url));
            }
        }
        InstallPhase::Downloading { read, total } => {
            if button(ui, header, right, 76.0, "やめる", true, false) {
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
            if button(ui, header, right, 76.0, "やめる", true, false) {
                result = Some(Action::CancelUpdate);
            }
            value(ui, header, right - 88.0, "準備しています");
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
            value(ui, header, right, "再起動しています");
        }
    }
    notices(ui, bounds, 1, &feedback);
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
    version: &str,
    state: &mut SettingsState,
) -> Option<Action> {
    let mut action = newer(ui, &mut state.release);
    let errors = if state.save_error == Some(SettingRow::UpdateCheck) {
        vec![Inline::new(Tone::Fault, SAVE_ERROR_TEXT)]
    } else {
        Vec::new()
    };
    let current = panel(ui, 2, &errors);
    let first = row(current, 0);
    name(ui, first, "OpenUT");
    let mut right = current.right() - 16.0;
    for field in version.rsplit("  ") {
        let galley = ui
            .painter()
            .layout_no_wrap(field.to_owned(), font(14.0, false), INK_2);
        let width = galley.size().x;
        ui.painter().galley(
            pos2(right - width, first.center().y - galley.size().y / 2.0),
            galley,
            INK_2,
        );
        right -= width + 16.0;
    }
    let check_row = row(current, 1);
    line(ui, check_row);
    if toggle(
        ui,
        check_row,
        "新しいバージョンを確認する",
        &mut state.release.preferences.update_check,
    ) {
        action = Some(Action::Check(state.release.preferences.update_check));
    }
    notices(ui, current, 2, &errors);
    ui.add_space(12.0);
    let license_errors: Vec<_> = state
        .license_error
        .map(|text| Inline::new(Tone::Fault, text))
        .into_iter()
        .collect();
    let links = panel(ui, 2, &license_errors);
    let help = row(links, 0);
    name(ui, help, "ヘルプ");
    if button(
        ui,
        help,
        links.right() - 16.0,
        120.0,
        "GitHubで開く",
        true,
        false,
    ) {
        ui.ctx().open_url(egui::OpenUrl::new_tab(
            openut::build_info::current().guide_url(),
        ));
    }
    let license = row(links, 1);
    line(ui, license);
    name(ui, license, "ライセンス");
    if button(
        ui,
        license,
        links.right() - 16.0,
        132.0,
        "フォルダーを開く",
        true,
        false,
    ) {
        state.license_result(crate::ui::licenses::open());
    }
    notices(ui, links, 2, &license_errors);
    if state.release.development {
        ui.add_space(12.0);
        let mut values = Vec::new();
        if state.save_error == Some(SettingRow::UnconfirmedCommands) {
            values.push(Inline::new(Tone::Fault, SAVE_ERROR_TEXT));
        }
        if state.release.developer_pending() {
            values.push(Inline::new(Tone::Waiting, release::DEVELOPER_NOTICE));
        }
        let development = panel(ui, 1, &values);
        if toggle(
            ui,
            row(development, 0),
            "確かめる前の命令を使う",
            &mut state.release.preferences.unconfirmed_commands,
        ) {
            action = Some(Action::Unconfirmed(
                state.release.preferences.unconfirmed_commands,
            ));
        }
        notices(ui, development, 1, &values);
    }
    action
}
