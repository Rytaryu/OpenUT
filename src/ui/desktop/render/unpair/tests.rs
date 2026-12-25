use super::*;
use egui::epaint::{ClippedShape, ColorMode};
use egui::{Event, Key, Modifiers, PointerButton};

const IDENTITY: (usize, usize, u64) = (1, 3, 17);

fn row_rect() -> Rect {
    Rect::from_min_size(pos2(20.0, 20.0), vec2(600.0, 60.0))
}

fn frame(
    context: &egui::Context,
    time: f64,
    events: Vec<Event>,
    mut paint: impl FnMut(&mut egui::Ui) -> bool,
) -> (bool, egui::FullOutput) {
    let mut clicked = false;
    let mut output = context.run_ui(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 600.0))),
            time: Some(time),
            events,
            ..Default::default()
        },
        |ui| clicked = paint(ui),
    );
    output.textures_delta.clear();
    (clicked, output)
}

fn pointer(at: Pos2, button: PointerButton, pressed: bool) -> Vec<Event> {
    vec![
        Event::PointerMoved(at),
        Event::PointerButton {
            pos: at,
            button,
            pressed,
            modifiers: Modifiers::NONE,
        },
    ]
}

fn key(key: Key, pressed: bool) -> Vec<Event> {
    vec![Event::Key {
        key,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: Modifiers::NONE,
    }]
}

