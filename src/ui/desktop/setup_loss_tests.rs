//! Text fitting for the live tracking-loss states, using the Windows UI fonts.
use super::{fonts, frame, render};
use crate::ui::{setup, window_frame::WindowFrame};
use eframe::egui::{self, Color32, FontDefinitions, Pos2, Rect, Shape, vec2};
use openut_core::display::Overall;
use openut_runtime::setup::scan::{Aim, ScanHeight};
use openut_runtime::setup::{
    AreaOutcome, Failure, Setup, SetupArea, SetupConfig, SetupHint, SetupLost, SetupView, Stage,
};
use openut_space::Quat;

fn texts(shape: &Shape) -> Vec<&egui::epaint::TextShape> {
    match shape {
        Shape::Text(t) => vec![t],
        Shape::Vec(v) => v.iter().flat_map(texts).collect(),
        _ => vec![],
    }
}
fn rectangles(shape: &Shape) -> Vec<&egui::epaint::RectShape> {
    match shape {
        Shape::Rect(t) => vec![t],
        Shape::Vec(v) => v.iter().flat_map(rectangles).collect(),
        _ => vec![],
    }
}
fn text<'a>(
    shapes: &'a [egui::epaint::ClippedShape],
    source: &str,
) -> (&'a egui::epaint::TextShape, Rect) {
    let expected = source.replace('|', "");
    let found = shapes
        .iter()
        .flat_map(|s| texts(&s.shape).into_iter().map(move |t| (t, s.clip_rect)))
        .filter(|(t, _)| t.galley.text().replace('\n', "") == expected)
        .collect::<Vec<_>>();
    assert_eq!(found.len(), 1, "one actual galley for {expected}");
    found[0]
}
fn snapshots() -> Vec<(&'static str, SetupView)> {
    let idle = Setup::new(SetupConfig::default()).view();
    let scan = |stage, index| SetupView {
        stage,
        step: if stage == Stage::HighScan { 5 } else { 4 },
        can_cancel: true,
        area: Some(SetupArea {
            index,
            height: if index < 4 {
                ScanHeight::Low
            } else {
                ScanHeight::High
            },
            wall: index % 4,
        }),
        marks: [1, 0, 0, 0],
        aim: Some(Aim { x: 45., y: 0. }),
        orientation: Some(Quat::yaw(45_f64.to_radians())),
        hint: Some(SetupHint::TrackingLost),
        ..idle
    };
    let mut cases = Vec::new();
    for (name, stage, step) in [
        ("lost-center", Stage::Center, 3),
        ("lost-low-intro", Stage::LowIntro, 4),
        ("lost-low-scan", Stage::LowScan, 4),
        ("lost-high-intro", Stage::HighIntro, 5),
        ("lost-high-scan", Stage::HighScan, 5),
    ] {
        let mut v = scan(stage, if stage == Stage::HighScan { 5 } else { 1 });
        v.step = step;
        if !matches!(stage, Stage::LowScan | Stage::HighScan) {
            v.area = None;
        }
        v.lost = Some(SetupLost {
            elapsed_s: 5,
            remaining_s: 15,
        });
        cases.push((name, v));
    }
    cases.push(("pre-threshold-low", scan(Stage::LowScan, 1)));
    cases.push(("pre-threshold-high", scan(Stage::HighScan, 5)));
    for (name, stage, index, armed) in [
        ("recovered-low-front", Stage::LowScan, 0, true),
        ("recovered-low-side", Stage::LowScan, 1, false),
        ("recovered-high-front", Stage::HighScan, 4, true),
        ("recovered-high-side", Stage::HighScan, 5, false),
    ] {
        let mut v = scan(stage, index);
        v.armed = armed;
        v.hint = None;
        cases.push((name, v));
    }
    for (name, lost, armed) in [
        ("lost-area-done", true, true),
        ("recovered-area-done-front", false, true),
        ("recovered-area-done-side", false, false),
    ] {
        let mut v = scan(Stage::LowScan, 1);
        v.armed = armed;
        v.hint = None;
        v.marks = [2; 4];
        v.area_done = true;
        v.areas[1] = AreaOutcome::Done;
        v.lost = lost.then_some(SetupLost {
            elapsed_s: 8,
            remaining_s: 12,
        });
        cases.push((name, v));
    }
    let mut v = scan(Stage::LowScan, 1);
    v.failure = Some(Failure::TrackingNotRecovered);
    v.hint = None;
    v.can_cancel = false;
    cases.push(("not-recovered", v));
    let mut v = scan(Stage::LowScan, 1);
    v.cancelled = true;
    v.hint = None;
    v.lost = Some(SetupLost {
        elapsed_s: 8,
        remaining_s: 12,
    });
    cases.push(("cancelled", v));
    cases
}
fn draw(
    view: &SetupView,
    width: f32,
    height: f32,
    dpi: f32,
    fonts: &FontDefinitions,
) -> egui::FullOutput {
    let ctx = egui::Context::default();
    ctx.set_fonts(fonts.clone());
    ctx.set_visuals(render::visuals());
    let mut state = setup::SetupUi::default();
    let mut bar = frame::Frame::new(WindowFrame::Custom);
    let mut output = None;
    for tick in 0..3 {
        let mut input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, height))),
            time: Some(2.0 + tick as f64 * 0.1),
            ..Default::default()
        };
        input
            .viewports
            .get_mut(&egui::ViewportId::ROOT)
            .unwrap()
            .native_pixels_per_point = Some(dpi);
        let mut current = ctx.run_ui(input, |ui| {
            bar.reserve(ui);
            setup::draw(
                openut::language::Language::Ja,
                ui,
                view,
                None,
                &mut state,
                false,
                SetupConfig::default().scan.reach_angles(),
                None,
            );
            bar.show(ui, openut::language::Language::Ja, Overall::Waiting);
        });
        // This test inspects actual text galleys; no GPU uploads are needed.
        current.textures_delta.clear();
        output = Some(current);
    }
    output.unwrap()
}

