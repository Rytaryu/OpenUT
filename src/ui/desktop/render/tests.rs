use super::*;
use openut::text::connection_advice;
use openut_core::tracker::{HubNumber, Serial};
use openut_runtime::pairing::UnpairKind;
use openut_runtime::{Slot, SlotRev};

fn fixture() -> (WindowView<'static>, Vec<Option<PairingAction>>) {
    use crate::ui::view::StatusValue;
    use openut_core::display::Overall;

    let mut view = WindowView {
        language: Language::Ja,
        integrated: true,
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
            row_advice: None,
            name: format!("VIVE Ultimate Tracker {}", index + 1),
            number: Some(HubNumber(index as u16 + 1)),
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

fn unpair_icon_centers(shapes: &[egui::epaint::ClippedShape]) -> Vec<Pos2> {
    let links = shapes
        .iter()
        .filter_map(|clipped| match &clipped.shape {
            Shape::Path(path)
                if path.points.len() == 19 && (path.stroke.width - 1.7).abs() < 0.001 =>
            {
                Some(Rect::from_points(&path.points))
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(links.len() % 2, 0, "two halves per unlink icon");
    links
        .as_chunks::<2>()
        .0
        .iter()
        .map(|halves| halves[0].union(halves[1]).center())
        .collect()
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
    let view = view::window(Language::Ja, display, 60);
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
        position_estimated: false,
        standby: false,
        tracking_loss_ms: None,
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
            "しばらく|待っても|準備中の|ままなら、|トラッカーの|電源ボタンで|入れ直してください",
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

fn tracker_shapes(
    view: &WindowView<'_>,
    actions: &[Option<PairingAction>],
    width: f32,
    with_actions: bool,
) -> Vec<egui::epaint::ClippedShape> {
    let context = egui::Context::default();
    let mut fonts = egui::FontDefinitions::default();
    let regular = fonts.families[&egui::FontFamily::Proportional].clone();
    fonts.families.insert(super::fonts::bold_family(), regular);
    if let (Ok(regular), Ok(bold)) = (
        std::fs::read("/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc"),
        std::fs::read("/usr/share/fonts/opentype/noto/NotoSansCJK-Bold.ttc"),
    ) {
        for (name, bytes, family) in [
            ("test regular", regular, egui::FontFamily::Proportional),
            ("test bold", bold, super::fonts::bold_family()),
        ] {
            fonts.font_data.insert(
                name.into(),
                std::sync::Arc::new(egui::FontData::from_owned(bytes)),
            );
            fonts.families.insert(family, vec![name.into()]);
        }
    }
    context.set_fonts(fonts);
    context.set_visuals(visuals());
    let mut shapes = Vec::new();
    for frame in 0..2 {
        let mut output = context.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 600.0))),
                time: Some(frame as f64),
                ..Default::default()
            },
            |ui| {
                draw(
                    ui,
                    view,
                    None,
                    None,
                    with_actions.then_some(PairingControls {
                        open_available: true,
                        unpair_controls: &unpair_controls(actions),
                    }),
                    false,
                    None,
                );
            },
        );
        output.textures_delta.clear();
        shapes = output.shapes;
    }
    shapes
}

fn row_advice_band(shapes: &[egui::epaint::ClippedShape]) -> Rect {
    shapes
        .iter()
        .find_map(|clipped| match &clipped.shape {
            Shape::Rect(shape) if shape.fill == PANEL_2 => Some(shape.rect),
            _ => None,
        })
        .expect("row advice band")
}

#[test]
fn disconnected_standby_keeps_a_bright_name_and_a_crescent_beside_its_status() {
    let (mut view, actions) = fixture();
    let first = &mut view.devices[0];
    first.host = false;
    first.connection = Connection::Disconnected;
    first.tone = DeviceTone::Standby;
    first.status = "電源オフ";
    first.row_advice = Some(ActionText {
        headline: String::new(),
        action: Some("トラッカーの|電源ボタンを押して、|電源を入れてください".to_owned()),
        tone: None,
    });
    for width in [1000.0, 1120.0] {
        for with_actions in [false, true] {
            let shapes = tracker_shapes(&view, &actions, width, with_actions);
            let name = advice_text(&shapes, "VIVE Ultimate Tracker 1");
            let status = advice_text(&shapes, "電源オフ");
            for text in [name, status] {
                assert!(
                    text.galley
                        .job
                        .sections
                        .iter()
                        .all(|s| s.format.color == INK)
                );
            }
            let crescent = shapes
                .iter()
                .find_map(|clipped| match &clipped.shape {
                    Shape::Circle(shape)
                        if shape.fill == INK_2 && (shape.radius - 12.0 * 0.42).abs() < 0.01 =>
                    {
                        Some(shape)
                    }
                    _ => None,
                })
                .expect("standby crescent");
            assert!(shapes.iter().any(|clipped| matches!(
                &clipped.shape,
                Shape::Circle(shape)
                    if shape.fill == PANEL
                        && (shape.radius - 12.0 * 0.33).abs() < 0.01
                        && (shape.center - crescent.center - vec2(2.4, -1.92)).length() < 0.01
            )));
            let band = row_advice_band(&shapes);
            let action = advice_text(
                &shapes,
                "トラッカーの|電源ボタンを押して、|電源を入れてください",
            );
            let bounds = Rect::from_min_size(action.pos, action.galley.size());
            assert!(band.contains_rect(bounds));
            assert_eq!(band.left(), name.pos.x);
            assert_eq!(band.height(), 28.0);
            assert_eq!(band.right(), width - 148.0);
            assert!(bounds.bottom() < text_bounds(&shapes, "VIVE Ultimate Tracker 2").top());
        }
    }
}

#[test]
fn loss_duration_band_wraps_without_moving_the_first_row_actions_or_clipping_the_next_row() {
    const ACTION: &str = "カメラが|隠れていないか、|周りが|暗くないかを|確認してください";
    for width in [1000.0, 1120.0] {
        let (mut view, actions) = fixture();
        let baseline = tracker_shapes(&view, &actions, width, true);
        let first_unpair = unpair_icon_centers(&baseline)[0];
        for duration in ["1分", "59分", "1時間35分", "5124095576030時間25分"] {
            let source = format!("トラッキングが|{duration}|止まっています");
            view.devices[0].status = "同期中";
            view.devices[0].tone = DeviceTone::Waiting;
            view.devices[0].row_advice = Some(ActionText {
                headline: source.clone(),
                action: Some(ACTION.to_owned()),
                tone: None,
            });
            let shapes = tracker_shapes(&view, &actions, width, true);
            let band = row_advice_band(&shapes);
            let headline = advice_text(&shapes, &source);
            let action = advice_text(&shapes, ACTION);
            assert_advice_breakpoints(headline, &source);
            assert_advice_breakpoints(action, ACTION);
            for text in [headline, action] {
                let bounds = Rect::from_min_size(text.pos, text.galley.size());
                assert!(band.contains_rect(bounds));
                assert_eq!(text.galley.job.sections[0].format.font_id.size, 14.0);
            }
            assert_eq!(
                headline.galley.job.sections[0].format.font_id.family,
                super::fonts::bold_family()
            );
            assert_eq!(
                action.galley.job.sections[0].format.font_id.family,
                egui::FontFamily::Proportional
            );
            assert!(band.bottom() < text_bounds(&shapes, "VIVE Ultimate Tracker 2").top());
            assert_eq!(unpair_icon_centers(&shapes)[0], first_unpair);
            if headline.pos.y == action.pos.y {
                assert!(headline.pos.x + headline.galley.size().x + 16.0 <= action.pos.x + 0.01);
            } else {
                assert!(headline.pos.y + headline.galley.size().y <= action.pos.y);
            }
        }
    }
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
            let view = view::window(Language::Ja, &display, 60);
            assert!(view.line.is_some());
            assert!(view.notices.is_empty());
            let shapes = advice_shapes(&display, width, height);
            let headline = advice_text(&shapes, connection_advice(Language::Ja, advice).0);
            let action = advice_text(&shapes, connection_advice(Language::Ja, advice).1);
            assert_advice_breakpoints(headline, connection_advice(Language::Ja, advice).0);
            assert_advice_breakpoints(action, connection_advice(Language::Ja, advice).1);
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
        let headline = advice_text(
            &shapes,
            connection_advice(Language::Ja, ConnectionAdvice::Retry).0,
        );
        let action = advice_text(
            &shapes,
            connection_advice(Language::Ja, ConnectionAdvice::Retry).1,
        );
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
        assert_advice_breakpoints(
            action,
            connection_advice(Language::Ja, ConnectionAdvice::Retry).1,
        );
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
        let view = view::window(Language::Ja, &display, 60);
        assert_eq!(view.notices.len(), 1);
        assert_eq!(view.notices[0].tone, Some(Overall::Waiting));
        let shapes = advice_shapes(&display, width, height);
        let fault = text_bounds(&shapes, &view.line.as_ref().unwrap().headline);
        let headline = advice_text(
            &shapes,
            connection_advice(Language::Ja, ConnectionAdvice::UnknownHost).0,
        );
        let action = advice_text(
            &shapes,
            connection_advice(Language::Ja, ConnectionAdvice::UnknownHost).1,
        );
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
        assert_advice_breakpoints(
            headline,
            connection_advice(Language::Ja, ConnectionAdvice::UnknownHost).0,
        );
        assert_advice_breakpoints(
            action,
            connection_advice(Language::Ja, ConnectionAdvice::UnknownHost).1,
        );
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
                            unpair_controls: &unpair_controls(&actions),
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
        assert_eq!(unpair_icon_centers(&output.shapes).len(), 3);
        assert!(!output.shapes.iter().any(|clipped| matches!(
            &clipped.shape,
            Shape::Text(shape) if ["…", "その他の操作"].contains(&shape.galley.text())
        )));
        let primitives = context.tessellate(output.shapes, output.pixels_per_point);
        assert!(!primitives.is_empty());
    }
}

