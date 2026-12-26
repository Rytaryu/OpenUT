//! Capture actual minimum-size layouts using Windows Japanese UI fonts.

use super::{fonts, frame, render};
use crate::ui::view;
use crate::ui::window_frame::WindowFrame;
use eframe::egui::{self, Pos2, Rect, Shape, vec2};
use openut::language::Language;
use openut_core::display::{DeviceRow, Overall, UserState};
use openut_core::state::Connection;
use openut_core::tracker::{HubNumber, Serial, TrackerLabel};

fn preview_directory() -> Option<std::path::PathBuf> {
    std::env::var_os("OPENUT_UI_CAPTURE_DIR")
        .filter(|path| !path.is_empty())
        .map(std::path::PathBuf::from)
}

fn layout_checks_enabled() -> bool {
    matches!(std::env::var("OPENUT_VERIFY_UI_LAYOUT").as_deref(), Ok("1"))
        || preview_directory().is_some()
}

fn assert_visible_text(output: &egui::FullOutput, expected: &str) -> Rect {
    let matches = output
        .shapes
        .iter()
        .filter_map(|clipped| match &clipped.shape {
            Shape::Text(shape) if shape.galley.text().replace('\n', "") == expected => {
                let bounds = Rect::from_min_size(shape.pos, shape.galley.size());
                assert!(
                    clipped.clip_rect.contains_rect(bounds),
                    "clipped {expected}"
                );
                assert!(Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 600.0)).contains_rect(bounds));
                Some(bounds)
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(matches.len(), 1, "one actual galley for {expected}");
    matches[0]
}

#[test]
fn minimum_rows_capture_approved_copy_without_clipping() {
    if !layout_checks_enabled() {
        return;
    }
    let mut display = view::waiting();
    display.overall = Overall::Waiting;
    display.devices = (0..3)
        .map(|index| DeviceRow {
            label: TrackerLabel {
                hub_number: Some(HubNumber(index + 1)),
                ..Default::default()
            },
            serial: Some(Serial(format!("SYNTHETIC-000{}", index + 1))),
            identify_stalled: false,
            position_estimated: false,
            standby: index == 1,
            tracking_loss_ms: (index == 0).then_some(760_000),
            connection: if index == 1 {
                Connection::Disconnected
            } else {
                Connection::Dongle
            },
            battery: None,
            state: Some(if index == 0 {
                UserState::Waiting
            } else {
                UserState::Ok
            }),
            firmware: Some("synthetic-1.0".to_owned()),
            host: index == 0,
        })
        .collect();
    let view = view::trial_window(Language::Ja, &display, 60);
    let ctx = egui::Context::default();
    ctx.set_fonts(fonts::load().expect("capture requires actual Windows Japanese UI fonts"));
    ctx.set_visuals(render::visuals());
    let mut bar = frame::Frame::new(WindowFrame::Custom);
    let mut capture = Capture::default();
    let mut output = None;
    for tick in 0..3 {
        let mut current = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 600.0))),
                time: Some(tick as f64),
                ..Default::default()
            },
            |ui| {
                bar.reserve(ui);
                render::draw(
                    ui,
                    &view,
                    None,
                    None,
                    Some(render::PairingControls {
                        open_available: true,
                        unpair_controls: &[
                            crate::ui::pairing::RowControl::Hidden,
                            crate::ui::pairing::RowControl::Hidden,
                            crate::ui::pairing::RowControl::Hidden,
                        ],
                    }),
                    false,
                    None,
                );
                bar.show(ui, Language::Ja, Overall::Waiting);
            },
        );
        capture.textures(&mut current.textures_delta);
        output = Some(current);
    }
    let output = output.unwrap();
    let loss = assert_visible_text(
        &output,
        "カメラが隠れていないか、周りが暗くないかを確認してください",
    );
    let standby = assert_visible_text(
        &output,
        "トラッカーの電源ボタンを押して、電源を入れてください",
    );
    let status = assert_visible_text(&output, "電源オフ");
    assert!(loss.bottom() < status.top());
    assert!(status.bottom() < standby.top());
    capture.save("copy-rows-1000x600", &ctx, &output, [1000, 600]);
}

fn capture_settings(
    state: &mut view::settings::SettingsState,
) -> (egui::Context, Capture, egui::FullOutput) {
    let version = view::settings::version_text(openut::build_info::current());
    assert_eq!(version, env!("CARGO_PKG_VERSION"));
    let mut notify = openut::config::NotifyConfig::default();
    let mut autostart = false;
    capture_ui(|ui| {
        render::settings(
            ui,
            render::settings::SettingsView {
                language: Language::Ja,
                version: &version,
                rows: &[],
                frequency: None,
            },
            state,
            &mut notify,
            &mut autostart,
        );
    })
}

