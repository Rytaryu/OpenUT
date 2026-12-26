use eframe::egui::epaint::text::ByteRangeExt;
use eframe::egui::text::LayoutJob;
use eframe::egui::{
    self, Align2, Color32, FontId, Margin, Painter, Pos2, Rect, RichText, Sense, Shape, Stroke,
    StrokeKind, Vec2, pos2, vec2,
};
use openut::language::Language;
use openut::text::{common, main_window};
use openut_core::state::Connection;

use openut_runtime::pairing::PairingAction;

use openut_runtime::power::{PowerAction, PowerView};

use crate::ui::pairing::RowControl as UnpairControl;
use crate::ui::style;
use crate::ui::view::{ActionText, DeviceTone, DeviceView, WindowView, overall_name};

use super::fonts;

#[cfg(test)]
mod tests;

pub(super) mod pairing;

pub(super) mod power;
pub(super) mod release;
pub(super) mod settings;
pub(super) use settings::settings;
mod unpair;

const BG: Color32 = Color32::from_rgb(0x14, 0x18, 0x21);
const PANEL: Color32 = Color32::from_rgb(0x1c, 0x21, 0x2b);
const PANEL_2: Color32 = Color32::from_rgb(0x26, 0x2c, 0x38);
const LINE: Color32 = Color32::from_rgb(0x2f, 0x36, 0x44);
const INK: Color32 = color(style::INK);
const INK_2: Color32 = color(style::INK_2);
const MUTED: Color32 = color(style::MUTED);
const IDLE: Color32 = color(style::IDLE);
const DARK_BODY: Color32 = Color32::from_rgb(0x25, 0x2b, 0x36);
const ON_STATE: Color32 = Color32::from_rgb(0x10, 0x13, 0x1a);
const FAULT: Color32 = color(style::FAULT);

pub(super) enum Action {
    Folder,
    Settings,

    Pairing(PairingAction),

    Setup,

    Power(PowerAction),
}

pub(super) struct PairingControls<'a> {
    pub(super) open_available: bool,
    pub(super) unpair_controls: &'a [UnpairControl],
}

pub(super) struct PowerControls<'a> {
    pub(super) view: &'a PowerView,
    pub(super) row_actions: &'a [Option<PowerAction>],
}

pub(super) fn visuals() -> egui::Visuals {
    let mut visuals = egui::Visuals {
        panel_fill: BG,
        window_fill: BG,
        override_text_color: Some(INK),
        ..egui::Visuals::dark()
    };
    visuals.widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, IDLE);
    visuals.widgets.hovered.weak_bg_fill = PANEL_2;
    visuals.widgets.active.weak_bg_fill = PANEL_2;
    visuals
}

pub(super) fn draw(
    ui: &mut egui::Ui,
    view: &WindowView<'_>,
    watch_error: Option<&str>,
    operation_error: Option<&str>,
    pairing: Option<PairingControls<'_>>,
    setup_mode: bool,
    power: Option<PowerControls<'_>>,
) -> Option<Action> {
    let (pairing_mode, open_available) = (
        pairing.is_some(),
        pairing
            .as_ref()
            .is_some_and(|controls| controls.open_available),
    );

    let power_visible = power.is_some();
    let mut action = None;
    let frame = egui::Frame::NONE
        .fill(BG)
        .inner_margin(Margin::symmetric(20, 16));
    egui::CentralPanel::default().frame(frame).show(ui, |ui| {
        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            if status_panel(ui, view) {
                action = Some(Action::Folder);
            }
            for error in [watch_error, operation_error].into_iter().flatten() {
                ui.add_space(8.0);
                ui.label(RichText::new(error).size(14.0).color(FAULT));
            }
            if !view.notices.is_empty() {
                ui.add_space(4.0);
                for notice in &view.notices {
                    ui.add_space(8.0);
                    notice_row(ui, notice, view.greyed);
                }
            }

            if let Some(controls) = &power {
                let mut first_notice = view.notices.is_empty();
                for (index, device) in view.devices.iter().enumerate() {
                    let row_action = controls.row_actions.get(index).copied().flatten();
                    if let Some(notice) = crate::ui::power::failure_notice(
                        view.language,
                        device,
                        row_action,
                        controls.view,
                    ) {
                        if first_notice {
                            ui.add_space(4.0);
                            first_notice = false;
                        }
                        ui.add_space(8.0);
                        notice_row(ui, &notice, false);
                    }
                }
            }
            let release_cards = ui
                .ctx()
                .data(|data| {
                    data.get_temp::<Vec<crate::ui::release::Card>>(egui::Id::unique(
                        "release-cards",
                    ))
                })
                .unwrap_or_default();
            release::cards(ui, view.language, &release_cards);
            ui.add_space(12.0);
            if let Some(clicked) =
                operations(ui, view.language, pairing_mode, open_available, setup_mode)
            {
                action = Some(clicked);
            }
            let count_height = if view.count.is_some() || power_visible {
                ui.add_space(16.0);
                let (count_box, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 36.0), Sense::hover());
                if let Some(count) = &view.count {
                    label(
                        ui.painter(),
                        count_box.left_center(),
                        count,
                        14.0,
                        false,
                        INK_2,
                    );
                }

                if let Some(controls) = &power
                    && power::all_off(ui, view.language, count_box, controls.view)
                {
                    action = Some(Action::Power(PowerAction::AllOff));
                }
                8.0
            } else {
                16.0
            };
            ui.add_space(count_height);
            if let Some(clicked) = table(
                ui,
                view,
                pairing.as_ref().map(|controls| controls.unpair_controls),
                power.as_ref(),
            ) {
                action = Some(clicked);
            }
        });
    });
    action
}

