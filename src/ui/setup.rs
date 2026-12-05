//! Desktop presentation of the live tracker setup snapshot.

pub(in crate::ui) mod audio;
pub(in crate::ui) mod model;

#[cfg(windows)]
mod art;

#[cfg(windows)]
use std::time::Duration;
#[cfg(windows)]
use {
    crate::ui::desktop::{fonts, render},
    crate::ui::view::DeviceTone,
    eframe::egui::{
        self, Align2, Color32, FontFamily, FontId, Margin, Painter, Pos2, Rect, Sense, Shape,
        Stroke, Vec2, pos2, vec2,
    },
    model::{Action, Mark, Picture, Screen, StepState},
    openut_runtime::setup::{Failure, SetupView, scan::ReachAngles},
};

#[cfg(windows)]
const BG: Color32 = Color32::from_rgb(0x14, 0x18, 0x21);
#[cfg(windows)]
const PANEL: Color32 = Color32::from_rgb(0x1c, 0x21, 0x2b);
#[cfg(windows)]
const PANEL_2: Color32 = Color32::from_rgb(0x26, 0x2c, 0x38);
#[cfg(windows)]
const LINE: Color32 = Color32::from_rgb(0x2f, 0x36, 0x44);
#[cfg(windows)]
const INK: Color32 = Color32::from_rgb(0xec, 0xef, 0xf4);
#[cfg(windows)]
const INK_2: Color32 = Color32::from_rgb(0xa2, 0xab, 0xba);
#[cfg(windows)]
const ON_STATE: Color32 = Color32::from_rgb(0x10, 0x13, 0x1a);
#[cfg(windows)]
const IDLE: Color32 = Color32::from_rgb(0x6b, 0x75, 0x88);
#[cfg(windows)]
const OK: Color32 = Color32::from_rgb(0x45, 0xc4, 0x86);
#[cfg(windows)]
const WAIT: Color32 = Color32::from_rgb(0x4b, 0xa3, 0xff);
#[cfg(windows)]
const FAULT: Color32 = Color32::from_rgb(0xff, 0x72, 0x66);
#[cfg(windows)]
#[derive(Default)]
pub(in crate::ui) struct SetupUi {
    art: art::Art,
    button_entry: Option<(Option<Action>, Option<Action>)>,
}

#[cfg(windows)]
#[derive(Clone, Copy)]
pub(in crate::ui) struct HostHeader<'a> {
    pub(in crate::ui) name: &'a str,
    pub(in crate::ui) serial: Option<(&'a str, &'a str)>,
    pub(in crate::ui) notice_tail: Option<&'a str>,
}

#[cfg(windows)]
pub(in crate::ui) fn update_zoom(ctx: &egui::Context, open: bool) {
    let viewport = crate::ui::desktop::frame::content_rect(ctx).size() * ctx.zoom_factor();
    let factor = if open {
        logical_zoom(viewport.x, viewport.y)
    } else {
        1.0
    };
    ctx.set_zoom_factor(factor);
}

fn logical_zoom(width: f32, height: f32) -> f32 {
    (width / 1_120.0).min(height / 640.0).clamp(1.0, 1.75)
}

#[cfg(windows)]
pub(in crate::ui) fn draw(
    ui: &mut egui::Ui,
    view: &SetupView,
    tracker: Option<HostHeader<'_>>,
    state: &mut SetupUi,
    animations: bool,
    reach_angles: ReachAngles,
    restart_required: Option<Failure>,
) -> Option<Action> {
    let failed_tracker = tracker
        .filter(|_| view.failure == Some(Failure::HostDisconnected))
        .map(|tracker| short_tracker_name(tracker.name, tracker.notice_tail));
    let screen = model::present_with_restart(view, failed_tracker.as_deref(), restart_required)?;
    // The tracker pose continues to update when Windows animation effects are off.
    if matches!(
        screen.picture,
        Picture::Identify | Picture::HoldStill | Picture::Lower | Picture::Raise | Picture::Scan(_)
    ) || screen.mark == Mark::Busy
    {
        ui.ctx().request_repaint_after(Duration::from_millis(33));
    }
    let frame = egui::Frame::NONE
        .fill(BG)
        .inner_margin(Margin::symmetric(20, 16));
    egui::CentralPanel::default()
        .frame(frame)
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let tracker = tracker.filter(|_| view.host.is_some() && view.step >= 2);
            let clicked = header(ui, &screen, tracker, state);
            ui.add_space(8.0);
            steps(ui, screen.steps);
            ui.add_space(12.0);
            stage_panel(ui, view, &screen, state, animations, reach_angles);
            clicked.or_else(|| {
                screen.escape.filter(|_| {
                    ui.is_enabled()
                        && ui.input_mut(|input| {
                            input.consume_key(egui::Modifiers::NONE, egui::Key::Escape)
                        })
                })
            })
        })
        .inner
}