#[test]
fn integrated_action_column_stays_96_pixels_without_actions_or_trackers_and_log_watch_hides_it() {
    use crate::ui::view;
    use openut_core::display::{DeviceRow, UserState};
    use openut_core::tracker::{HubNumber, TrackerLabel};

    for width in [1000.0, 1120.0] {
        for count in [0, 3] {
            let mut display = view::waiting();
            display.devices = (0..count)
                .map(|index| DeviceRow {
                    identify_stalled: false,
                    position_estimated: false,
                    standby: false,
                    tracking_loss_ms: None,
                    label: TrackerLabel {
                        hub_number: Some(HubNumber(index + 1)),
                        ..Default::default()
                    },
                    serial: None,
                    connection: Connection::Dongle,
                    battery: None,
                    state: Some(UserState::Waiting),
                    firmware: None,
                    host: false,
                })
                .collect();
            let actions = vec![None; usize::from(count)];
            for integrated in [false, true] {
                let view = if integrated {
                    view::trial_window_with_tail_length(Language::Ja, &display, 60, 4)
                } else {
                    view::window(Language::Ja, &display, 60)
                };
                for pairing_visible in [false, true] {
                    if !integrated && pairing_visible {
                        continue;
                    }
                    let shapes = tracker_shapes(&view, &actions, width, pairing_visible);
                    let action_heading = shapes.iter().find_map(|clipped| match &clipped.shape {
                        Shape::Text(shape) if shape.galley.text() == "アクション" => {
                            Some(shape.pos)
                        }
                        _ => None,
                    });
                    assert_eq!(action_heading.is_some(), integrated);
                    assert!(unpair_icon_centers(&shapes).is_empty());
                    let row_right = shapes
                        .iter()
                        .find_map(|clipped| match &clipped.shape {
                            Shape::LineSegment { points, stroke }
                                if points[0].y == points[1].y
                                    && points[1].x - points[0].x > 700.0
                                    && stroke.color == LINE =>
                            {
                                Some(points[1].x)
                            }
                            _ => None,
                        })
                        .expect("tracker table divider, including an empty placeholder row");
                    let status_x = text_bounds(&shapes, "状態").left();
                    assert_eq!(
                        status_x,
                        row_right - 416.0 - if integrated { 96.0 } else { 0.0 }
                    );
                    assert_eq!(text_bounds(&shapes, "バッテリー").left(), status_x + 128.0);
                    assert_eq!(
                        text_bounds(&shapes, "ファームウェア").left(),
                        status_x + 248.0
                    );
                    if let Some(heading) = action_heading {
                        assert_eq!(heading.x, row_right - 96.0);
                    }
                }
            }
        }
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
                identifying: [false; 5],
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
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 640.0))),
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
                                unpair_controls: &unpair_controls(&unpair),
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
            assert!(find_text("アクション").is_some());
            assert_eq!(text_bounds(&shapes, "状態").left(), width - 548.0);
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
            let unpair_at = unpair_icon_centers(&shapes);
            assert_eq!(unpair_at.len(), if pairing_visible { 3 } else { 0 });
            assert!(find_text("…").is_none());
            assert!(find_text("その他の操作").is_none());
            for (index, at) in unpair_at.into_iter().enumerate() {
                match click(at).0 {
                    Some(Action::Pairing(action)) => {
                        assert_eq!(action, *unpair[index].as_ref().unwrap())
                    }
                    _ => panic!("one click must dispatch this row's unpair action"),
                }
                assert!(frame(vec![]).0.is_none(), "the action must not repeat");
            }
        }
    }
}