fn status_panel(ui: &mut egui::Ui, view: &WindowView<'_>) -> bool {
    let width = ui.available_width();
    let button_width = if view.pick_folder { 148.0 } else { 0.0 };
    let message_width = (width - 168.0 - 296.0 - 42.0 - button_width).max(1.0);
    let message = view.line.as_ref().map(|line| {
        (
            wrap(
                ui.painter(),
                &line.headline,
                message_width,
                16.0,
                line.tone.is_some(),
                INK,
            ),
            line.action
                .as_deref()
                .map(|action| wrap(ui.painter(), action, message_width, 14.0, false, INK)),
        )
    });
    let message_height = message.as_ref().map_or(0.0, |(headline, action)| {
        headline.size().y + action.as_ref().map_or(0.0, |action| 4.0 + action.size().y)
    });
    let (rect, _) = ui.allocate_exact_size(
        vec2(width, 96.0_f32.max(message_height + 28.0)),
        Sense::hover(),
    );
    let p = ui.painter();
    p.rect_filled(rect, 8, PANEL);
    let status_end = rect.left() + 168.0;
    let dongle_start = rect.right() - 296.0;
    for x in [status_end, dongle_start] {
        p.vline(x, rect.y_range().shrink(14.0), Stroke::new(1.0, LINE));
    }
    let center = rect.center().y;
    let (tone, overall_color) = style::overall(view.overall);
    let overall_color = color(overall_color);
    mark(
        p,
        pos2(rect.left() + 31.0, center),
        22.0,
        &tone,
        overall_color,
    );
    label(
        p,
        pos2(rect.left() + 52.0, center),
        overall_name(view.language, view.overall),
        22.0,
        true,
        overall_color,
    );

    if let Some((headline, action)) = message {
        let left = status_end + 20.0;
        let top = center - message_height / 2.0;
        let action_top = top + headline.size().y + 4.0;
        p.galley(pos2(left, top), headline, INK);
        if let Some(action) = action {
            p.galley(pos2(left, action_top), action, INK);
        }
    }

    let body = match view.dongle.tone {
        Some(DeviceTone::Ok) if view.greyed => MUTED,
        Some(DeviceTone::Ok) => INK,
        Some(_) => DARK_BODY,
        None => Color32::TRANSPARENT,
    };
    draw_dongle(p, pos2(dongle_start + 20.0, center - 18.0), body);
    for (index, (name, value)) in [
        (main_window::dongle(view.language), view.dongle),
        (main_window::tracker_map(view.language), view.map),
        (main_window::calibration(view.language), view.calibration),
    ]
    .into_iter()
    .enumerate()
    {
        let x = dongle_start + 77.0;
        let y = center - 24.0 + index as f32 * 24.0;
        label(p, pos2(x, y), name, 12.0, false, INK_2);
        let (indicator, text) = style::status_value(value.tone, view.greyed);
        if let Some((tone, indicator)) = indicator {
            mark(p, pos2(x + 130.0, y), 12.0, &tone, color(indicator));
        }
        label(p, pos2(x + 142.0, y), value.text, 14.0, true, color(text));
    }

    if view.pick_folder {
        let button =
            Rect::from_min_size(pos2(dongle_start - 148.0, center - 17.0), vec2(128.0, 34.0));
        pill(
            ui,
            button,
            main_window::choose_folder(view.language),
            true,
            true,
        )
    } else {
        false
    }
}