fn capture_ui(mut draw: impl FnMut(&mut egui::Ui)) -> (egui::Context, Capture, egui::FullOutput) {
    let ctx = egui::Context::default();
    ctx.set_fonts(fonts::load().expect("capture requires actual Windows Japanese UI fonts"));
    ctx.set_visuals(render::visuals());
    let mut bar = frame::Frame::new(WindowFrame::Custom);
    let mut capture = Capture::default();
    let mut output = None;
    for tick in 0..3 {
        let mut current = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 600.0))),
                time: Some(tick as f64),
                ..Default::default()
            },
            |ui| {
                bar.reserve(ui);
                draw(ui);
                bar.show(ui, Language::Ja, Overall::Waiting);
            },
        );
        capture.textures(&mut current.textures_delta);
        output = Some(current);
    }
    (ctx, capture, output.expect("three complete egui frames"))
}

fn steamvr_buttons(output: &egui::FullOutput) -> Vec<Rect> {
    output
        .shapes
        .iter()
        .filter_map(|clipped| match &clipped.shape {
            Shape::Rect(shape) if shape.rect.size() == vec2(112.0, 34.0) => {
                assert!(clipped.clip_rect.contains_rect(shape.rect));
                Some(shape.rect)
            }
            _ => None,
        })
        .collect()
}

fn assert_text_absent(output: &egui::FullOutput, unwanted: &str) {
    assert!(!output.shapes.iter().any(|clipped| {
        matches!(&clipped.shape, Shape::Text(shape) if shape.galley.text().contains(unwanted))
    }));
}

#[test]
fn settings_capture_driver_states_with_aligned_columns_and_version_number() {
    use crate::ui::release::ReleaseState;
    use openut::steamvr_settings::HubDriverState;
    use view::settings::{SettingsPage, SettingsState};

    if !layout_checks_enabled() {
        return;
    }
    for registered in [true, false] {
        for hub in [HubDriverState::Enabled, HubDriverState::Disabled] {
            let mut state = SettingsState {
                page: SettingsPage::SteamVr,
                release: ReleaseState::new(true, false, Default::default()),
                ..Default::default()
            };
            state.release.driver.startup_pending = false;
            state.release.driver.steamvr_available = true;
            state.release.driver.registered = registered;
            state.release.driver.hub = hub;
            let (ctx, capture, output) = capture_settings(&mut state);
            let registration = assert_visible_text(
                &output,
                if registered {
                    "登録済み"
                } else {
                    "未登録"
                },
            );
            let hub_state = assert_visible_text(
                &output,
                if hub == HubDriverState::Enabled {
                    "有効"
                } else {
                    "無効"
                },
            );
            assert_eq!(registration.left(), hub_state.left());
            let buttons = steamvr_buttons(&output);
            assert_eq!(buttons.len(), 2, "one action per driver row");
            assert_eq!(buttons[0].left(), buttons[1].left());
            assert_eq!(buttons[0].left() - registration.left(), 176.0 + 16.0);
            for (text, bounds) in [
                (
                    if registered {
                        "登録を解除"
                    } else {
                        "登録"
                    },
                    buttons[0],
                ),
                (
                    if hub == HubDriverState::Enabled {
                        "無効にする"
                    } else {
                        "有効にする"
                    },
                    buttons[1],
                ),
            ] {
                let text = assert_visible_text(&output, text);
                assert!(bounds.contains_rect(text), "button text fits within 112×34");
                assert!((bounds.center().x - text.center().x).abs() < 0.1);
            }
            assert_text_absent(&output, "登録し直す");
            assert_text_absent(&output, "VIVE Hubに戻す");
            capture.save(
                &format!(
                    "settings-702-{}-hub-{}-1000x600",
                    if registered {
                        "registered"
                    } else {
                        "unregistered"
                    },
                    if hub == HubDriverState::Enabled {
                        "enabled"
                    } else {
                        "disabled"
                    }
                ),
                &ctx,
                &output,
                [1000, 600],
            );
        }
    }

    let mut state = SettingsState {
        page: SettingsPage::SteamVr,
        release: ReleaseState::new(true, false, Default::default()),
        ..Default::default()
    };
    state.release.driver.startup_pending = false;
    let (ctx, capture, output) = capture_settings(&mut state);
    let unavailable = assert_visible_text(&output, "SteamVRが見つかりません");
    let absent = assert_visible_text(&output, "なし");
    assert_eq!(unavailable.left(), absent.left());
    assert!(steamvr_buttons(&output).is_empty());
    capture.save(
        "settings-702-steamvr-unavailable-1000x600",
        &ctx,
        &output,
        [1000, 600],
    );

    state.change_page(SettingsPage::Version);
    let (ctx, capture, output) = capture_settings(&mut state);
    assert_visible_text(&output, env!("CARGO_PKG_VERSION"));
    for unwanted in ["開発版", "リリース", "コミット"] {
        assert_text_absent(&output, unwanted);
    }
    capture.save("settings-702-version-1000x600", &ctx, &output, [1000, 600]);

    state.change_page(SettingsPage::Report);
    state.release.report.finished(Ok(true));
    let (ctx, capture, output) = capture_settings(&mut state);
    assert_visible_text(&output, "匿名化した報告用のファイルを作成しました");
    for unwanted in ["まだどこにも", "中身を確かめて", "体の動き"] {
        assert_text_absent(&output, unwanted);
    }
    capture.save(
        "settings-702-report-created-1000x600",
        &ctx,
        &output,
        [1000, 600],
    );
}

