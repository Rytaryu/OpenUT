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
            preparation_advice: None,
            name: format!("VIVE Ultimate Tracker {}", index + 1),
            host: index == 0,
            serial: Some(("SYNTHETIC-", tail)),
            notice_tail: Some(tail),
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

fn advice_shapes(
    display: &openut_core::display::DisplayModel,
    width: f32,
    height: f32,
) -> Vec<egui::epaint::ClippedShape> {
    use crate::ui::view;

    let context = egui::Context::default();
    let mut fonts = egui::FontDefinitions::default();
    let regular = fonts.families[&egui::FontFamily::Proportional].clone();
    fonts.families.insert(super::fonts::bold_family(), regular);
    context.set_fonts(fonts);
    context.set_visuals(visuals());
    let view = view::window(display, 60);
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
    assert!(!context.tessellate(shapes.clone(), 1.0).is_empty());
    shapes
}

#[test]
fn delayed_identity_guidance_fits_its_row_without_overlapping_the_next_tracker() {
    use crate::ui::view;
    use openut_core::display::{DeviceRow, UserState};
    use openut_core::tracker::{HubNumber, TrackerLabel};

    let mut display = view::waiting();
    let first = DeviceRow {
        identify_stalled: true,
        label: TrackerLabel {
            hub_number: Some(HubNumber(1)),
            ..Default::default()
        },
        serial: None,
        connection: Connection::Dongle,
        battery: None,
        state: Some(UserState::Waiting),
        firmware: None,
        host: false,
    };
    let mut second = first.clone();
    second.identify_stalled = false;
    second.state = Some(UserState::Ok);
    second.label.hub_number = Some(HubNumber(2));
    display.devices = vec![first, second];
    for (width, height) in [(1000.0, 600.0), (1120.0, 640.0)] {
        let shapes = advice_shapes(&display, width, height);
        let guidance = advice_text(
            &shapes,
            "しばらく待っても変わらないときは、トラッカーの電源を入れ直してください",
        );
        let guidance = Rect::from_min_size(guidance.pos, guidance.galley.size());
        let status = text_bounds(&shapes, "準備中");
        let second = text_bounds(&shapes, "VIVE Ultimate Tracker 2");
        assert!(status.bottom() < guidance.top());
        assert!(guidance.bottom() < second.top());
        assert!(guidance.right() <= width);
    }
}