fn notice_row(ui: &mut egui::Ui, notice: &ActionText, greyed: bool) {
    let width = ui.available_width();
    let text_width = (width - 60.0).max(1.0);
    let p = ui.painter();
    let (tone, indicator, text) = style::notice(notice.tone, greyed);
    let text_color = color(text);
    let headline = wrap(p, &notice.headline, text_width, 14.0, true, text_color);
    let action = notice
        .action
        .as_ref()
        .map(|action| wrap(p, action, text_width, 14.0, false, text_color));
    let inline = action
        .as_ref()
        .is_some_and(|action| headline.size().x + action.size().x + 16.0 <= text_width);
    let height = if inline {
        20.0_f32
            .max(headline.size().y)
            .max(action.as_ref().map_or(0.0, |action| action.size().y))
    } else {
        20.0_f32.max(headline.size().y)
            + action
                .as_ref()
                .map_or(0.0, |action| 20.0_f32.max(action.size().y))
    };
    let (rect, _) = ui.allocate_exact_size(vec2(width, 20.0 + height), Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, 8, PANEL);
    mark(
        p,
        rect.min + vec2(24.0, 20.0),
        16.0,
        &tone,
        color(indicator),
    );
    let left = rect.left() + 44.0;
    let top = rect.top() + 10.0;
    let headline_size = headline.size();
    p.galley(pos2(left, top), headline, text_color);
    if let Some(action) = action {
        let position = if inline {
            pos2(left + headline_size.x + 16.0, top)
        } else {
            pos2(left, top + 20.0_f32.max(headline_size.y))
        };
        p.galley(position, action, text_color);
    }
}

