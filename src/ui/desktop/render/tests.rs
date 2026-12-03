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
fn connection_advice_wraps_below_faults_at_minimum_and_normal_window_sizes() {
    use crate::ui::view;
    use openut_core::display::{ConnectionAdvice, FaultRow, Line, Overall};
    use openut_core::rules::{RuleId, Step};
    use openut_core::tracker::{HubNumber, TrackerLabel};

    for advice in [
        ConnectionAdvice::Reconnect,
        ConnectionAdvice::Pair,
        ConnectionAdvice::UnknownHost,
    ] {
        for (width, height) in [(1000.0, 600.0), (1120.0, 640.0)] {
            let context = egui::Context::default();
            let mut fonts = egui::FontDefinitions::default();
            let regular = fonts.families[&egui::FontFamily::Proportional].clone();
            fonts.families.insert(super::fonts::bold_family(), regular);
            context.set_fonts(fonts);
            context.set_visuals(visuals());
            let fault = |rule| FaultRow {
                rule,
                step: Step::Raised,
                target: TrackerLabel {
                    hub_number: Some(HubNumber(2)),
                    serial_tail: Some("A001".into()),
                    host: false,
                },
                host: None,
                repetitions: 1,
            };
            let mut display = view::waiting();
            display.overall = Overall::Fault;
            display.line = Some(Line::Fault(fault(RuleId::R1)));
            display.faults = vec![fault(RuleId::R1), fault(RuleId::R4)];
            display.connection_advice = Some(advice);
            let view = view::window(&display, 60);
            let mut shapes = Vec::new();
            for frame in 0..2 {
                let mut output = context.run_ui(
                    egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, height))),
                        time: Some(frame as f64),
                        ..Default::default()
                    },
                    |ui| {
                        draw(ui, &view, None, None, None, false, None);
                    },
                );
                output.textures_delta.clear();
                shapes = output.shapes;
            }
            let primary = text_bounds(&shapes, &view.line.as_ref().unwrap().headline);
            let secondary = text_bounds(&shapes, &view.notices[0].headline);
            let advice = text_bounds(&shapes, &view.notices[1].headline);
            assert!(primary.bottom() < secondary.top());
            assert!(secondary.bottom() < advice.top());
            assert!(advice.left() >= 64.0 && advice.right() <= width - 20.0);
            assert!(advice.bottom() < height);
            assert_eq!(
                shapes
                    .iter()
                    .filter(|clipped| matches!(
                        &clipped.shape,
                        Shape::Text(shape) if shape.galley.text() == view.notices[1].headline
                    ))
                    .count(),
                1
            );
            assert!(!context.tessellate(shapes, 1.0).is_empty());
        }
    }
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

#[test]
fn integrated_trial_controls_follow_scope_and_dispatch_the_clicked_entry() {
    use openut::run::Trial;
    use openut_runtime::power::{PowerAction, PowerState, PowerView};
    use openut_runtime::{ConnId, Slot};

    for trial in [Trial::K4, Trial::K5, Trial::K6, Trial::W14, Trial::Mvp] {
        for width in [1000.0, 1120.0] {
            let context = egui::Context::default();
            let mut fonts = egui::FontDefinitions::default();
            let regular = fonts.families[&egui::FontFamily::Proportional].clone();
            fonts.families.insert(super::fonts::bold_family(), regular);
            context.set_fonts(fonts);
            context.set_visuals(visuals());
            let (window, unpair) = fixture();
            let power = PowerView {
                slots: [PowerState::Idle; 5],
                all_off_enabled: true,
                failures: [false; 5],
                blocked: None,
            };
            let actions = (0..3)
                .map(|slot| {
                    Some(PowerAction::Off {
                        slot: Slot::new(slot).unwrap(),
                        conn: ConnId(slot as u64 + 1),
                    })
                })
                .collect::<Vec<_>>();
            let power_visible = trial.scope().operation_scope().power;
            let frame = |events| {
                let mut action = None;
                let mut output = context.run_ui(
                    egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 600.0))),
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        action = draw(
                            ui,
                            &window,
                            None,
                            None,
                            Some(PairingControls {
                                open_available: true,
                                unpair_actions: &unpair,
                            }),
                            true,
                            power_visible.then_some(PowerControls {
                                view: &power,
                                row_actions: &actions,
                            }),
                        );
                    },
                );
                output.textures_delta.clear();
                (action, output.shapes)
            };
            frame(vec![]);
            let (_, shapes) = frame(vec![]);
            let pair_at = text_bounds(&shapes, "新規ペアリング").center();
            let setup_at = text_bounds(&shapes, "設定の開始").center();
            let all_off = shapes.iter().find_map(|shape| match &shape.shape {
                Shape::Text(t) if t.galley.text() == "すべてオフにする" => {
                    Some(Rect::from_min_size(t.pos, t.galley.size()).center())
                }
                _ => None,
            });
            assert_eq!(all_off.is_some(), power_visible, "{trial:?}");
            let mut dividers = shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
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
            for index in 0..3 {
                let name = text_bounds(&shapes, &format!("VIVE Ultimate Tracker {}", index + 1));
                let serial = text_bounds(&shapes, &format!("SYNTHETIC-000{}", index + 1));
                assert!(name.top() > dividers[index] && serial.top() >= name.bottom());
                assert!(serial.bottom() < dividers.get(index + 1).copied().unwrap_or(600.0));
            }
            let click = |at| {
                frame(vec![]);
                let pointer = |pressed| {
                    vec![
                        egui::Event::PointerMoved(at),
                        egui::Event::PointerButton {
                            pos: at,
                            button: egui::PointerButton::Primary,
                            pressed,
                            modifiers: egui::Modifiers::NONE,
                        },
                    ]
                };
                frame(pointer(true));
                frame(pointer(false))
            };
            assert!(matches!(
                click(pair_at).0,
                Some(Action::Pairing(PairingAction::Open))
            ));
            assert!(matches!(click(setup_at).0, Some(Action::Setup)));
            assert!(matches!(
                click(pos2(width - 46.0, pair_at.y)).0,
                Some(Action::Settings)
            ));
            if let Some(at) = all_off {
                assert!(matches!(
                    click(at).0,
                    Some(Action::Power(PowerAction::AllOff))
                ));
                let power_at = shapes
                    .iter()
                    .find_map(|shape| match &shape.shape {
                        Shape::LineSegment { points, stroke }
                            if points[0].x == points[1].x
                                && (points[1].y - points[0].y - 7.0).abs() < 0.01
                                && (stroke.width - 1.7).abs() < 0.01 =>
                        {
                            Some(points[0])
                        }
                        _ => None,
                    })
                    .expect("row power button");
                assert!(
                    matches!(click(power_at).0,Some(Action::Power(PowerAction::Off{slot,..})) if slot.index()==0)
                );
            }
            let menu_at = text_bounds(&shapes, "…").center();
            click(menu_at);
            let (_, menu) = frame(vec![]);
            let unpair_at = text_bounds(&menu, "ペアリングを解除").center();
            assert!(matches!(
                click(unpair_at).0,
                Some(Action::Pairing(PairingAction::Unpair { .. }))
            ));
        }
    }
}