#[test]
fn hub_question_capture_has_no_initial_focus_and_escape_selects_later() {
    use crate::ui::release::{HubChoice, HubQuestion};

    if !layout_checks_enabled() {
        return;
    }
    let mut state = HubQuestion::default();
    state.queue(true);
    assert!(state.show_when_available(true, false));
    let (ctx, capture, output) = capture_ui(|ui| {
        assert_eq!(
            render::release::hub_question(ui, Language::Ja, &state),
            None
        );
        assert_eq!(ui.memory(|memory| memory.focused()), None);
    });
    assert_eq!(ctx.memory(|memory| memory.focused()), None);
    for text in ["無効にする", "今はしない", "今後は聞かない"] {
        assert_visible_text(&output, text);
    }
    capture.save(
        "settings-702-hub-question-1000x600",
        &ctx,
        &output,
        [1000, 600],
    );
    let mut choice = None;
    let mut escape_output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 600.0))),
            time: Some(3.0),
            events: vec![egui::Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
            ..Default::default()
        },
        |ui| choice = render::release::hub_question(ui, Language::Ja, &state),
    );
    escape_output.textures_delta.clear();
    assert_eq!(choice, Some(HubChoice::Later));
    assert!(state.choose(choice.unwrap()));
    assert!(!state.visible);
}

// Keep the actual egui font atlas and tessellated output; do not recreate text.
#[derive(Default)]
struct Capture(std::collections::BTreeMap<String, eframe::egui::ColorImage>);

impl Capture {
    fn textures(&mut self, delta: &mut eframe::egui::TexturesDelta) {
        for (id, deltas) in &delta.set {
            for delta in deltas {
                let eframe::egui::ImageData::Color(image) = &delta.image;
                let key = format!("{id:?}");
                if let Some([x, y]) = delta.pos {
                    let target = self
                        .0
                        .get_mut(&key)
                        .expect("a texture patch needs its original");
                    assert!(x + image.size[0] <= target.size[0]);
                    assert!(y + image.size[1] <= target.size[1]);
                    for row in 0..image.size[1] {
                        let from = row * image.size[0];
                        let to = (y + row) * target.size[0] + x;
                        target.pixels[to..to + image.size[0]]
                            .copy_from_slice(&image.pixels[from..from + image.size[0]]);
                    }
                } else {
                    self.0.insert(key, image.as_ref().clone());
                }
            }
        }
        delta.clear();
    }

    fn save(
        &self,
        name: &str,
        ctx: &eframe::egui::Context,
        output: &eframe::egui::FullOutput,
        size: [usize; 2],
    ) {
        use eframe::egui::epaint::Primitive;

        let Some(directory) = preview_directory() else {
            return;
        };
        let meshes: Vec<_> = ctx.tessellate(output.shapes.clone(), output.pixels_per_point)
            .into_iter().map(|clipped| {
                let Primitive::Mesh(mesh) = clipped.primitive else { panic!("unexpected GPU callback in UI capture") };
                let vertices: Vec<_> = mesh.vertices.iter().map(|vertex| {
                    let [r,g,b,a] = vertex.color.to_array();
                    [vertex.pos.x, vertex.pos.y, vertex.uv.x, vertex.uv.y, r as f32,g as f32,b as f32,a as f32]
                }).collect();
                serde_json::json!({"texture":format!("{:?}",mesh.texture_id), "indices":mesh.indices,
                    "vertices":vertices,"clip":[clipped.clip_rect.min.x,clipped.clip_rect.min.y,
                    clipped.clip_rect.max.x,clipped.clip_rect.max.y]})
            }).collect();
        let textures: serde_json::Map<_, _> = self
            .0
            .iter()
            .map(|(id, image)| {
                let rgba: Vec<_> = image
                    .pixels
                    .iter()
                    .flat_map(|pixel| pixel.to_array())
                    .collect();
                (
                    id.clone(),
                    serde_json::json!({"size":image.size,"rgba":rgba}),
                )
            })
            .collect();
        std::fs::create_dir_all(&directory).expect("create UI capture directory");
        std::fs::write(
            directory.join(format!("{name}.json")),
            serde_json::to_vec(&serde_json::json!({
            "width":size[0],"height":size[1],"scale":output.pixels_per_point,
            "textures":textures,"meshes":meshes}))
            .expect("serialize actual egui output"),
        )
        .expect("write UI capture");
    }
}