fn operations(
    ui: &mut egui::Ui,
    language: Language,
    pairing_mode: bool,
    open_available: bool,
    setup_mode: bool,
) -> Option<Action> {
    let width = ui.available_width();
    let (row, _) = ui.allocate_exact_size(vec2(width, 52.0), Sense::hover());
    let card_width = (width - 76.0) / 2.0;
    let mut clicked = None;
    let mut visible_column = 0;
    for (i, (description, button)) in [
        (
            common::pairing(language),
            main_window::new_pairing(language),
        ),
        (
            main_window::setup(language),
            main_window::start_setup(language),
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let visible = if i == 0 { pairing_mode } else { setup_mode };
        if !visible {
            continue;
        }
        let min = row.min + vec2(visible_column as f32 * (card_width + 12.0), 0.0);
        visible_column += 1;
        let card = Rect::from_min_size(min, vec2(card_width, 52.0));
        ui.painter().rect_filled(card, 8, PANEL);
        label(
            ui.painter(),
            card.left_center() + vec2(20.0, 0.0),
            description,
            14.0,
            false,
            INK,
        );
        let bounds = Rect::from_min_size(
            pos2(card.right() - 141.0, card.top() + 9.0),
            vec2(132.0, 34.0),
        );
        let (visible, enabled) = if i == 0 {
            (pairing_mode, open_available)
        } else {
            (setup_mode, setup_mode)
        };
        if visible && pill(ui, bounds, button, enabled, false) {
            clicked = Some(i);
        }
    }

    if let Some(index) = clicked {
        return Some(if index == 0 {
            Action::Pairing(PairingAction::Open)
        } else {
            Action::Setup
        });
    }
    let settings = Rect::from_min_size(row.right_top() - vec2(52.0, 0.0), vec2(52.0, 52.0));
    let name = common::settings(language);
    let response = hover_text(
        ui.interact(settings, ui.scope_id().with("settings"), Sense::click()),
        name,
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
    let color = if response.hovered() { INK } else { INK_2 };
    ui.painter().rect_filled(
        settings,
        8,
        if response.hovered() { PANEL_2 } else { PANEL },
    );
    let center = settings.center();
    let points = (0..8)
        .flat_map(|index| {
            let angle = 45.0 * index as f32;
            [(6.3, -17.0), (8.8, -10.0), (8.8, 10.0), (6.3, 17.0)].map(|(radius, offset)| {
                let radians = (angle + offset).to_radians();
                center + Vec2::angled(radians) * radius
            })
        })
        .collect();
    ui.painter()
        .add(Shape::closed_line(points, Stroke::new(1.6, color)));
    ui.painter()
        .circle_stroke(center, 2.8, Stroke::new(1.6, color));
    focus_ring(ui.painter(), settings, response.has_focus());
    response.clicked().then_some(Action::Settings)
}

pub(in crate::ui) fn pill(
    ui: &mut egui::Ui,
    rect: Rect,
    text: &str,
    enabled: bool,
    filled: bool,
) -> bool {
    let response = ui.interact(
        rect,
        ui.scope_id().with(text),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, text));
    let background = if filled {
        INK
    } else if response.hovered() && enabled {
        PANEL_2
    } else {
        PANEL
    };
    let border = if enabled { IDLE } else { LINE };
    let ink = if !enabled {
        MUTED
    } else if filled {
        ON_STATE
    } else {
        INK
    };
    let p = ui.painter();
    p.rect(
        rect,
        6,
        background,
        Stroke::new(1.0, border),
        StrokeKind::Inside,
    );
    p.text(
        rect.center(),
        Align2::CENTER_CENTER,
        text,
        font(14.0, true),
        ink,
    );
    focus_ring(p, rect, response.has_focus());
    enabled && response.clicked()
}

fn table(
    ui: &mut egui::Ui,
    view: &WindowView<'_>,
    pairing_controls: Option<&[UnpairControl]>,
    power: Option<&PowerControls<'_>>,
) -> Option<Action> {
    let has_actions = view.integrated;
    let frame = egui::Frame::NONE
        .fill(PANEL)
        .corner_radius(8)
        .inner_margin(Margin::symmetric(16, 0));
    frame
        .show(ui, |ui| {
            let width = ui.available_width();
            let name_width = width - 416.0 - if has_actions { 96.0 } else { 0.0 };
            let (heading, _) = ui.allocate_exact_size(vec2(width, 36.0), Sense::hover());
            for (x, text) in [
                (0.0, main_window::column_tracker(view.language)),
                (name_width, main_window::column_state(view.language)),
                (
                    name_width + 128.0,
                    main_window::column_battery(view.language),
                ),
                (
                    name_width + 248.0,
                    main_window::column_firmware(view.language),
                ),
            ] {
                label(
                    ui.painter(),
                    heading.left_center() + vec2(x, 0.0),
                    text,
                    13.0,
                    false,
                    INK_2,
                );
            }
            if has_actions {
                label(
                    ui.painter(),
                    heading.left_center() + vec2(name_width + 416.0, 0.0),
                    main_window::column_action(view.language),
                    13.0,
                    false,
                    INK_2,
                );
            }
            if view.devices.is_empty() {
                let (row, _) = ui.allocate_exact_size(vec2(width, 60.0), Sense::hover());
                divider(ui.painter(), row);
                draw_tracker(
                    ui.painter(),
                    row.left_center() - vec2(0.0, 18.0),
                    DARK_BODY,
                    IDLE,
                );
            }

            let mut action = None;
            for (row_index, device) in view.devices.iter().enumerate() {
                let row = ui
                    .push_id(row_index, |ui| {
                        tracker_row(ui, device, view.greyed, width, name_width)
                    })
                    .inner;

                if let Some(controls) = power {
                    let row_action = controls.row_actions.get(row_index).copied().flatten();
                    if power::row(
                        ui,
                        view.language,
                        row,
                        row_index,
                        device.connection,
                        row_action,
                        controls.view,
                    ) && let Some(row_action) = row_action
                    {
                        action = Some(Action::Power(row_action));
                    }
                }

                match pairing_controls.and_then(|controls| controls.get(row_index)) {
                    Some(UnpairControl::Ready(
                        unpair @ PairingAction::Unpair { slot, rev, .. },
                    )) => {
                        if unpair::row(ui, view.language, row, (row_index, slot.index(), rev.0)) {
                            action = Some(Action::Pairing(unpair.clone()));
                        }
                    }
                    Some(UnpairControl::Busy) => unpair::busy(
                        ui,
                        view.language,
                        unpair::row_bounds(row),
                        20.0,
                        ("row", row_index),
                    ),
                    _ => {}
                }
            }

            action
        })
        .inner
}

fn tracker_row(
    ui: &mut egui::Ui,
    entry: &DeviceView<'_>,
    greyed: bool,
    width: f32,
    name_width: f32,
) -> Rect {
    let connected = entry.connection != Connection::Disconnected;
    let name_ink = if greyed || (!connected && entry.tone != DeviceTone::Standby) {
        INK_2
    } else {
        INK
    };
    let (prefix, suffix) = entry.serial.unwrap_or(("—", ""));
    let serial_text = format!("{prefix}{suffix}");
    let serial_width = (name_width - 59.0).max(1.0);
    let p = ui.painter();
    let ranges = crate::ui::text::tail_ranges(&serial_text, serial_width, |range| {
        p.layout_job(serial_range_job(
            &serial_text,
            prefix.len(),
            range,
            name_ink,
        ))
        .size()
        .x
    });
    let mut serial = LayoutJob::default();
    for (index, range) in ranges.into_iter().enumerate() {
        if index > 0 {
            serial.append(
                "\n",
                0.0,
                egui::TextFormat {
                    font_id: font(13.0, false),
                    line_height: Some(18.0),
                    ..Default::default()
                },
            );
        }
        let part = serial_range_job(&serial_text, prefix.len(), range, name_ink);
        for section in part.sections {
            serial.append(section.byte_range.slice(&part.text), 0.0, section.format);
        }
    }
    let serial = p.layout_job(serial);
    let firmware =
        crate::ui::text::firmware_lines(entry.firmware.unwrap_or("—"), 152.0, |candidate| {
            p.layout_no_wrap(candidate.to_owned(), font(14.0, false), name_ink)
                .size()
                .x
        });
    let mut firmware_job = LayoutJob::default();
    firmware_job.append(
        &firmware,
        0.0,
        egui::TextFormat {
            font_id: font(14.0, false),
            color: name_ink,
            line_height: Some(20.0),
            ..Default::default()
        },
    );
    let firmware = p.layout_job(firmware_job);
    let content_height = (22.0 + serial.size().y).max(firmware.size().y).max(32.0);
    let height = 60.0_f32.max(20.0 + content_height);
    let advice_ink = if greyed { MUTED } else { INK };
    let advice_width = (name_width + 341.0).max(1.0);
    let advice = entry
        .row_advice
        .as_ref()
        .map(|advice| RowAdviceLayout::new(p, advice, (advice_width - 24.0).max(1.0), advice_ink));
    let advice_height = advice.as_ref().map_or(0.0, |advice| 14.0 + advice.height);
    let (allocated, _) =
        ui.allocate_exact_size(vec2(width, height + advice_height), Sense::hover());
    // Keep action buttons aligned with the original row, above its guidance.
    let row = Rect::from_min_size(allocated.min, vec2(width, height));
    let p = ui.painter();
    divider(p, row);
    let body = if !connected {
        DARK_BODY
    } else if greyed {
        MUTED
    } else {
        INK
    };
    draw_tracker(
        p,
        row.left_center() - vec2(0.0, 18.0),
        body,
        if connected { PANEL } else { IDLE },
    );
    let name_top = row.center().y - (22.0 + serial.size().y) / 2.0;
    let left = row.left() + 59.0;
    let x = if entry.host {
        label(p, pos2(left, name_top + 11.0), "★", 14.0, false, name_ink);
        left + 18.0
    } else {
        left
    };
    label(
        p,
        pos2(x, name_top + 11.0),
        &entry.name,
        16.0,
        true,
        name_ink,
    );
    let serial_at = pos2(left, name_top + 22.0);
    ui.interact(
        Rect::from_min_size(serial_at, serial.size()),
        ui.scope_id().with("tracker-serial"),
        Sense::hover(),
    )
    .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, serial.text()));
    p.galley(serial_at, serial, name_ink);

    let x = row.left() + name_width;
    let y = row.center().y;
    let tone = if greyed {
        MUTED
    } else {
        tone_color(&entry.tone)
    };
    mark(p, pos2(x + 6.0, y), 12.0, &entry.tone, tone);
    let text_color = if !greyed && entry.tone == DeviceTone::Standby {
        INK
    } else if !greyed && entry.tone == DeviceTone::Disconnected {
        INK_2
    } else {
        tone
    };
    label(p, pos2(x + 20.0, y), entry.status, 14.0, true, text_color);
    if connected {
        let origin = pos2(x + 128.0, y - 7.0);
        battery(p, origin, entry.battery, name_ink);
        let value = entry
            .battery
            .map_or_else(|| "—".to_owned(), |b| format!("{}%", b.percent));
        label(p, origin + vec2(32.0, 7.0), &value, 14.0, false, name_ink);
        if entry.connection == Connection::Usb && entry.tone != DeviceTone::Ok {
            usb(p, origin + vec2(78.0, 0.0), name_ink);
        }
    }
    let fw_y = y - firmware.size().y / 2.0;
    p.galley(pos2(x + 248.0, fw_y), firmware, name_ink);
    if let Some(advice) = advice {
        let band = Rect::from_min_size(
            pos2(row.left() + 59.0, row.bottom() - 10.0 + 6.0),
            vec2(advice_width, advice.height + 8.0),
        );
        p.rect_filled(band, 6, PANEL_2);
        advice.paint(p, band.min + vec2(12.0, 4.0), advice_ink);
    }
    row
}

