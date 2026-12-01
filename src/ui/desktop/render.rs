use eframe::egui::text::LayoutJob;
use eframe::egui::{
    self, Align2, Color32, FontId, Margin, Painter, Pos2, Rect, RichText, Sense, Shape, Stroke,
    StrokeKind, Vec2, pos2, vec2,
};
use openut_core::{display::Overall, state::Connection};

use crate::ui::view::{ActionText, DeviceTone, DeviceView, WindowView};

use super::fonts;

mod settings;
pub(super) use settings::{SettingsPage, settings};

const BG: Color32 = Color32::from_rgb(0x14, 0x18, 0x21);
const PANEL: Color32 = Color32::from_rgb(0x1c, 0x21, 0x2b);
const PANEL_2: Color32 = Color32::from_rgb(0x26, 0x2c, 0x38);
const LINE: Color32 = Color32::from_rgb(0x2f, 0x36, 0x44);
const INK: Color32 = Color32::from_rgb(0xec, 0xef, 0xf4);
const INK_2: Color32 = Color32::from_rgb(0xa2, 0xab, 0xba);
const MUTED: Color32 = Color32::from_rgb(0x8b, 0x94, 0xa4);
const IDLE: Color32 = Color32::from_rgb(0x6b, 0x75, 0x88);
const DARK_BODY: Color32 = Color32::from_rgb(0x25, 0x2b, 0x36);
const ON_STATE: Color32 = Color32::from_rgb(0x10, 0x13, 0x1a);
const OK: Color32 = Color32::from_rgb(0x45, 0xc4, 0x86);
const WAIT: Color32 = Color32::from_rgb(0x4b, 0xa3, 0xff);
const FAULT: Color32 = Color32::from_rgb(0xff, 0x72, 0x66);

pub(super) enum Action {
    Folder,
    Settings,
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
) -> Option<Action> {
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
                    notice_row(ui, notice);
                }
            }
            ui.add_space(12.0);
            if operations(ui) {
                action = Some(Action::Settings);
            }
            let count_height = if let Some(count) = &view.count {
                ui.add_space(16.0);
                let (count_box, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 36.0), Sense::hover());
                label(
                    ui.painter(),
                    count_box.left_center(),
                    count,
                    14.0,
                    false,
                    INK_2,
                );
                8.0
            } else {
                16.0
            };
            ui.add_space(count_height);
            table(ui, view);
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
    let (overall, tone) = match view.overall {
        Overall::Ok => ("正常", DeviceTone::Ok),
        Overall::Waiting => ("待機中", DeviceTone::Waiting),
        Overall::Fault => ("異常", DeviceTone::Fault),
    };
    let overall_color = if view.greyed {
        MUTED
    } else {
        tone_color(&tone)
    };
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
        overall,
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

    let dongle_tone = match view.dongle {
        "接続済み" => Some(DeviceTone::Ok),
        "未接続" => Some(DeviceTone::Disconnected),
        _ => None,
    };
    let body = match dongle_tone {
        Some(DeviceTone::Ok) if view.greyed => MUTED,
        Some(DeviceTone::Ok) => INK,
        Some(_) => DARK_BODY,
        None => Color32::TRANSPARENT,
    };
    draw_dongle(p, pos2(dongle_start + 20.0, center - 18.0), body);
    for (index, (name, value)) in [
        ("ドングル", view.dongle),
        ("トラッカーマップ", "—"),
        ("キャリブレーション", "—"),
    ]
    .into_iter()
    .enumerate()
    {
        let x = dongle_start + 77.0;
        let y = center - 24.0 + index as f32 * 24.0;
        label(p, pos2(x, y), name, 12.0, false, INK_2);
        if index == 0
            && let Some(tone) = &dongle_tone
        {
            let color = if view.greyed { MUTED } else { tone_color(tone) };
            mark(p, pos2(x + 130.0, y), 12.0, tone, color);
        }
        label(
            p,
            pos2(x + 142.0, y),
            value,
            14.0,
            true,
            if view.greyed { MUTED } else { INK_2 },
        );
    }

    if view.pick_folder {
        let button =
            Rect::from_min_size(pos2(dongle_start - 148.0, center - 17.0), vec2(128.0, 34.0));
        pill(ui, button, "フォルダーを選ぶ", true, true)
    } else {
        false
    }
}

fn notice_row(ui: &mut egui::Ui, notice: &ActionText) {
    let width = ui.available_width();
    let text_width = (width - 60.0).max(1.0);
    let p = ui.painter();
    let headline = wrap(p, &notice.headline, text_width, 14.0, true, INK);
    let action = notice
        .action
        .as_ref()
        .map(|action| wrap(p, action, text_width, 14.0, false, INK));
    let inline = action
        .as_ref()
        .is_some_and(|action| headline.size().x + action.size().x + 16.0 <= text_width);
    let height = if inline {
        20.0_f32.max(headline.size().y)
    } else {
        20.0_f32.max(headline.size().y)
            + action
                .as_ref()
                .map_or(0.0, |action| 20.0_f32.max(action.size().y))
    };
    let (rect, _) = ui.allocate_exact_size(vec2(width, 20.0 + height), Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, 8, PANEL);
    let (kind, color) = if notice.tone == Some(Overall::Ok) {
        (DeviceTone::Ok, OK)
    } else {
        (DeviceTone::Fault, FAULT)
    };
    mark(p, rect.min + vec2(24.0, 20.0), 16.0, &kind, color);
    let left = rect.left() + 44.0;
    let top = rect.top() + 10.0;
    let headline_size = headline.size();
    p.galley(pos2(left, top), headline, INK);
    if let Some(action) = action {
        let position = if inline {
            pos2(left + headline_size.x + 16.0, top)
        } else {
            pos2(left, top + 20.0_f32.max(headline_size.y))
        };
        p.galley(position, action, INK);
    }
}