fn advice_text<'a>(
    shapes: &'a [egui::epaint::ClippedShape],
    text: &str,
) -> &'a egui::epaint::TextShape {
    let text = text.replace(['|', '\n'], "");
    let matches = shapes
        .iter()
        .filter_map(|clipped| match &clipped.shape {
            Shape::Text(shape) if shape.galley.text().replace('\n', "") == text => {
                let bounds = Rect::from_min_size(shape.pos, shape.galley.size());
                assert!(clipped.clip_rect.contains_rect(bounds), "clipped {text}");
                Some(shape)
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(matches.len(), 1, "advice must appear once: {text}");
    matches[0]
}

fn assert_advice_breakpoints(shape: &egui::epaint::TextShape, source: &str) {
    let ends = source
        .split(['|', '\n'])
        .scan(0, |total, segment| {
            *total += segment.len();
            Some(*total)
        })
        .collect::<Vec<_>>();
    let mut end = 0;
    for line in shape.galley.text().split('\n') {
        end += line.len();
        assert!(
            ends.contains(&end),
            "wrapped inside an advice segment: {line}"
        );
    }
    assert!(!shape.galley.text().contains('|'));
}

#[test]
fn connection_advice_uses_the_panel_and_only_approved_breakpoints_at_supported_sizes() {
    use crate::ui::view;
    use openut_core::display::ConnectionAdvice;

    for advice in [
        ConnectionAdvice::PowerOn,
        ConnectionAdvice::Retry,
        ConnectionAdvice::FirstPair,
        ConnectionAdvice::FirstPairHub,
        ConnectionAdvice::Reconnect,
        ConnectionAdvice::Pair,
        ConnectionAdvice::UnknownHost,
    ] {
        for (width, height) in [(1000.0, 600.0), (1120.0, 640.0)] {
            let mut display = view::waiting();
            display.connection_advice = Some(advice);
            let view = view::window(&display, 60);
            assert!(view.line.is_some());
            assert!(view.notices.is_empty());
            let shapes = advice_shapes(&display, width, height);
            let headline = advice_text(&shapes, advice.headline());
            let action = advice_text(&shapes, advice.action());
            assert_advice_breakpoints(headline, advice.headline());
            assert_advice_breakpoints(action, advice.action());
            let headline_bounds = Rect::from_min_size(headline.pos, headline.galley.size());
            let action_bounds = Rect::from_min_size(action.pos, action.galley.size());
            assert!(headline_bounds.bottom() < action_bounds.top());
            for bounds in [headline_bounds, action_bounds] {
                assert!(bounds.left() >= 208.0 && bounds.right() <= width - 338.0);
                assert!(bounds.top() >= 30.0 && bounds.bottom() <= 98.0);
            }
            let heading_font = &headline.galley.job.sections[0].format.font_id;
            let action_font = &action.galley.job.sections[0].format.font_id;
            assert_eq!(heading_font.size, 16.0);
            assert_eq!(heading_font.family, super::fonts::bold_family());
            assert_eq!(action_font.size, 14.0);
            assert_eq!(action_font.family, egui::FontFamily::Proportional);
            if advice == ConnectionAdvice::Pair {
                assert!(
                    action
                        .galley
                        .text()
                        .split('\n')
                        .any(|line| line.contains("電源ボタンを2秒長押ししてください"))
                );
            }
        }
    }
}

#[test]
fn retry_notice_keeps_both_action_lines_inside_its_card() {
    use crate::ui::view;
    use openut_core::display::{ConnectionAdvice, FaultRow, Line};
    use openut_core::rules::{RuleId, Step};
    use openut_core::tracker::TrackerLabel;
    for (width, height) in [(1000.0, 600.0), (1120.0, 640.0)] {
        let mut display = view::waiting();
        let fault = FaultRow {
            rule: RuleId::R4,
            step: Step::Raised,
            target: TrackerLabel::default(),
            host: None,
            repetitions: 1,
        };
        display.overall = openut_core::display::Overall::Fault;
        display.line = Some(Line::Fault(fault.clone()));
        display.faults = vec![fault];
        display.connection_advice = Some(ConnectionAdvice::Retry);
        let shapes = advice_shapes(&display, width, height);
        let headline = advice_text(&shapes, ConnectionAdvice::Retry.headline());
        let action = advice_text(&shapes, ConnectionAdvice::Retry.action());
        assert!(action.galley.rows.len() >= 2);
        let bounds = Rect::from_min_size(headline.pos, headline.galley.size())
            .union(Rect::from_min_size(action.pos, action.galley.size()));
        assert!(
            shapes.iter().any(|shape| matches!(&shape.shape,
                Shape::Rect(rect) if rect.fill == PANEL && rect.rect.contains_rect(bounds)
                    && (rect.rect.width() - (width - 40.0)).abs() <= 0.01
            )),
            "the complete retry instruction must fit inside its notice card"
        );
        assert_advice_breakpoints(action, ConnectionAdvice::Retry.action());
    }
}

#[test]
fn connection_advice_with_r4_keeps_the_fault_panel_and_one_last_waiting_notice() {
    use crate::ui::view;
    use openut_core::display::{ConnectionAdvice, FaultRow, Line, Overall};
    use openut_core::rules::{RuleId, Step};
    use openut_core::tracker::TrackerLabel;

    for (width, height) in [(1000.0, 600.0), (1120.0, 640.0)] {
        let mut display = view::waiting();
        let fault = FaultRow {
            rule: RuleId::R4,
            step: Step::Raised,
            target: TrackerLabel::default(),
            host: None,
            repetitions: 1,
        };
        display.overall = Overall::Fault;
        display.line = Some(Line::Fault(fault.clone()));
        display.faults = vec![fault];
        display.connection_advice = Some(ConnectionAdvice::UnknownHost);
        let view = view::window(&display, 60);
        assert_eq!(view.notices.len(), 1);
        assert_eq!(view.notices[0].tone, Some(Overall::Waiting));
        let shapes = advice_shapes(&display, width, height);
        let fault = text_bounds(&shapes, &view.line.as_ref().unwrap().headline);
        let headline = advice_text(&shapes, ConnectionAdvice::UnknownHost.headline());
        let action = advice_text(&shapes, ConnectionAdvice::UnknownHost.action());
        let headline_bounds = Rect::from_min_size(headline.pos, headline.galley.size());
        let action_bounds = Rect::from_min_size(action.pos, action.galley.size());
        assert!(fault.bottom() < headline_bounds.top());
        assert!(headline_bounds.left() >= 64.0);
        assert!(action_bounds.right() <= width - 20.0);
        assert_eq!(headline_bounds.top(), action_bounds.top());
        assert_eq!(headline.galley.job.sections[0].format.font_id.size, 14.0);
        assert_eq!(action.galley.job.sections[0].format.font_id.size, 14.0);
        assert_eq!(
            style::notice(view.notices[0].tone, false).0,
            DeviceTone::Waiting
        );
        assert_advice_breakpoints(headline, ConnectionAdvice::UnknownHost.headline());
        assert_advice_breakpoints(action, ConnectionAdvice::UnknownHost.action());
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
fn integrated_controls_follow_permissions_and_dispatch_only_visible_entries() {
    use openut_command::{FeatureSet, Operation};
    use openut_runtime::power::{PowerAction, PowerState, PowerView};
    use openut_runtime::{ConnId, Slot};

    for mask in 0..8 {
        let operations: Vec<_> = [Operation::Pairing, Operation::Setup, Operation::Power]
            .into_iter()
            .enumerate()
            .filter_map(|(index, operation)| (mask & (1 << index) != 0).then_some(operation))
            .collect();
        let features = FeatureSet::all().restricted_to(&operations);
        let pairing_visible = features.contains(Operation::Pairing);
        let setup_visible = features.contains(Operation::Setup);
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
            let power_visible = features.contains(Operation::Power);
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
                            pairing_visible.then_some(PairingControls {
                                open_available: true,
                                unpair_actions: &unpair,
                            }),
                            setup_visible,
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
            let find_text = |text: &str| {
                shapes.iter().find_map(|shape| match &shape.shape {
                    Shape::Text(shape) if shape.galley.text() == text => {
                        Some(Rect::from_min_size(shape.pos, shape.galley.size()).center())
                    }
                    _ => None,
                })
            };
            let pair_at = find_text("新規ペアリング");
            let setup_at = find_text("設定の開始");
            assert_eq!(pair_at.is_some(), pairing_visible);
            assert_eq!(setup_at.is_some(), setup_visible);
            assert_eq!(
                find_text("トラッカーのペアリング").is_some(),
                pairing_visible
            );
            assert_eq!(
                find_text("トラッカーのセットアップ").is_some(),
                setup_visible
            );
            let all_off = shapes.iter().find_map(|shape| match &shape.shape {
                Shape::Text(t) if t.galley.text() == "すべてオフにする" => {
                    Some(Rect::from_min_size(t.pos, t.galley.size()).center())
                }
                _ => None,
            });
            assert_eq!(all_off.is_some(), power_visible, "{features:?}");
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
            if let Some(at) = pair_at {
                assert!(matches!(
                    click(at).0,
                    Some(Action::Pairing(PairingAction::Open))
                ));
            }
            if let Some(at) = setup_at {
                assert!(matches!(click(at).0, Some(Action::Setup)));
            }
            let settings_at = shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    Shape::Path(shape)
                        if shape.points.len() == 32 && (shape.stroke.width - 1.6).abs() < 0.01 =>
                    {
                        Some(Rect::from_points(&shape.points).center())
                    }
                    _ => None,
                })
                .expect("settings gear remains available");
            assert!(matches!(click(settings_at).0, Some(Action::Settings)));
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
            if pairing_visible {
                let menu_at = text_bounds(&shapes, "…").center();
                click(menu_at);
                let (_, menu) = frame(vec![]);
                let unpair_at = text_bounds(&menu, "ペアリングを解除").center();
                assert!(matches!(
                    click(unpair_at).0,
                    Some(Action::Pairing(PairingAction::Unpair { .. }))
                ));
            } else {
                assert!(find_text("…").is_none());
            }
        }
    }
}