struct RowAdviceLayout {
    headline: Option<std::sync::Arc<egui::Galley>>,
    action: Option<std::sync::Arc<egui::Galley>>,
    inline: bool,
    height: f32,
}

impl RowAdviceLayout {
    fn new(p: &Painter, advice: &ActionText, width: f32, color: Color32) -> Self {
        let layout = |text: &str, bold| {
            let mut job = (*wrap(p, text, width, 14.0, bold, color).job).clone();
            for section in &mut job.sections {
                section.format.line_height = Some(20.0);
            }
            p.layout_job(job)
        };
        let headline = (!advice.headline.is_empty()).then(|| layout(&advice.headline, true));
        let action = advice.action.as_ref().map(|text| layout(text, false));
        let inline = match (&headline, &action) {
            (Some(headline), Some(action)) => {
                headline.rows.len() == 1
                    && action.rows.len() == 1
                    && headline.size().x + action.size().x + 16.0 <= width
            }
            _ => true,
        };
        let headline_height = headline.as_ref().map_or(0.0, |text| text.size().y);
        let action_height = action.as_ref().map_or(0.0, |text| text.size().y);
        let height = if inline {
            headline_height.max(action_height).max(20.0)
        } else {
            headline_height + action_height
        };
        Self {
            headline,
            action,
            inline,
            height,
        }
    }