#[cfg(windows)]
fn header(
    ui: &mut egui::Ui,
    screen: &Screen,
    tracker: Option<HostHeader<'_>>,
    state: &mut SetupUi,
) -> Option<Action> {
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::hover());
    let title_width = draw_label(
        ui,
        "title",
        row.left_center(),
        model::TITLE,
        22.0,
        true,
        INK,
    );
    let button_widths: Vec<_> = screen
        .buttons
        .iter()
        .map(|button| {
            (text_width(ui.painter(), button.action.label(), 14.0, true) + 28.0).max(78.0)
        })
        .collect();
    let buttons_width =
        button_widths.iter().sum::<f32>() + 8.0 * screen.buttons.len().saturating_sub(1) as f32;
    let mut x = row.right() - buttons_width;
    if let Some(tracker) = tracker {
        let left = row.left() + title_width + 24.0;
        let max_x = x - 12.0;
        if max_x > left {
            draw_host(
                ui,
                Rect::from_min_max(pos2(left, row.top()), pos2(max_x, row.bottom())),
                tracker,
            );
        }
    }

    let entry = (
        screen.focus,
        screen.buttons.first().map(|button| button.action),
    );
    if state.button_entry != Some(entry) {
        let default_id = screen
            .focus
            .map(|action| ui.scope_id().with(action.label()));
        ui.memory_mut(|memory| {
            if let Some(id) = default_id {
                memory.request_focus(id);
            } else if let Some(id) = memory.focused() {
                memory.surrender_focus(id);
            }
        });
        state.button_entry = Some(entry);
    }

    let mut clicked = None;
    for (button, width) in screen.buttons.iter().zip(button_widths) {
        let rect = Rect::from_min_size(pos2(x, row.center().y - 17.0), vec2(width, 34.0));
        if render::pill(ui, rect, button.action.label(), true, button.filled) {
            clicked = Some(button.action);
        }
        x += width + 8.0;
    }
    clicked
}

#[cfg(windows)]
fn draw_host(ui: &egui::Ui, rect: Rect, tracker: HostHeader<'_>) {
    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    let center = rect.center().y;
    render::draw_tracker_scaled(
        &painter,
        pos2(rect.left(), center - 12.0),
        INK,
        BG,
        2.0 / 3.0,
    );
    let x = rect.left() + 40.0;
    let name_y = if tracker.serial.is_some() {
        center - 8.0
    } else {
        center
    };
    let star = painter.text(
        pos2(x, name_y),
        Align2::LEFT_CENTER,
        "★",
        font(14.0, true),
        INK,
    );
    painter.text(
        pos2(star.right() + 4.0, name_y),
        Align2::LEFT_CENTER,
        tracker.name,
        font(14.0, true),
        INK,
    );
    let mut name = tracker.name.to_owned();
    if let Some((prefix, tail)) = tracker.serial {
        let mut job = egui::text::LayoutJob::default();
        job.append(prefix, 0.0, text_format(13.0, false, INK_2, 16.0));
        job.append(tail, 0.0, text_format(13.0, true, INK, 16.0));
        let galley = painter.layout_job(job);
        painter.galley(pos2(x, center + 1.0), galley, INK);
        name.push(' ');
        name.push_str(prefix);
        name.push_str(tail);
    }
    accessible_label(ui, "selected_tracker", rect, &name);
}