fn operations(ui: &mut egui::Ui) -> bool {
    let width = ui.available_width();
    let (row, _) = ui.allocate_exact_size(vec2(width, 52.0), Sense::hover());
    let card_width = (width - 76.0) / 2.0;
    for (i, (description, button)) in [
        ("トラッカーのペアリング", "新規ペアリング"),
        ("トラッカーのセットアップ", "設定の開始"),
    ]
    .into_iter()
    .enumerate()
    {
        let min = row.min + vec2(i as f32 * (card_width + 12.0), 0.0);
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
        pill(ui, bounds, button, false, false);
    }
    let settings = Rect::from_min_size(row.right_top() - vec2(52.0, 0.0), vec2(52.0, 52.0));
    let response = ui
        .interact(settings, ui.scope_id().with("settings"), Sense::click())
        .on_hover_text("設定");
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "設定"));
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
    response.clicked()
}

fn pill(ui: &mut egui::Ui, rect: Rect, text: &str, enabled: bool, filled: bool) -> bool {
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

fn table(ui: &mut egui::Ui, view: &WindowView<'_>) {
    let frame = egui::Frame::NONE
        .fill(PANEL)
        .corner_radius(8)
        .inner_margin(Margin::symmetric(16, 0));
    frame.show(ui, |ui| {
        let width = ui.available_width();
        let name_width = width - 416.0;
        let (heading, _) = ui.allocate_exact_size(vec2(width, 36.0), Sense::hover());
        for (x, text) in [
            (0.0, "PCトラッカー"),
            (name_width, "状態"),
            (name_width + 128.0, "バッテリー"),
            (name_width + 248.0, "ファームウェア"),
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
        for device in &view.devices {
            tracker_row(ui, device, view.greyed, width, name_width);
        }
    });
}

fn tracker_row(
    ui: &mut egui::Ui,
    entry: &DeviceView<'_>,
    greyed: bool,
    width: f32,
    name_width: f32,
) {
    let connected = entry.connection != Connection::Disconnected;
    let name_ink = if greyed || !connected { INK_2 } else { INK };
    let mut serial = LayoutJob::default();
    serial.wrap.max_width = (name_width - 59.0).max(1.0);
    let (prefix, suffix) = entry.serial.unwrap_or(("—", ""));
    for (value, bold, color) in [(prefix, false, INK_2), (suffix, true, name_ink)] {
        serial.append(
            value,
            0.0,
            egui::TextFormat {
                font_id: font(13.0, bold),
                color,
                ..Default::default()
            },
        );
    }
    let p = ui.painter();
    let serial = p.layout_job(serial);
    let firmware = wrap(
        p,
        entry.firmware.unwrap_or("—"),
        152.0,
        14.0,
        false,
        name_ink,
    );
    let height = 60.0_f32.max(20.0 + (22.0 + serial.size().y).max(firmware.size().y));
    let (row, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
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
    p.galley(pos2(left, name_top + 22.0), serial, name_ink);

    let x = row.left() + name_width;
    let y = row.center().y;
    let tone = if greyed {
        MUTED
    } else {
        tone_color(&entry.tone)
    };
    mark(p, pos2(x + 6.0, y), 12.0, &entry.tone, tone);
    let text_color = if entry.tone == DeviceTone::Disconnected && !greyed {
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

fn wrap(
    p: &Painter,
    text: &str,
    width: f32,
    size: f32,
    bold: bool,
    color: Color32,
) -> std::sync::Arc<egui::Galley> {
    p.layout(text.to_owned(), font(size, bold), color, width)
}

fn tone_color(tone: &DeviceTone) -> Color32 {
    match tone {
        DeviceTone::Ok => OK,
        DeviceTone::Waiting => WAIT,
        DeviceTone::Fault => FAULT,
        DeviceTone::Disconnected => IDLE,
    }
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

fn mark(p: &Painter, center: Pos2, size: f32, kind: &DeviceTone, color: Color32) {
    let radius = size * 0.42;
    match kind {
        DeviceTone::Ok => {
            p.circle_filled(center, radius, color);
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
    let body = Rect::from_min_size(origin + vec2(4.5, 3.0), vec2(36.0, 30.0));
    let outline = if fill == DARK_BODY {
        Stroke::new(1.125, IDLE)
    } else {
        Stroke::NONE
    };
    p.rect(body, 11, fill, outline, StrokeKind::Inside);
    p.rect_stroke(
        Rect::from_min_size(origin + vec2(11.25, 9.375), vec2(22.5, 17.25)),
        6,
        Stroke::new(1.5, detail),
        StrokeKind::Middle,
    );
    for left in [7.875, 37.125] {
        p.circle_filled(origin + vec2(left, 18.0), 1.35, detail);
    }
}

fn draw_dongle(p: &Painter, origin: Pos2, fill: Color32) {
    let body = Rect::from_min_size(origin + vec2(3.0, 9.0), vec2(28.5, 18.0));
    let edge = if fill == DARK_BODY || fill == Color32::TRANSPARENT {
        IDLE
    } else {
        fill
    };
    p.rect(body, 6, fill, Stroke::new(1.125, edge), StrokeKind::Inside);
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