    fn paint(self, p: &Painter, at: Pos2, color: Color32) {
        let mut action_at = at;
        if let Some(headline) = self.headline {
            if self.inline {
                action_at.x += headline.size().x + 16.0;
            } else {
                action_at.y += headline.size().y;
            }
            p.galley(at, headline, color);
        }
        if let Some(action) = self.action {
            p.galley(action_at, action, color);
        }
    }
}

fn divider(p: &Painter, rect: Rect) {
    p.hline(rect.x_range(), rect.top(), Stroke::new(1.0, LINE));
}

fn font(size: f32, bold: bool) -> FontId {
    if bold {
        FontId::new(size, fonts::bold_family())
    } else {
        FontId::proportional(size)
    }
}

fn label(p: &Painter, at: Pos2, text: &str, size: f32, bold: bool, color: Color32) {
    p.text(at, Align2::LEFT_CENTER, text, font(size, bold), color);
}

fn serial_range_job(
    text: &str,
    suffix_start: usize,
    range: std::ops::Range<usize>,
    suffix_ink: Color32,
) -> LayoutJob {
    let mut job = LayoutJob::default();
    for (part, bold, ink) in [
        (
            range.start..range.end.min(suffix_start).max(range.start),
            false,
            INK_2,
        ),
        (
            range.start.max(suffix_start).min(range.end)..range.end,
            true,
            suffix_ink,
        ),
    ] {
        if !part.is_empty() {
            job.append(
                &text[part],
                0.0,
                egui::TextFormat {
                    font_id: font(13.0, bold),
                    color: ink,
                    line_height: Some(18.0),
                    ..Default::default()
                },
            );
        }
    }
    job
}