fn short_tracker_name(name: &str, notice_tail: Option<&str>) -> String {
    let mut name = name.strip_prefix("VIVE Ultimate Tracker").map_or_else(
        || name.to_owned(),
        |number| format!("トラッカー{}", number.trim()),
    );
    if let Some(tail) = notice_tail {
        name.push_str("（…");
        name.push_str(tail);
        name.push('）');
    }
    name
}

#[cfg(windows)]
fn steps(ui: &mut egui::Ui, steps: [StepState; 6]) {
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::hover());
    let p = ui.painter();
    let widths = std::array::from_fn::<_, 6, _>(|index| {
        32.0 + text_width(p, model::STEPS[index], 14.0, step_emphasized(steps[index]))
    });
    let connector = ((row.width() - widths.iter().sum::<f32>()) / 5.0 - 24.0).max(16.0);
    let center_y = row.center().y;
    let mut x = row.left();
    for (index, step) in steps.into_iter().enumerate() {
        let center = pos2(x + 12.0, center_y);
        let (fill, verb) = match step {
            StepState::Upcoming => (None, "これから"),
            StepState::Current => (Some(WAIT), "進行中"),
            StepState::Done => (Some(OK), "完了"),
            StepState::Stopped => (Some(FAULT), "中断"),
        };
        if let Some(fill) = fill {
            p.circle_filled(center, 12.0, fill);
        } else {
            p.circle_stroke(center, 11.25, Stroke::new(1.5, IDLE));
        }
        let number = index + 1;
        if step == StepState::Done {
            let points = vec![
                center + vec2(-5.28, 0.48),
                center + vec2(-1.44, 4.32),
                center + vec2(5.76, -3.36),
            ];
            p.circle_filled(points[1], 1.2, ON_STATE);
            round_line(p, points, 2.4, ON_STATE);
        } else {
            p.text(
                center,
                Align2::CENTER_CENTER,
                number.to_string(),
                font(13.0, true),
                if fill.is_some() { ON_STATE } else { INK_2 },
            );
        }
        let text = model::STEPS[index];
        let emphasized = step_emphasized(step);
        p.text(
            pos2(x + 32.0, center_y),
            Align2::LEFT_CENTER,
            text,
            font(14.0, emphasized),
            if emphasized { INK } else { INK_2 },
        );
        let bounds = Rect::from_min_size(pos2(x, row.top()), vec2(widths[index], row.height()));
        accessible_label(
            ui,
            ("step", index),
            bounds,
            &format!("{number} {text} {verb}"),
        );
        x += widths[index];
        if index + 1 < widths.len() {
            p.line_segment(
                [
                    pos2(x + 12.0, center_y),
                    pos2(x + 12.0 + connector, center_y),
                ],
                Stroke::new(1.0, LINE),
            );
            x += 24.0 + connector;
        }
    }
}

#[cfg(windows)]
fn step_emphasized(step: StepState) -> bool {
    matches!(step, StepState::Current | StepState::Stopped)
}

#[cfg(windows)]
fn stage_panel(
    ui: &mut egui::Ui,
    view: &SetupView,
    screen: &Screen,
    state: &mut SetupUi,
    animations: bool,
    reach_angles: ReachAngles,
) {
    let size = ui.available_size().max(Vec2::ZERO);
    let (panel, _) = ui.allocate_exact_size(size, Sense::hover());
    ui.painter().rect_filled(panel, 8, PANEL);
    let inner = panel.shrink2(vec2(32.0, 28.0));
    if !inner.is_positive() {
        return;
    }
    let edge = inner.height().min(inner.width() * 0.48);
    let square = Rect::from_min_size(pos2(inner.right() - edge, inner.top()), Vec2::splat(edge));
    let left_width = (inner.width() - edge - 40.0).max(1.0);
    let left = Rect::from_min_size(inner.min, vec2(left_width, inner.height()));
    let instruction_bottom = instructions(ui, left, view.step, screen, animations);

    if let Some(room) = screen.room {
        // A tracking-loss hint can wrap below an intro's three-line heading.
        // Keep the existing room size when it fits, then reserve the measured text.
        let reserved = 216.0_f32.max(instruction_bottom - left.top() + 16.0);
        let holding = screen.lost
            && matches!(
                view.stage,
                openut_runtime::setup::Stage::LowScan | openut_runtime::setup::Stage::HighScan
            );
        let aspect = if holding {
            art::RECOVERY_ASPECT
        } else {
            art::ROOM_ASPECT
        };
        let height = (inner.height() - reserved)
            .clamp(0.0, 240.0)
            .min(left.width() / aspect);
        let rect = Rect::from_min_size(
            pos2(left.left(), left.bottom() - height),
            vec2(height * aspect, height),
        );
        if height > 0.0 {
            if holding {
                art::paint_recovery(ui, rect, view, animations);
            } else {
                art::paint_room(ui, rect, room, view, animations);
            }
        }
    }
    state
        .art
        .paint_right(ui, square, screen.picture, view, reach_angles, animations);
    if screen.picture == Picture::Result
        && let Some(result) = view.result
    {
        let label = format!("スキャンの結果：{}", model::quality_label(result.overall));
        accessible_label(ui, "scan_result", square, &label);
    }
}