#[test]
fn row_unpair_dispatches_the_matching_identity_and_preserves_empty_cells_and_power_positions() {
    use openut_runtime::ConnId;
    use openut_runtime::power::{PowerAction, PowerState, PowerView};

    for width in [1000.0, 1120.0] {
        for power_visible in [false, true] {
            let context = egui::Context::default();
            let mut fonts = egui::FontDefinitions::default();
            let regular = fonts.families[&egui::FontFamily::Proportional].clone();
            fonts.families.insert(super::fonts::bold_family(), regular);
            context.set_fonts(fonts);
            context.set_visuals(visuals());
            let (window, _) = fixture();
            let unpair = [
                Some(PairingAction::Unpair {
                    slot: Slot::new(2).unwrap(),
                    rev: SlotRev(11),
                    kind: UnpairKind::Named(Serial("SYNTHETIC-UNPAIR".to_owned())),
                }),
                None,
                Some(PairingAction::Unpair {
                    slot: Slot::new(4).unwrap(),
                    rev: SlotRev(33),
                    kind: UnpairKind::Unnamed,
                }),
            ];
            let power = PowerView {
                identifying: [false; 5],
                slots: [PowerState::Idle; Slot::COUNT],
                all_off_enabled: true,
                failures: [false; Slot::COUNT],
                blocked: None,
            };
            let power_actions = (0..3)
                .map(|index| {
                    Some(PowerAction::Off {
                        slot: Slot::new(index).unwrap(),
                        conn: ConnId(100 + u64::from(index)),
                    })
                })
                .collect::<Vec<_>>();
            let frame = |unpair_actions: &[Option<PairingAction>], events| {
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
                                unpair_controls: &unpair_controls(unpair_actions),
                            }),
                            false,
                            power_visible.then_some(PowerControls {
                                view: &power,
                                row_actions: &power_actions,
                            }),
                        );
                    },
                );
                output.textures_delta.clear();
                (action, output.shapes)
            };
            let pointer = |at, pressed| {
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
            frame(&unpair, vec![]);
            let (_, shapes) = frame(&unpair, vec![]);
            let icons = unpair_icon_centers(&shapes);
            assert_eq!(icons.len(), 2, "an actionless row has no unpair glyph");
            let dividers = shapes
                .iter()
                .filter_map(|clipped| match &clipped.shape {
                    Shape::LineSegment { points, stroke }
                        if points[0].y == points[1].y
                            && points[1].x - points[0].x > 700.0
                            && stroke.color == LINE =>
                    {
                        Some(points[1])
                    }
                    _ => None,
                })
                .collect::<Vec<_>>();
            assert_eq!(dividers.len(), 3);
            for (at, index) in icons.iter().zip([0, 2]) {
                assert_eq!(at.x, dividers[index].x - 52.0 + 16.0);
                assert!(at.y > dividers[index].y);
                assert!(frame(&unpair, pointer(*at, true)).0.is_none());
                match frame(&unpair, pointer(*at, false)).0 {
                    Some(Action::Pairing(action)) => {
                        assert_eq!(action, *unpair[index].as_ref().unwrap())
                    }
                    _ => panic!("a single click must dispatch the complete row identity"),
                }
                assert!(frame(&unpair, vec![]).0.is_none());
            }
            let empty_at = pos2(icons[0].x, (icons[0].y + icons[1].y) / 2.0);
            assert!(frame(&unpair, pointer(empty_at, true)).0.is_none());
            assert!(frame(&unpair, pointer(empty_at, false)).0.is_none());

            if power_visible {
                let power_centers = |shapes: &[egui::epaint::ClippedShape]| {
                    shapes
                        .iter()
                        .filter_map(|clipped| match &clipped.shape {
                            Shape::LineSegment { points, stroke }
                                if points[0].x == points[1].x
                                    && (points[1].y - points[0].y - 7.0).abs() < 0.01
                                    && (stroke.width - 1.7).abs() < 0.01 =>
                            {
                                Some(points[0] + vec2(0.0, 7.0))
                            }
                            _ => None,
                        })
                        .collect::<Vec<_>>()
                };
                let power_at = power_centers(&shapes);
                assert_eq!(power_at.len(), 3);
                let (_, without_unpair) = frame(&[None, None, None], vec![]);
                assert_eq!(power_centers(&without_unpair), power_at);
                for (index, at) in power_at.into_iter().enumerate() {
                    assert_eq!(at.x, dividers[index].x - 80.0);
                    assert!(frame(&unpair, pointer(at, true)).0.is_none());
                    match frame(&unpair, pointer(at, false)).0 {
                        Some(Action::Power(action)) => {
                            assert_eq!(action, power_actions[index].unwrap())
                        }
                        _ => panic!("the power cell must retain its own action"),
                    }
                    assert!(frame(&unpair, vec![]).0.is_none());
                }
            }
        }
    }
}