fn tooltip_frame() -> egui::Frame {
    egui::Frame::NONE
        .fill(PANEL_2)
        .stroke(Stroke::new(1.0, LINE))
        .corner_radius(6)
        .inner_margin(Margin::symmetric(8, 5))
}

pub(in crate::ui::desktop) fn hover_text(response: egui::Response, text: &str) -> egui::Response {
    let mut tooltip = egui::Tooltip::for_enabled(&response);
    tooltip.popup = tooltip.popup.frame(tooltip_frame());
    tooltip.show(|ui| {
        ui.set_max_width(ui.spacing().tooltip_width);
        ui.label(
            RichText::new(text)
                .font(font(13.0, false))
                .line_height(Some(18.0))
                .color(INK),
        );
    });
    response
}

fn wrap(
    p: &Painter,
    text: &str,
    width: f32,
    size: f32,
    bold: bool,
    color: Color32,
) -> std::sync::Arc<egui::Galley> {
    let font = font(size, bold);
    let wrapped = crate::ui::text::wrap_phrases(text, width, |candidate| {
        p.layout_no_wrap(candidate.to_owned(), font.clone(), color)
            .size()
            .x
    });
    p.layout_no_wrap(wrapped, font, color)
}

fn tone_color(tone: &DeviceTone) -> Color32 {
    color(style::indicator(*tone))
}

const fn color([red, green, blue]: [u8; 3]) -> Color32 {
    Color32::from_rgb(red, green, blue)
}

fn focus_ring(p: &Painter, rect: Rect, focused: bool) {
    if focused {
        p.rect_stroke(
            rect.expand(2.0),
            7,
            Stroke::new(2.0, INK),
            StrokeKind::Outside,
        );
    }
}

pub(in crate::ui) fn mark(p: &Painter, center: Pos2, size: f32, kind: &DeviceTone, color: Color32) {
    let radius = size * 0.42;
    match kind {
        DeviceTone::Ok => {
            p.circle_filled(center, radius, color);
        }
        DeviceTone::Standby => {
            p.circle_filled(center, radius, color);
            p.circle_filled(center + vec2(size * 0.20, -size * 0.16), size * 0.33, PANEL);
        }
        DeviceTone::Waiting | DeviceTone::Disconnected => {
            p.circle_stroke(center, radius - 0.75, Stroke::new(1.5, color));
            if *kind == DeviceTone::Waiting {
                let points = (0..=12)
                    .map(|i| {
                        center
                            + Vec2::angled(
                                std::f32::consts::FRAC_PI_2
                                    + i as f32 * std::f32::consts::PI / 12.0,
                            ) * radius
                    })
                    .collect();
                p.add(Shape::convex_polygon(points, color, Stroke::NONE));
            }
        }
        DeviceTone::Fault => {
            p.add(Shape::convex_polygon(
                vec![
                    center + vec2(0.0, -radius),
                    center + vec2(radius, radius),
                    center + vec2(-radius, radius),
                ],
                color,
                Stroke::new(0.8, color),
            ));
            let bar = Rect::from_min_size(
                center + vec2(-size * 0.055, -size * 0.14),
                vec2(size * 0.11, size * 0.26),
            );
            p.rect_filled(bar, 1, ON_STATE);
            p.circle_filled(center + vec2(0.0, size * 0.25), size * 0.065, ON_STATE);
        }
    }
}

fn draw_tracker(p: &Painter, origin: Pos2, fill: Color32, detail: Color32) {
    draw_tracker_scaled(p, origin, fill, detail, 1.0);
}

