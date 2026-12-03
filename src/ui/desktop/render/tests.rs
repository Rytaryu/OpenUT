use super::*;
use openut_core::tracker::Serial;
use openut_runtime::pairing::UnpairKind;
use openut_runtime::{Slot, SlotRev};

fn fixture() -> (WindowView<'static>, Vec<Option<PairingAction>>) {
    use crate::ui::view::StatusValue;
    use openut_core::display::Overall;

    let mut view = WindowView {
        overall: Overall::Ok,
        line: None,
        notices: Vec::new(),
        dongle: StatusValue {
            text: "接続済み",
            tone: Some(DeviceTone::Ok),
        },
        map: StatusValue {
            text: "準備完了",
            tone: Some(DeviceTone::Ok),
        },
        calibration: StatusValue {
            text: "校正完了",
            tone: Some(DeviceTone::Ok),
        },
        devices: Vec::new(),
        count: None,
        greyed: false,
        pick_folder: false,
    };
    for (index, tail) in ["0001", "0002", "0003"].into_iter().enumerate() {
        view.devices.push(DeviceView {
            name: format!("VIVE Ultimate Tracker {}", index + 1),
            host: index == 0,
            serial: Some(("SYNTHETIC-", tail)),
            status: "追跡中",
            tone: DeviceTone::Ok,
            connection: Connection::Dongle,
            battery: None,
            firmware: Some("synthetic-1.0"),
        });
    }
    view.count = Some("3台が接続されています（全3台）".to_owned());
    let actions = (0..3)
        .map(|index| {
            Some(PairingAction::Unpair {
                slot: Slot::new(index).unwrap(),
                rev: SlotRev(1),
                kind: UnpairKind::Named(Serial(format!("SYNTHETIC-000{}", index + 1))),
            })
        })
        .collect();
    (view, actions)
}

fn text_bounds(shapes: &[egui::epaint::ClippedShape], text: &str) -> Rect {
    shapes
        .iter()
        .find_map(|clipped| match &clipped.shape {
            Shape::Text(shape) if shape.galley.text() == text => {
                let bounds = Rect::from_min_size(shape.pos, shape.galley.size());
                assert!(clipped.clip_rect.contains_rect(bounds), "clipped {text}");
                Some(bounds)
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("missing {text}"))
}

#[test]
fn three_tracker_rows_keep_text_and_dividers_apart_with_pairing_actions() {
    for width in [1000.0, 1120.0] {
        let context = egui::Context::default();
        let mut fonts = egui::FontDefinitions::default();
        let regular = fonts.families[&egui::FontFamily::Proportional].clone();
        fonts.families.insert(super::fonts::bold_family(), regular);
        context.set_fonts(fonts);
        context.set_visuals(visuals());
        let (view, actions) = fixture();
        let mut output = None;
        for frame in 0..2 {
            let mut rendered = context.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 640.0))),
                    time: Some(frame as f64),
                    ..Default::default()
                },
                |ui| {
                    draw(
                        ui,
                        &view,
                        None,
                        None,
                        Some(PairingControls {
                            open_available: true,
                            unpair_actions: &actions,
                        }),
                        false,
                        None,
                    );
                },
            );
            rendered.textures_delta.clear();
            output = Some(rendered);
        }
        let output = output.unwrap();
        let mut dividers = output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                Shape::LineSegment { points, stroke }
                    if points[0].y == points[1].y
                        && points[1].x - points[0].x > 700.0
                        && stroke.color == LINE =>
                {
                    Some(points[0].y)
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        dividers.sort_by(f32::total_cmp);
        assert_eq!(dividers.len(), 3);
        assert!(dividers.windows(2).all(|pair| pair[1] - pair[0] >= 60.0));
        assert!(text_bounds(&output.shapes, "アクション").is_positive());
        for index in 0..3 {
            let name = text_bounds(
                &output.shapes,
                &format!("VIVE Ultimate Tracker {}", index + 1),
            );
            let serial = text_bounds(&output.shapes, &format!("SYNTHETIC-000{}", index + 1));
            assert!(name.top() > dividers[index]);
            assert!(serial.top() >= name.bottom());
            if let Some(next) = dividers.get(index + 1) {
                assert!(serial.bottom() < *next, "serial crosses the next divider");
            }
        }
        assert_eq!(
            output
                .shapes
                .iter()
                .filter(|clipped| matches!(
                    &clipped.shape, Shape::Text(shape) if shape.galley.text() == "…"
                ))
                .count(),
            3
        );
        let primitives = context.tessellate(output.shapes, output.pixels_per_point);
        assert!(!primitives.is_empty());
    }
}