fn unpair_controls(actions: &[Option<PairingAction>]) -> Vec<UnpairControl> {
    actions.iter().cloned().map(UnpairControl::from).collect()
}

#[test]
fn busy_unpair_row_keeps_its_position_and_does_not_dispatch_pointer_actions() {
    let context = egui::Context::default();
    let mut fonts = egui::FontDefinitions::default();
    let regular = fonts.families[&egui::FontFamily::Proportional].clone();
    fonts.families.insert(super::fonts::bold_family(), regular);
    context.set_fonts(fonts);
    let (window, actions) = fixture();
    let ready = unpair_controls(&actions);
    let mut busy = ready.clone();
    busy[0] = UnpairControl::Busy;
    let frame = |controls: &[UnpairControl], events| {
        let mut action = None;
        let mut output = context.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 600.0))),
                time: Some(0.25),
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
                        unpair_controls: controls,
                    }),
                    false,
                    None,
                );
            },
        );
        output.textures_delta.clear();
        (action, output)
    };
    frame(&ready, vec![]);
    let (_, output) = frame(&ready, vec![]);
    let centers = unpair_icon_centers(&output.shapes);
    assert_eq!(centers.len(), 3);
    let (_, pending) = frame(&busy, vec![]);
    assert_eq!(unpair_icon_centers(&pending.shapes), centers[1..]);
    let spinner = Rect::from_center_size(centers[0], vec2(20.0, 20.0));
    assert!(pending.shapes.iter().any(|clipped| matches!(&clipped.shape,
        Shape::Path(path) if path.points.len() >= 2
            && path.points.iter().all(|point| spinner.contains(*point))
    )));
    let pointer = |at, pressed| {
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
    for pressed in [true, false] {
        assert!(frame(&busy, pointer(centers[0], pressed)).0.is_none());
    }
    assert!(frame(&busy, pointer(centers[1], true)).0.is_none());
    match frame(&busy, pointer(centers[1], false)).0 {
        Some(Action::Pairing(action)) => assert_eq!(action, *actions[1].as_ref().unwrap()),
        _ => panic!("another slot keeps its action while this row is busy"),
    }
}