#[cfg(windows)]
fn instructions(ui: &egui::Ui, rect: Rect, step: u8, screen: &Screen, animations: bool) -> f32 {
    let p = ui.painter();
    let mut x = rect.left();
    if screen.mark != Mark::None {
        paint_mark(
            ui,
            pos2(x + 15.0, rect.top() + 21.0),
            screen.mark,
            30.0,
            animations,
        );
        x += 44.0;
    }
    let width = (rect.right() - x).max(1.0);
    let heading = wrapped(p, &screen.heading, width, 30.0, true, INK, 42.0);
    let at = pos2(x, rect.top());
    let heading_bottom = at.y + heading.size().y;
    show_galley(ui, "instruction", at, heading, INK, &screen.heading);
    let mut bottom = heading_bottom;
    if let Some(detail) = screen.detail {
        let (gap, size, line, color) = if step == 1 && screen.picture == Picture::Identify {
            (12.0, 16.0, 22.0, INK)
        } else {
            (10.0, 22.0, 30.0, INK_2)
        };
        let at = pos2(x, bottom + gap);
        let detail_galley = wrapped(p, detail, width, size, false, color, line);
        bottom = at.y + detail_galley.size().y;
        show_galley(ui, "detail", at, detail_galley, color, detail);
    }
    if let Some(hint) = screen.hint {
        let at = pos2(rect.left(), bottom + 24.0);
        let galley = wrapped(
            p,
            hint,
            (rect.width() - 62.0).max(1.0),
            22.0,
            true,
            INK,
            30.0,
        );
        let bounds = Rect::from_min_size(at, galley.size() + vec2(62.0, 20.0));
        bottom = bounds.bottom();
        p.rect_filled(bounds, 8, PANEL_2);
        render::mark(p, at + vec2(25.0, 25.0), 22.0, &DeviceTone::Waiting, WAIT);
        show_galley(ui, "hint", at + vec2(46.0, 10.0), galley, INK, hint);
    }
    bottom
}

#[cfg(windows)]
fn paint_mark(ui: &egui::Ui, position: Pos2, mark: Mark, size: f32, animate: bool) {
    let painter = ui.painter();
    let (tone, color) = match mark {
        Mark::None => return,
        Mark::Wait => (DeviceTone::Waiting, WAIT),
        Mark::Ok => (DeviceTone::Ok, OK),
        Mark::Fault => (DeviceTone::Fault, FAULT),
        Mark::Busy => {
            let base = if animate {
                std::f32::consts::TAU * ui.input(|input| (input.time % 1.3 / 1.3) as f32)
            } else {
                -std::f32::consts::FRAC_PI_2
            };
            let points = (0..=28)
                .map(|index| position + Vec2::angled(base + index as f32 * 0.14) * (size * 0.37))
                .collect();
            round_line(painter, points, size * 0.1, WAIT);
            return;
        }
    };
    render::mark(painter, position, size, &tone, color);
}