pub(in crate::ui) fn draw_tracker_scaled(
    p: &Painter,
    origin: Pos2,
    fill: Color32,
    detail: Color32,
    scale: f32,
) {
    let body = Rect::from_min_size(origin + vec2(4.5, 3.0) * scale, vec2(36.0, 30.0) * scale);
    let outline = if fill == DARK_BODY {
        Stroke::new(1.125 * scale, IDLE)
    } else {
        Stroke::NONE
    };
    p.rect(body, 11.0 * scale, fill, outline, StrokeKind::Inside);
    p.rect_stroke(
        Rect::from_min_size(
            origin + vec2(11.25, 9.375) * scale,
            vec2(22.5, 17.25) * scale,
        ),
        6.0 * scale,
        Stroke::new(1.5 * scale, detail),
        StrokeKind::Middle,
    );
    for left in [7.875, 37.125] {
        p.circle_filled(origin + vec2(left, 18.0) * scale, 1.35 * scale, detail);
    }
}

fn draw_dongle(p: &Painter, origin: Pos2, fill: Color32) {
    let body = Rect::from_min_size(origin + vec2(3.0, 9.0), vec2(28.5, 18.0));
    let edge = if fill == DARK_BODY || fill == Color32::TRANSPARENT {
        IDLE
    } else {
        fill
    };
    if fill == Color32::TRANSPARENT {
        let radius = 6.0;
        let mut outline = Vec::new();
        for (center, start) in [
            (body.right_top() + vec2(-radius, radius), -90.0_f32),
            (body.right_bottom() - vec2(radius, radius), 0.0),
            (body.left_bottom() + vec2(radius, -radius), 90.0),
            (body.left_top() + vec2(radius, radius), 180.0),
        ] {
            for step in 0..=6 {
                outline.push(
                    center + Vec2::angled((start + step as f32 * 15.0).to_radians()) * radius,
                );
            }
        }
        outline.push(outline[0]);
        p.extend(Shape::dashed_line(
            &outline,
            Stroke::new(1.125, IDLE),
            4.0,
            3.0,
        ));
    } else {
        p.rect(body, 6, fill, Stroke::new(1.125, edge), StrokeKind::Inside);
    }
    p.rect_stroke(
        Rect::from_min_size(origin + vec2(31.5, 12.75), vec2(10.5, 10.5)),
        2,
        Stroke::new(1.5, edge),
        StrokeKind::Middle,
    );
    if fill == INK || fill == MUTED {
        p.circle_filled(origin + vec2(10.5, 18.0), 2.25, PANEL);
    }
}

fn battery(p: &Painter, origin: Pos2, state: Option<openut_core::event::Battery>, color: Color32) {
    p.rect_stroke(
        Rect::from_min_size(origin + vec2(1.0, 1.5), vec2(21.0, 11.0)),
        3,
        Stroke::new(1.5, color),
        StrokeKind::Middle,
    );
    p.rect_filled(
        Rect::from_min_size(origin + vec2(22.5, 4.5), vec2(2.5, 5.0)),
        1,
        color,
    );
    if let Some(battery) = state {
        p.rect_filled(
            Rect::from_min_size(
                origin + vec2(3.0, 3.5),
                vec2((17.0 * f32::from(battery.percent) / 100.0).max(1.5), 7.0),
            ),
            1,
            color,
        );
        if battery.charging == Some(true) {
            let points = [
                (12.5, 1.5),
                (7.5, 8.0),
                (11.0, 8.0),
                (9.5, 12.5),
                (15.0, 6.0),
                (11.5, 6.0),
            ]
            .map(|(x, y)| origin + vec2(x, y));
            p.add(Shape::Path(egui::epaint::PathShape {
                points: points.into(),
                closed: true,
                fill: Color32::TRANSPARENT,
                stroke: Stroke::new(1.6, PANEL).into(),
            }));
            p.add(Shape::convex_polygon(
                vec![points[0], points[1], points[2], points[5]],
                color,
                Stroke::NONE,
            ));
            p.add(Shape::convex_polygon(
                vec![points[2], points[3], points[4], points[5]],
                color,
                Stroke::NONE,
            ));
        }
    }
}

fn usb(p: &Painter, origin: Pos2, color: Color32) {
    let stroke = Stroke::new(1.6, color);
    p.rect_stroke(
        Rect::from_min_size(origin + vec2(4.5, 6.0), vec2(7.0, 6.0)),
        2,
        stroke,
        StrokeKind::Middle,
    );
    for (x, start, end) in [(6.5, 2.5, 6.0), (9.5, 2.5, 6.0), (8.0, 12.0, 15.0)] {
        p.line_segment([origin + vec2(x, start), origin + vec2(x, end)], stroke);
    }
}
