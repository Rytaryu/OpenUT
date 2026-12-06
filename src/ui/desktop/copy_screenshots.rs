//! Capture the real minimum-size row layout using Windows Japanese UI fonts.

use super::{fonts, frame, render};
use crate::ui::view;
use crate::ui::window_frame::WindowFrame;
use eframe::egui::{self, Pos2, Rect, Shape, vec2};
use openut_core::display::{DeviceRow, Overall, UserState};
use openut_core::state::Connection;
use openut_core::tracker::{HubNumber, Serial, TrackerLabel};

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
    let Some(directory) = std::env::var_os("OPENUT_UI_CAPTURE_DIR").filter(|path| !path.is_empty())
    else {
        return;
    };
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
    let view = view::trial_window(&display, 60);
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
                        unpair_actions: &[None, None, None],
                    }),
                    false,
                    None,
                );
                bar.show(ui, Overall::Waiting);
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
    capture.save(
        std::path::Path::new(&directory),
        "copy-rows-1000x600",
        &ctx,
        &output,
        [1000, 600],
    );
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
        directory: &std::path::Path,
        name: &str,
        ctx: &eframe::egui::Context,
        output: &eframe::egui::FullOutput,
        size: [usize; 2],
    ) {
        use eframe::egui::epaint::Primitive;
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
        std::fs::create_dir_all(directory).expect("create UI capture directory");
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