#[cfg(windows)]
fn round_line(painter: &Painter, points: Vec<Pos2>, width: f32, color: Color32) {
    if let (Some(start), Some(end)) = (points.first(), points.last()) {
        painter.circle_filled(*start, width * 0.5, color);
        painter.circle_filled(*end, width * 0.5, color);
    }
    painter.add(Shape::line(points, Stroke::new(width, color)));
}

#[cfg(windows)]
fn font(size: f32, bold: bool) -> FontId {
    let family = if bold {
        fonts::bold_family()
    } else {
        FontFamily::Proportional
    };
    FontId::new(size, family)
}

#[cfg(windows)]
fn text_width(painter: &Painter, text: &str, size: f32, bold: bool) -> f32 {
    painter
        .layout_no_wrap(text.to_owned(), font(size, bold), INK)
        .size()
        .x
}

#[cfg(windows)]
fn text_format(size: f32, bold: bool, color: Color32, line: f32) -> egui::TextFormat {
    egui::TextFormat {
        font_id: font(size, bold),
        line_height: Some(line),
        color,
        ..Default::default()
    }
}

#[cfg(windows)]
fn wrapped(
    painter: &Painter,
    text: &str,
    width: f32,
    size: f32,
    bold: bool,
    color: Color32,
    line: f32,
) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::default();
    let wrapped = wrap_phrases(text, width, |candidate| {
        text_width(painter, candidate, size, bold)
    });
    job.append(&wrapped, 0.0, text_format(size, bold, color, line));
    painter.layout_job(job)
}

#[cfg(windows)]
fn show_galley(
    ui: &egui::Ui,
    id: &'static str,
    at: Pos2,
    galley: std::sync::Arc<egui::Galley>,
    color: Color32,
    unwrapped: &str,
) {
    let rect = Rect::from_min_size(at, galley.size());
    ui.painter().galley(at, galley, color);
    accessible_label(ui, id, rect, &unwrapped.replace('|', ""));
}

#[cfg(windows)]
fn draw_label(
    ui: &egui::Ui,
    id: &'static str,
    at: Pos2,
    text: &str,
    size: f32,
    bold: bool,
    color: Color32,
) -> f32 {
    let rect = ui
        .painter()
        .text(at, Align2::LEFT_CENTER, text, font(size, bold), color);
    accessible_label(ui, id, rect, text);
    rect.width()
}

#[cfg(windows)]
fn accessible_label(ui: &egui::Ui, id: impl egui::AsIdSalt, rect: Rect, label: &str) {
    ui.interact(rect, ui.scope_id().with(id), Sense::hover())
        .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, label));
}

fn wrap_phrases(text: &str, width: f32, measure: impl Fn(&str) -> f32) -> String {
    let mut rows = Vec::new();
    for sentence in text.split('\n') {
        let mut row = String::new();
        for phrase in sentence.split('|') {
            let start = row.len();
            row.push_str(phrase);
            if measure(&row) <= width {
                continue;
            }
            row.truncate(start);
            if measure(phrase) <= width {
                if !row.is_empty() {
                    rows.push(std::mem::take(&mut row));
                }
                row.push_str(phrase);
            } else {
                for (index, character) in phrase.char_indices() {
                    let start = row.len();
                    row.push(character);
                    if start > 0 && measure(&row) > width {
                        row.truncate(start);
                        let cut = line_carry(&row, &phrase[index..], width, &measure);
                        let carry = row.split_off(cut);
                        rows.push(std::mem::replace(&mut row, carry));
                        row.push(character);
                    }
                }
            }
        }
        rows.push(row);
    }
    rows.join("\n")
}

fn line_carry(row: &str, next: &str, width: f32, measure: &impl Fn(&str) -> f32) -> usize {
    const NO_START: &str = "、。，．）」』ー…ぁぃぅぇぉっゃゅょゎァィゥェォッャュョヮ";
    let serial_char = |c: char| c.is_ascii_alphanumeric() || c == '-';
    let run_start = row.trim_end_matches(serial_char).len();
    let run_end = next.len() - next.trim_start_matches(serial_char).len();
    let mut cut = row.len();
    if (1..row.len()).contains(&run_start)
        && run_end > 0
        && measure(&format!("{}{}", &row[run_start..], &next[..run_end])) <= width
    {
        cut = run_start;
    }
    while row[cut..]
        .chars()
        .chain(next.chars())
        .next()
        .is_some_and(|character| NO_START.contains(character))
    {
        let Some((index, _)) = row[..cut].char_indices().next_back() else {
            break;
        };
        if index == 0 {
            break;
        }
        cut = index;
    }
    let first = next.chars().next().unwrap_or_default();
    if measure(&format!("{}{first}", &row[cut..])) <= width {
        cut
    } else {
        row.len()
    }
}

