//! Power buttons and admission reasons in the existing desktop window.

use super::*;
use crate::ui::power::RowControl;
use eframe::egui::{Id, Key, Modifiers};
use openut_runtime::power::PowerBlock;

fn row_bounds(row: Rect) -> Rect {
    Rect::from_min_size(row.right_center() - vec2(96.0, 16.0), vec2(32.0, 32.0))
}

pub(super) fn row(
    ui: &mut egui::Ui,
    language: Language,
    row: Rect,
    index: usize,
    connection: Connection,
    action: Option<PowerAction>,
    view: &PowerView,
) -> bool {
    let bounds = row_bounds(row);
    let name = main_window::power_off(language);
    let state = crate::ui::power::row_control(connection, action, view);
    let enabled = state == RowControl::Enabled;
    let identity = match action {
        Some(PowerAction::Off { slot, conn }) => (slot.index(), conn.0),
        Some(PowerAction::AllOff) | None => (usize::MAX, 0),
    };
    let response = hover_text(
        ui.interact(
            bounds,
            ui.scope_id().with(("power-off", index, identity)),
            if enabled {
                Sense::click()
            } else {
                Sense::hover()
            },
        ),
        name,
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, name));
    if state == RowControl::Busy {
        let mut spinner = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(Rect::from_center_size(bounds.center(), vec2(20.0, 20.0)))
                .id_salt(("power-busy", index, identity)),
        );
        spinner.add(egui::Spinner::new().size(20.0).color(INK_2));
        return false;
    }
    if enabled && response.hovered() {
        ui.painter().rect_filled(bounds, 6, PANEL_2);
    }
    let ink = if !enabled {
        IDLE
    } else if response.hovered() {
        INK
    } else {
        INK_2
    };
    power_icon(ui.painter(), bounds.center() - vec2(10.0, 10.0), ink);
    focus_ring(ui.painter(), bounds, enabled && response.has_focus());
    enabled && response.clicked()
}

fn power_icon(painter: &Painter, origin: Pos2, ink: Color32) {
    let stroke = Stroke::new(1.7, ink);
    let points = (0..=40)
        .map(|step| {
            origin + vec2(10.0, 11.0) + Vec2::angled((-60.0 + step as f32 * 7.5).to_radians()) * 6.5
        })
        .collect();
    painter.add(Shape::line(points, stroke));
    painter.line_segment(
        [origin + vec2(10.0, 3.0), origin + vec2(10.0, 10.0)],
        stroke,
    );
}

pub(super) fn all_off(ui: &mut egui::Ui, language: Language, row: Rect, view: &PowerView) -> bool {
    let name = main_window::power_off_all(language);
    let width = ui
        .painter()
        .layout_no_wrap(name.to_owned(), font(13.0, true), INK)
        .size()
        .x
        + 28.0;
    let rect = Rect::from_min_size(row.right_center() - vec2(width, 15.0), vec2(width, 30.0));
    let enabled = view.all_off_enabled;
    let response = ui.interact(
        rect,
        ui.scope_id().with("power-all-off"),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, name));
    let painter = ui.painter();
    painter.rect(
        rect,
        6,
        if enabled && response.hovered() {
            PANEL_2
        } else {
            BG
        },
        Stroke::new(1.0, if enabled { IDLE } else { LINE }),
        StrokeKind::Inside,
    );
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        name,
        font(13.0, true),
        if enabled { INK } else { MUTED },
    );
    focus_ring(painter, rect, enabled && response.has_focus());
    enabled && response.clicked()
}

pub(in crate::ui::desktop) fn reason(
    ui: &mut egui::Ui,
    language: Language,
    block: PowerBlock,
    focus: bool,
) -> bool {
    let Some((title, body)) = crate::ui::power::reason(language, block) else {
        return true;
    };
    let close = common::close(language);
    let response = egui::Modal::new(Id::unique("power-reason"))
        .backdrop_color(Color32::from_rgba_unmultiplied(8, 10, 14, 158))
        .frame(
            egui::Frame::NONE
                .fill(PANEL)
                .stroke(Stroke::new(1.0, LINE))
                .corner_radius(10)
                .inner_margin(Margin::same(24))
                .shadow(egui::Shadow {
                    offset: [0, 12],
                    blur: 32,
                    spread: 0,
                    color: Color32::from_black_alpha(115),
                }),
        );
    let response = super::super::frame::show_modal(ui, response, |ui| {
        ui.set_width(392.0);
        ui.label(RichText::new(title).font(font(16.0, true)).color(INK));
        ui.add_space(6.0);
        ui.label(RichText::new(body).font(font(14.0, false)).color(INK_2));
        ui.add_space(24.0);
        let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::hover());
        let button = Rect::from_min_size(row.right_top() - vec2(88.0, 0.0), vec2(88.0, 34.0));
        let clicked = pill(ui, button, close, true, true);
        if focus {
            ui.memory_mut(|memory| memory.request_focus(ui.scope_id().with(close)));
        }
        clicked
    });
    response.inner
        || (response.is_top_modal
            && !response.any_popup_open
            && ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape)))
}