fn assert_icon_ink(shapes: &[ClippedShape], ink: Color32) {
    let strokes = shapes
        .iter()
        .filter_map(|clipped| match &clipped.shape {
            Shape::Path(path) if (path.stroke.width - 1.7).abs() < 0.001 => {
                Some(path.stroke.color.clone())
            }
            Shape::LineSegment { stroke, .. } if (stroke.width - 1.7).abs() < 0.001 => {
                Some(ColorMode::Solid(stroke.color))
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(strokes.len(), 4, "two broken links and two break marks");
    assert!(
        strokes
            .iter()
            .all(|stroke| *stroke == ColorMode::Solid(ink))
    );
}

fn assert_highlight(shapes: &[ClippedShape], bounds: Rect) {
    assert!(shapes.iter().any(|clipped| matches!(
        &clipped.shape,
        Shape::Rect(shape)
            if shape.rect == bounds
                && shape.fill == PANEL_2
                && shape.corner_radius == egui::CornerRadius::same(6)
    )));
    assert_icon_ink(shapes, INK);
}

#[test]
fn row_buttons_are_32_pixels_centered_and_keep_the_power_column_and_gap() {
    for height in [60.0, 96.0] {
        let row = Rect::from_min_size(pos2(20.0, 20.0), vec2(600.0, height));
        let bounds = row_bounds(row);
        assert_eq!(bounds.size(), vec2(32.0, 32.0));
        assert_eq!(bounds.center().y, row.center().y);
        assert_eq!(bounds.left(), row.right() - 52.0);
        let power_right = row.right() - 96.0 + 32.0;
        assert_eq!(bounds.left() - power_right, 12.0);
    }
}

#[test]
fn one_click_submits_once_with_the_unpair_accessible_name_and_hover_style() {
    for height in [60.0, 96.0] {
        let context = egui::Context::default();
        let rect = Rect::from_min_size(row_rect().min, vec2(row_rect().width(), height));
        let bounds = row_bounds(rect);
        let paint = |ui: &mut egui::Ui| row(ui, Language::Ja, rect, IDENTITY);
        let (_, normal) = frame(&context, 0.0, vec![], paint);
        assert_icon_ink(&normal.shapes, INK_2);
        assert!(!normal.shapes.iter().any(|clipped| matches!(
            &clipped.shape,
            Shape::Rect(shape) if shape.rect == bounds && shape.fill == PANEL_2
        )));
        assert!(
            !frame(
                &context,
                0.1,
                pointer(bounds.center(), PointerButton::Primary, true),
                paint,
            )
            .0
        );
        let (clicked, output) = frame(
            &context,
            0.2,
            pointer(bounds.center(), PointerButton::Primary, false),
            paint,
        );
        assert!(clicked, "unpair must not require opening a menu");
        assert_highlight(&output.shapes, bounds);
        let clicked = output
            .platform_output
            .events
            .iter()
            .filter_map(|event| match event {
                egui::output::OutputEvent::Clicked(info) => Some(info),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(clicked.len(), 1);
        assert_eq!(clicked[0].role, egui::Role::Button);
        assert!(clicked[0].enabled);
        assert_eq!(clicked[0].label.as_deref(), Some("ペアリングを解除"));
        assert!(!frame(&context, 0.3, vec![], paint).0);
        assert!(!egui::Popup::is_any_open(&context));
    }
}

#[test]
fn tab_focus_uses_the_existing_ring_and_keyboard_activation_submits_once() {
    for activate in [Key::Enter, Key::Space] {
        let context = egui::Context::default();
        let bounds = row_bounds(row_rect());
        let paint = |ui: &mut egui::Ui| row(ui, Language::Ja, row_rect(), IDENTITY);
        frame(&context, 0.0, vec![], paint);
        let (clicked, tab) = frame(&context, 0.1, key(Key::Tab, true), paint);
        assert!(!clicked);
        let (clicked, focused) = frame(&context, 0.2, key(Key::Tab, false), paint);
        assert!(!clicked);
        assert_highlight(&focused.shapes, bounds);
        assert!(focused.shapes.iter().any(|clipped| matches!(
            &clipped.shape,
            Shape::Rect(shape)
                if shape.rect == bounds.expand(2.0)
                    && shape.stroke == Stroke::new(2.0, INK)
                    && shape.corner_radius == egui::CornerRadius::same(7)
                    && shape.stroke_kind == StrokeKind::Outside
        )));
        assert!(
            tab.platform_output
                .events
                .iter()
                .chain(&focused.platform_output.events)
                .any(
                    |event| matches!(event, egui::output::OutputEvent::FocusGained(info)
                if info.role == egui::Role::Button
                    && info.label.as_deref() == Some("ペアリングを解除"))
                )
        );
        assert!(frame(&context, 0.3, key(activate, true), paint).0);
        assert!(!frame(&context, 0.4, key(activate, false), paint).0);
        assert!(!frame(&context, 0.5, vec![], paint).0);
    }
}

#[test]
fn tooltip_uses_the_unpair_label_and_secondary_clicks_open_no_menu() {
    let context = egui::Context::default();
    let bounds = row_bounds(row_rect());
    let paint = |ui: &mut egui::Ui| row(ui, Language::Ja, row_rect(), IDENTITY);
    frame(&context, 0.0, vec![], paint);
    frame(
        &context,
        1.0,
        vec![Event::PointerMoved(bounds.center())],
        paint,
    );
    frame(&context, 2.0, vec![], paint);
    let (_, tooltip) = frame(&context, 3.0, vec![], paint);
    let tooltip = tooltip
        .shapes
        .iter()
        .find_map(|clipped| match &clipped.shape {
            Shape::Text(shape) if shape.galley.text() == "ペアリングを解除" => Some(shape),
            _ => None,
        })
        .expect("unpair tooltip");
    for section in &tooltip.galley.job.sections {
        assert_eq!(section.format.font_id.size, 13.0);
        assert_eq!(section.format.line_height, Some(18.0));
        assert_eq!(section.format.color, INK);
    }
    for (index, at) in [bounds.center(), row_rect().center()]
        .into_iter()
        .enumerate()
    {
        let time = 4.0 + index as f64;
        assert!(
            !frame(
                &context,
                time,
                pointer(at, PointerButton::Secondary, true),
                paint
            )
            .0
        );
        let (clicked, output) = frame(
            &context,
            time + 0.1,
            pointer(at, PointerButton::Secondary, false),
            paint,
        );
        assert!(!clicked);
        assert!(!egui::Popup::is_any_open(&context));
        assert!(!output.shapes.iter().any(|clipped| matches!(
            &clipped.shape,
            Shape::Text(shape) if ["…", "その他の操作"].contains(&shape.galley.text())
        )));
    }
}

#[test]
fn changing_the_slot_or_revision_during_a_click_does_not_submit_a_new_identity() {
    for replacement in [(1, 4, 17), (1, 3, 18), (2, 3, 17)] {
        let context = egui::Context::default();
        let at = row_bounds(row_rect()).center();
        let paint = |ui: &mut egui::Ui| row(ui, Language::Ja, row_rect(), IDENTITY);
        frame(&context, 0.0, vec![], paint);
        assert!(
            !frame(
                &context,
                0.1,
                pointer(at, PointerButton::Primary, true),
                paint
            )
            .0
        );
        assert!(
            !frame(
                &context,
                0.2,
                pointer(at, PointerButton::Primary, false),
                |ui| row(ui, Language::Ja, row_rect(), replacement),
            )
            .0
        );
    }
}

#[test]
fn saved_row_unpair_events_replay_in_time_order_without_duplicate_or_stale_clicks() {
    let context = egui::Context::default();
    let at = row_bounds(row_rect()).center();
    let mut previous_time = None;
    let mut clicks = 0;
    let mut lines = include_str!("../../../../../tests/fixtures/ui/row-unpair.csv").lines();
    assert_eq!(
        lines.next().unwrap(),
        "time_ms,event,row_index,slot,rev,expected_clicked"
    );
    for (index, line) in lines.enumerate() {
        let fields = line.split(',').collect::<Vec<_>>();
        assert_eq!(fields.len(), 6);
        let time_ms: u64 = fields[0].parse().unwrap();
        if let Some(previous) = previous_time {
            assert!(time_ms > previous, "events must be saved in time order");
        }
        previous_time = Some(time_ms);
        let events = match fields[1] {
            "none" => vec![],
            "primary_down" => pointer(at, PointerButton::Primary, true),
            "primary_up" => pointer(at, PointerButton::Primary, false),
            "secondary_down" => pointer(at, PointerButton::Secondary, true),
            "secondary_up" => pointer(at, PointerButton::Secondary, false),
            event => panic!("unknown recorded event: {event}"),
        };
        let identity = (
            fields[2].parse().unwrap(),
            fields[3].parse().unwrap(),
            fields[4].parse().unwrap(),
        );
        let expected_clicked: bool = fields[5].parse().unwrap();
        let (clicked, _) = frame(&context, time_ms as f64 / 1000.0, events, |ui| {
            row(ui, Language::Ja, row_rect(), identity)
        });
        assert_eq!(clicked, expected_clicked, "recorded CSV line {}", index + 2);
        clicks += usize::from(clicked);
    }
    assert_eq!(clicks, 2);
}

#[test]
fn shared_icon_preserves_the_card_glyph_and_scales_to_20_pixels_for_rows() {
    let glyph = |size| {
        let context = egui::Context::default();
        let (_, output) = frame(&context, 0.0, vec![], |ui| {
            icon(ui.painter(), pos2(100.0, 100.0), size, INK_2);
            false
        });
        output
            .shapes
            .into_iter()
            .map(|clipped| clipped.shape)
            .collect::<Vec<_>>()
    };
    let card = glyph(16.0);
    let row = glyph(20.0);
    assert_eq!(card.len(), 4);
    assert_eq!(row.len(), 4);
    let center = pos2(100.0, 100.0);
    let anchors = [
        (vec2(-2.941564, -0.791960), vec2(0.791960, 2.941564)),
        (vec2(-0.791960, -2.941564), vec2(2.941564, 0.791960)),
    ];
    for (index, (card, row)) in card.iter().zip(&row).enumerate() {
        match (card, row) {
            (Shape::Path(card), Shape::Path(row)) => {
                assert_eq!(card.points.len(), 19);
                assert_eq!(row.points.len(), 19);
                assert!(!card.closed && !row.closed);
                assert_eq!(card.stroke.color, ColorMode::Solid(INK_2));
                assert_eq!(row.stroke.color, ColorMode::Solid(INK_2));
                assert!((card.stroke.width - 1.36).abs() < 0.001);
                assert!((row.stroke.width - 1.7).abs() < 0.001);
                assert!((card.points[0] - center - anchors[index].0).length() < 0.001);
                assert!(
                    (*card.points.last().unwrap() - center - anchors[index].1).length() < 0.001
                );
                for (card, row) in card.points.iter().zip(&row.points) {
                    assert!((*card - center - (*row - center) * 0.8).length() < 0.001);
                }
            }
            (
                Shape::LineSegment {
                    points: card,
                    stroke: card_stroke,
                },
                Shape::LineSegment {
                    points: row,
                    stroke: row_stroke,
                },
            ) => {
                assert_eq!(*card_stroke, Stroke::new(1.36, INK_2));
                assert_eq!(*row_stroke, Stroke::new(1.7, INK_2));
                assert!(((card[1] - card[0]).length() - 1.6).abs() < 0.001);
                for (card, row) in card.iter().zip(row) {
                    assert!((*card - center - (*row - center) * 0.8).length() < 0.001);
                }
            }
            _ => panic!("two link paths followed by two break marks"),
        }
    }
}

#[test]
fn busy_entrances_keep_a_centered_spinner_and_cannot_take_pointer_or_keyboard_focus() {
    for size in [16.0, 20.0] {
        let context = egui::Context::default();
        let bounds = row_bounds(row_rect());
        let paint = |ui: &mut egui::Ui| {
            busy(ui, Language::Ja, bounds, size, IDENTITY);
            false
        };
        frame(&context, 0.0, vec![], paint);
        let (_, output) = frame(&context, 0.1, vec![], paint);
        let spinner_bounds = Rect::from_center_size(bounds.center(), vec2(size, size));
        assert!(output.shapes.iter().any(|clipped| matches!(&clipped.shape,
            Shape::Path(path) if path.stroke.color == ColorMode::Solid(INK_2)
                && path.points.iter().all(|point| spinner_bounds.contains(*point))
        )));
        assert!(!output.shapes.iter().any(|clipped| matches!(&clipped.shape,
            Shape::LineSegment { stroke, .. } if (stroke.width - 1.7).abs() < 0.001
        )));
        for (time, events) in [
            (0.2, pointer(bounds.center(), PointerButton::Primary, true)),
            (0.3, pointer(bounds.center(), PointerButton::Primary, false)),
            (0.4, key(Key::Tab, true)),
            (0.5, key(Key::Tab, false)),
            (0.6, key(Key::Enter, true)),
        ] {
            let (clicked, output) = frame(&context, time, events, paint);
            assert!(!clicked);
            assert!(!output.platform_output.events.iter().any(|event| matches!(
                event,
                egui::output::OutputEvent::Clicked(_) | egui::output::OutputEvent::FocusGained(_)
            )));
        }
    }
}