#[cfg(test)]
mod tests {
    use super::{logical_zoom, short_tracker_name, wrap_phrases};

    #[test]
    fn setup_guidance_uses_only_the_separately_sanitized_notice_tail() {
        assert_eq!(
            short_tracker_name("VIVE Ultimate Tracker 2", Some("0002")),
            "トラッカー2（…0002）"
        );
        assert_eq!(
            short_tracker_name("VIVE Ultimate Tracker 2", None),
            "トラッカー2"
        );
        assert_eq!(
            short_tracker_name("VIVE Ultimate Tracker", None),
            "トラッカー"
        );
    }

    #[test]
    fn setup_zoom_obeys_the_available_viewport_and_range() {
        assert_eq!(logical_zoom(1_000.0, 600.0), 1.0);
        assert_eq!(logical_zoom(1_120.0, 640.0), 1.0);
        assert_eq!(logical_zoom(2_240.0, 960.0), 1.5);
        assert_eq!(logical_zoom(2_560.0, 1_440.0), 1.75);
    }

    #[test]
    fn measured_wrapping_uses_phrase_breaks_and_keeps_a_short_serial_together() {
        let width = |s: &str| s.chars().count() as f32;
        assert_eq!(
            wrap_phrases("胸の高さで、|カメラを|向けてください", 9.0, width),
            "胸の高さで、\nカメラを\n向けてください"
        );
        assert_eq!(
            wrap_phrases("故障しました、ABCDの", 9.0, width),
            "故障しました、\nABCDの"
        );
        assert_eq!(wrap_phrases("日本語、です", 3.0, width), "日本\n語、で\nす");
    }

    #[cfg(windows)]
    #[test]
    fn keyboard_actions_follow_the_setup_stage() {
        use eframe::egui::{self, Key, Pos2, Rect, vec2};
        use openut_runtime::setup::{Saving, Setup, SetupConfig, SetupView, Stage};

        use super::{Action, SetupUi, draw};

        let mut view = Setup::new(SetupConfig::default()).view();
        let ctx = egui::Context::default();
        let mut state = SetupUi::default();
        let mut send_key = |view: &SetupView, key| {
            let mut action = None;
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1_000.0, 600.0))),
                    events: [true, false]
                        .into_iter()
                        .map(|pressed| egui::Event::Key {
                            key,
                            physical_key: None,
                            pressed,
                            repeat: false,
                            modifiers: egui::Modifiers::NONE,
                        })
                        .collect(),
                    ..Default::default()
                },
                |ui| {
                    action = draw(
                        ui,
                        view,
                        None,
                        &mut state,
                        false,
                        SetupConfig::default().scan.reach_angles(),
                        None,
                    )
                    .or(action);
                },
            );
            // This input test does not upload the font atlas to a renderer.
            output.textures_delta.clear();
            action
        };

        view.stage = Stage::Identify;
        view.step = 1;
        view.can_cancel = true;
        assert_eq!(send_key(&view, Key::Enter), None);
        assert!(ctx.memory(|memory| memory.focused().is_none()));
        assert_eq!(send_key(&view, Key::Escape), Some(Action::Cancel));

        view.stage = Stage::Center;
        view.step = 3;
        assert_eq!(send_key(&view, Key::Escape), None);

        view.stage = Stage::Saving;
        view.step = 6;
        view.saving = Some(Saving::Saving);
        view.can_cancel = false;
        assert_eq!(send_key(&view, Key::Escape), None);

        view.stage = Stage::Done;
        view.saving = Some(Saving::Saved);
        assert_eq!(send_key(&view, Key::Escape), Some(Action::Close));
    }
}