#[test]
#[ignore = "requires local Windows Japanese font collections"]
fn lost_and_recovered_setup_text_fits_minimum_windows_with_system_fonts() {
    let fonts = fonts::load().expect("the setup window requires Japanese Windows UI fonts");
    for (width, height) in [(1000.0, 632.0), (1120.0, 672.0)] {
        for dpi in [1.0, 1.5] {
            for (name, view) in snapshots() {
                let screen =
                    setup::model::present(openut::language::Language::Ja, &view, None).unwrap();
                if setup::model::tracking_lost(&view) {
                    assert_eq!(
                        screen.heading.replace('|', ""),
                        "トラッカーが位置を見失いました"
                    );
                    assert_eq!(
                        screen.detail.as_deref().unwrap().replace('|', ""),
                        "胸の高さで、トラッカーをコンピューターに向けて、動かさずに持ってください"
                    );
                    assert!(screen.hint.is_none());
                    assert_eq!(
                        screen.steps[usize::from(view.step) - 1],
                        setup::model::StepState::Current
                    );
                }
                let output = draw(&view, width, height, dpi, &fonts);
                assert_eq!(output.pixels_per_point, dpi);
                let viewport = Rect::from_min_size(Pos2::ZERO, vec2(width, height));
                let panel = output
                    .shapes
                    .iter()
                    .flat_map(|s| rectangles(&s.shape))
                    .find(|r| {
                        r.fill == Color32::from_rgb(0x1c, 0x21, 0x2b)
                            && (r.rect.width() - (width - 40.0)).abs() < 0.01
                            && r.rect.height() > 200.0
                    })
                    .expect("the actual setup panel is painted")
                    .rect;
                let inner = panel.shrink2(vec2(32.0, 28.0));
                let edge = inner.height().min(inner.width() * 0.48);
                let left = Rect::from_min_size(
                    inner.min,
                    vec2(inner.width() - edge - 40.0, inner.height()),
                );
                for (kind, source) in [
                    ("heading", Some(screen.heading.as_ref())),
                    ("detail", screen.detail.as_deref()),
                    ("hint", screen.hint),
                ] {
                    if let Some(source) = source {
                        let (galley, clip) = text(&output.shapes, source);
                        let bounds = Rect::from_min_size(galley.pos, galley.galley.size());
                        assert!(
                            viewport.expand(0.01).contains_rect(bounds),
                            "{name}/{kind} outside viewport at DPI {dpi}: {bounds:?}"
                        );
                        assert!(
                            clip.expand(0.01).contains_rect(bounds),
                            "{name}/{kind} clipped at DPI {dpi}: {bounds:?} by {clip:?}"
                        );
                        assert!(
                            left.expand(0.01).contains_rect(bounds),
                            "{name}/{kind} outside instruction column at DPI {dpi}: {bounds:?} vs {left:?}"
                        );
                    }
                }
            }
        }
    }
}