#[test]
fn unknown_dongle_uses_unfilled_dashes_and_known_states_keep_their_solid_body() {
    for fill in [Color32::TRANSPARENT, INK, DARK_BODY] {
        let context = egui::Context::default();
        let mut output = context.run_ui(Default::default(), |ui| {
            draw_dongle(ui.painter(), pos2(20.0, 20.0), fill)
        });
        output.textures_delta.clear();
        let solid = output.shapes.iter().any(|clipped| {
            matches!(&clipped.shape,
                Shape::Rect(shape) if shape.rect.size() == vec2(28.5, 18.0)
            )
        });
        let dashes: Vec<_> = output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                Shape::LineSegment { points, stroke } if *stroke == Stroke::new(1.125, IDLE) => {
                    Some(points[0].distance(points[1]))
                }
                _ => None,
            })
            .collect();
        assert_eq!(solid, fill != Color32::TRANSPARENT);
        if fill == Color32::TRANSPARENT {
            assert!(dashes.len() > 4);
            assert!(dashes.iter().all(|length| *length <= 4.001));
            assert!(dashes.iter().any(|length| (*length - 4.0).abs() < 0.001));
        } else {
            assert!(dashes.is_empty());
        }
    }
}

#[test]
fn tooltip_frame_uses_the_approved_padding_border_and_secondary_panel() {
    let frame = tooltip_frame();
    assert_eq!(frame.inner_margin, Margin::symmetric(8, 5));
    assert_eq!(frame.fill, PANEL_2);
    assert_eq!(frame.stroke, Stroke::new(1.0, LINE));
    assert_eq!(frame.corner_radius, egui::CornerRadius::same(6));
}