#[cfg(test)]
mod tests {
    use egui::epaint::ClippedShape;
    use egui::{Event, PointerButton};
    use openut_core::tracker::HubNumber;
    use openut_runtime::power::PowerState;
    use openut_runtime::{ConnId, Slot};

    use super::*;

    const JA: Language = Language::Ja;
    const ALL_OFF: &str = "すべてオフにする";
    const CLOSE: &str = "閉じる";

    fn view() -> PowerView {
        PowerView {
            identifying: [false; 5],
            slots: [PowerState::Idle; Slot::COUNT],
            all_off_enabled: true,
            blocked: None,
            failures: [false; Slot::COUNT],
        }
    }

    fn action() -> PowerAction {
        PowerAction::Off {
            slot: Slot::new(2).unwrap(),
            conn: ConnId(41),
        }
    }

    fn frame(
        context: &egui::Context,
        width: f32,
        events: Vec<Event>,
        mut paint: impl FnMut(&mut egui::Ui) -> bool,
    ) -> (bool, Vec<ClippedShape>) {
        let mut clicked = false;
        let mut output = context.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 600.0))),
                events,
                ..Default::default()
            },
            |ui| clicked = paint(ui),
        );
        output.textures_delta.clear();
        (clicked, output.shapes)
    }

    fn pointer(at: Pos2, pressed: bool) -> Vec<Event> {
        vec![
            Event::PointerMoved(at),
            Event::PointerButton {
                pos: at,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            },
        ]
    }

    fn power_bar(shapes: &[ClippedShape]) -> Option<(Rect, Color32)> {
        shapes.iter().find_map(|clipped| match &clipped.shape {
            Shape::LineSegment { points, stroke }
                if points[0].x == points[1].x
                    && (points[1].y - points[0].y - 7.0).abs() < 0.01
                    && (stroke.width - 1.7).abs() < 0.01 =>
            {
                Some((Rect::from_two_pos(points[0], points[1]), stroke.color))
            }
            _ => None,
        })
    }

    #[test]
    fn row_buttons_use_32_pixels_and_only_enabled_clicks_submit() {
        let row_rect = Rect::from_min_size(pos2(20.0, 20.0), vec2(600.0, 60.0));
        let bounds = row_bounds(row_rect);
        assert_eq!(bounds.size(), vec2(32.0, 32.0));
        assert_eq!(bounds.left(), row_rect.right() - 96.0);
        assert_eq!(bounds.center().y, row_rect.center().y);
        for (connection, state, identifying, enabled) in [
            (Connection::Dongle, PowerState::Idle, false, true),
            (Connection::Dongle, PowerState::Failed, false, true),
            (Connection::Dongle, PowerState::Busy, false, false),
            (Connection::Disconnected, PowerState::Idle, false, false),
            (Connection::Usb, PowerState::Idle, false, false),
            (Connection::Dongle, PowerState::Idle, true, false),
        ] {
            let mut view = view();
            view.slots[2] = state;
            view.identifying[2] = identifying;
            let context = egui::Context::default();
            let paint =
                |ui: &mut egui::Ui| row(ui, JA, row_rect, 0, connection, Some(action()), &view);
            frame(&context, 1_000.0, vec![], paint);
            frame(&context, 1_000.0, pointer(bounds.center(), true), paint);
            let (clicked, shapes) =
                frame(&context, 1_000.0, pointer(bounds.center(), false), paint);
            assert_eq!(clicked, enabled, "{connection:?}/{state:?}");
            if state == PowerState::Busy {
                assert!(
                    power_bar(&shapes).is_none(),
                    "busy replaces the power glyph"
                );
                assert!(shapes.iter().any(|clipped| matches!(
                    &clipped.shape,
                    Shape::Path(path) if path.stroke.color == egui::epaint::ColorMode::Solid(INK_2) && path.points.len() >= 8
                )));
            } else {
                let (bar, ink) = power_bar(&shapes).expect("power glyph");
                assert!(bounds.contains_rect(bar));
                assert_eq!(ink, if enabled { INK } else { IDLE });
            }
            if !enabled {
                assert!(
                    !shapes.iter().any(|clipped| matches!(
                        &clipped.shape,
                        Shape::Rect(shape) if shape.rect == bounds && shape.fill == PANEL_2
                    )),
                    "disabled rows have no hover background"
                );
            }
        }
    }

    #[test]
    fn all_off_is_30_pixels_and_uses_runtime_admission_with_busy_slots() {
        for (available, busy, enabled) in [
            (true, false, true),
            (true, true, true),
            (false, false, false),
            (false, true, false),
        ] {
            let context = egui::Context::default();
            let mut view = view();
            view.all_off_enabled = available;
            if busy {
                view.slots[0] = PowerState::Busy;
            }
            let row = Rect::from_min_size(pos2(20.0, 20.0), vec2(960.0, 36.0));
            let paint = |ui: &mut egui::Ui| all_off(ui, JA, row, &view);
            let (_, shapes) = frame(&context, 1_000.0, vec![], paint);
            let (rect, border) = shapes
                .iter()
                .find_map(|clipped| match &clipped.shape {
                    Shape::Rect(shape) if shape.rect.height() == 30.0 => {
                        Some((shape.rect, shape.stroke.color))
                    }
                    _ => None,
                })
                .expect("all-off button");
            assert_eq!(rect.right(), row.right());
            assert_eq!(rect.center().y, row.center().y);
            assert_eq!(border, if enabled { IDLE } else { LINE });
            frame(&context, 1_000.0, pointer(rect.center(), true), paint);
            let (clicked, shapes) = frame(&context, 1_000.0, pointer(rect.center(), false), paint);
            assert_eq!(clicked, enabled);
            assert!(shapes.iter().any(|clipped| matches!(
                &clipped.shape,
                Shape::Text(shape) if shape.galley.text() == ALL_OFF && shape.fallback_color == if enabled { INK } else { MUTED }
            )));
        }
    }

    fn device() -> DeviceView<'static> {
        DeviceView {
            row_advice: None,
            name: "VIVE Ultimate Tracker 3".to_owned(),
            number: Some(HubNumber(3)),
            host: false,
            serial: Some(("SYNTHETIC-", "0003")),
            notice_tail: Some("0003"),
            status: "接続済み",
            tone: DeviceTone::Ok,
            connection: Connection::Dongle,
            battery: None,
            firmware: Some("1.0.0"),
        }
    }

    #[test]
    fn main_window_keeps_power_column_and_one_failure_guide_at_supported_widths() {
        for width in [1_000.0, 1_109.0] {
            let context = egui::Context::default();
            let display = crate::ui::view::waiting();
            let mut window =
                crate::ui::view::trial_window(openut::language::Language::Ja, &display, 10);
            window.devices.push(device());
            window.count = Some("1台が接続されています（全1台）".to_owned());
            let mut view = view();
            view.failures[2] = true;
            view.slots[2] = PowerState::Failed;
            let actions = [Some(action())];
            let mut paint = |ui: &mut egui::Ui| {
                assert!(
                    draw(
                        ui,
                        &window,
                        None,
                        None,
                        None,
                        false,
                        Some(PowerControls {
                            view: &view,
                            row_actions: &actions,
                        })
                    )
                    .is_none()
                );
                false
            };
            frame(&context, width, vec![], &mut paint);
            let (_, shapes) = frame(&context, width, vec![], &mut paint);
            let title = "トラッカー3（…0003）の電源を切れませんでした";
            assert_eq!(
                shapes
                    .iter()
                    .filter(|clipped| matches!(
                        &clipped.shape, Shape::Text(shape) if shape.galley.text() == title
                    ))
                    .count(),
                1
            );
            let heading = shapes
                .iter()
                .find_map(|clipped| match &clipped.shape {
                    Shape::Text(shape) if shape.galley.text() == "アクション" => {
                        Some(shape.pos)
                    }
                    _ => None,
                })
                .expect("power action column");
            let (bar, _) = power_bar(&shapes).expect("power icon in table");
            assert_eq!(bar.left() - heading.x, 16.0);
            assert!(bar.bottom() < 600.0);
            assert!(shapes.iter().any(|clipped| matches!(
                &clipped.shape, Shape::Text(shape) if shape.galley.text() == ALL_OFF
            )));

            let (_, shapes) = frame(&context, width, vec![], |ui| {
                draw(ui, &window, None, None, None, false, None);
                false
            });
            assert!(shapes.iter().any(|clipped| matches!(
                &clipped.shape, Shape::Text(shape) if shape.galley.text() == "アクション"
            )));
            assert!(!shapes.iter().any(|clipped| matches!(
                &clipped.shape, Shape::Text(shape) if [ALL_OFF, title].contains(&shape.galley.text())
            )));
            assert!(power_bar(&shapes).is_none());
        }
    }

    #[test]
    fn busy_spinner_preserves_the_position_of_following_tracker_rows() {
        for width in [1_000.0, 1_109.0] {
            let positions = |state| {
                let context = egui::Context::default();
                let display = crate::ui::view::waiting();
                let mut window =
                    crate::ui::view::trial_window(openut::language::Language::Ja, &display, 10);
                let mut second = device();
                second.name = "VIVE Ultimate Tracker 4".to_owned();
                second.number = Some(HubNumber(4));
                second.serial = Some(("SYNTHETIC-", "0004"));
                window.devices = vec![device(), second];
                window.count = Some("2台が接続されています（全2台）".to_owned());
                let mut view = view();
                view.slots[2] = state;
                let actions = [
                    Some(action()),
                    Some(PowerAction::Off {
                        slot: Slot::new(3).unwrap(),
                        conn: ConnId(42),
                    }),
                ];
                let mut paint = |ui: &mut egui::Ui| {
                    draw(
                        ui,
                        &window,
                        None,
                        None,
                        None,
                        false,
                        Some(PowerControls {
                            view: &view,
                            row_actions: &actions,
                        }),
                    );
                    false
                };
                frame(&context, width, vec![], &mut paint);
                let (_, shapes) = frame(&context, width, vec![], paint);
                shapes
                    .iter()
                    .filter_map(|clipped| match &clipped.shape {
                        Shape::Text(shape)
                            if ["VIVE Ultimate Tracker 3", "VIVE Ultimate Tracker 4"]
                                .contains(&shape.galley.text()) =>
                        {
                            Some(shape.pos)
                        }
                        _ => None,
                    })
                    .collect::<Vec<_>>()
            };
            let idle = positions(PowerState::Idle);
            let busy = positions(PowerState::Busy);
            assert_eq!(idle.len(), 2);
            assert_eq!(busy, idle);
            assert!(busy[1].y - busy[0].y >= 60.0);
        }
    }

    #[test]
    fn guard_reason_shows_approved_copy_and_escape_closes_without_an_action() {
        for block in [
            PowerBlock::HubRunning,
            PowerBlock::HubAppeared,
            PowerBlock::CaptureOverflow,
            PowerBlock::DongleMissing,
        ] {
            let context = egui::Context::default();
            let mut paint = |ui: &mut egui::Ui| reason(ui, JA, block, false);
            frame(&context, 1_000.0, vec![], &mut paint);
            let (closed, shapes) = frame(&context, 1_000.0, vec![], &mut paint);
            assert!(!closed);
            let (title, body) = crate::ui::power::reason(JA, block).unwrap();
            for text in [title, body, CLOSE] {
                assert!(
                    shapes.iter().any(|clipped| matches!(
                        &clipped.shape, Shape::Text(shape) if shape.galley.text() == text
                    )),
                    "{text}"
                );
            }
            let (closed, _) = frame(
                &context,
                1_000.0,
                vec![Event::Key {
                    key: Key::Escape,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                }],
                paint,
            );
            assert!(closed);
        }
    }

    #[test]
    fn unavailable_power_closes_without_rendering_a_reason() {
        let context = egui::Context::default();
        let (closed, shapes) = frame(&context, 1_000.0, vec![], |ui| {
            reason(ui, JA, PowerBlock::FeatureUnavailable, true)
        });
        assert!(closed);
        assert!(
            !shapes
                .iter()
                .any(|clipped| matches!(&clipped.shape, Shape::Text(_)))
        );
    }
}