#[test]
fn native_estimated_position_keeps_the_waiting_marker_columns_and_row_height() {
    use crate::ui::view;
    use openut_core::display::{DeviceRow, UserState};
    use openut_core::tracker::{HubNumber, TrackerLabel};

    for (name_width, row_width) in [(416.0, 928.0), (536.0, 1048.0)] {
        let mut display = view::waiting();
        display.devices = (1..=2)
            .map(|number| DeviceRow {
                identify_stalled: false,
                position_estimated: false,
                standby: false,
                tracking_loss_ms: None,
                label: TrackerLabel {
                    hub_number: Some(HubNumber(number)),
                    ..Default::default()
                },
                serial: None,
                connection: Connection::Dongle,
                battery: Some(openut_core::event::Battery {
                    percent: 72,
                    charging: None,
                }),
                state: Some(if number == 1 {
                    UserState::Waiting
                } else {
                    UserState::Ok
                }),
                firmware: Some("synthetic-1.0".into()),
                host: false,
            })
            .collect();
        let render = |display: &openut_core::display::DisplayModel| {
            let context = egui::Context::default();
            context.set_fonts(super::fonts::load().expect("Windows Japanese UI fonts"));
            let window = view::trial_window_with_tail_length(Language::Ja, display, 60, 4);
            let mut rows = [Rect::NOTHING; 2];
            let mut output = context.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1120.0, 600.0))),
                    ..Default::default()
                },
                |ui| {
                    for (index, device) in window.devices.iter().enumerate() {
                        rows[index] = tracker_row(ui, device, false, row_width, name_width);
                    }
                },
            );
            output.textures_delta.clear();
            (rows, output.shapes)
        };
        let (before_rows, before) = render(&display);
        display.devices[0].position_estimated = true;
        let (after_rows, after) = render(&display);
        assert_eq!(after_rows, before_rows);
        assert_eq!(after_rows[0].height(), 60.0);
        for text in [
            "VIVE Ultimate Tracker 1",
            "VIVE Ultimate Tracker 2",
            "synthetic-1.0",
            "72%",
        ] {
            assert_eq!(text_bounds(&after, text), text_bounds(&before, text));
        }
        let baseline_status = advice_text(&before, "同期中");
        let estimated_status = advice_text(&after, "位置を推定中");
        assert_eq!(estimated_status.pos, baseline_status.pos);
        assert_eq!(
            estimated_status.galley.job.sections[0].format.font_id,
            font(14.0, true)
        );
        assert_eq!(
            estimated_status.galley.job.sections[0].format.color,
            tone_color(&DeviceTone::Waiting)
        );
        assert!(
            estimated_status.pos.x + estimated_status.galley.size().x
                < before_rows[0].left() + name_width + 128.0
        );
        let marker = |shapes: &[egui::epaint::ClippedShape]| {
            shapes
                .iter()
                .find_map(|clipped| match &clipped.shape {
                    Shape::Circle(circle)
                        if circle.stroke == Stroke::new(1.5, tone_color(&DeviceTone::Waiting)) =>
                    {
                        Some((circle.center, circle.radius))
                    }
                    _ => None,
                })
                .expect("waiting indicator")
        };
        assert_eq!(marker(&after), marker(&before));
    }
}

#[test]
fn native_japanese_fonts_wrap_serials_from_the_tail_and_firmware_at_periods() {
    for (serial_width, row_width) in [(357.0, 928.0), (477.0, 1048.0)] {
        let context = egui::Context::default();
        context.set_fonts(super::fonts::load().expect("Windows Japanese UI fonts"));
        let (mut view, _) = fixture();
        view.devices[0].serial = Some(("WWWWWWWWWWWWWWWWWWWWWWWWWWWW", "0001"));
        view.devices[0].firmware = Some("1234567.1234567.1234567.12345678");
        let mut row = Rect::NOTHING;
        let mut output = context.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1120.0, 600.0))),
                ..Default::default()
            },
            |ui| {
                row = tracker_row(ui, &view.devices[0], false, row_width, serial_width + 59.0);
            },
        );
        output.textures_delta.clear();
        assert_eq!(row.width(), row_width);
        let serial = output
            .shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                Shape::Text(shape) if shape.galley.text().starts_with('W') => Some(shape),
                _ => None,
            })
            .unwrap();
        assert_eq!(
            serial.galley.text().replace('\n', ""),
            "WWWWWWWWWWWWWWWWWWWWWWWWWWWW0001"
        );
        assert!(serial.galley.size().x <= serial_width);
        assert!(
            serial
                .galley
                .text()
                .lines()
                .last()
                .unwrap()
                .ends_with("0001")
        );
        let last = serial.galley.job.sections.last().unwrap();
        assert_eq!(last.format.font_id, font(13.0, true));
        assert!(
            last.byte_range
                .slice(&serial.galley.job.text)
                .ends_with("0001")
        );
        let firmware = output
            .shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                Shape::Text(shape) if shape.galley.text().starts_with("1234567.") => Some(shape),
                _ => None,
            })
            .unwrap();
        assert!(firmware.galley.size().x <= 152.0);
        let lines: Vec<_> = firmware.galley.text().lines().collect();
        assert!(lines.len() > 1);
        assert!(
            lines[..lines.len() - 1]
                .iter()
                .all(|line| line.ends_with('.'))
        );
    }
}
