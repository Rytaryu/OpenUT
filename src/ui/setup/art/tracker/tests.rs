use super::*;
use egui::epaint::Primitive;
use egui::{Mesh, Rect, Vec2, pos2, vec2};

fn orientation(pitch: f64, yaw: f64) -> Quat {
    let (sin, cos) = (pitch.to_radians() * 0.5).sin_cos();
    Quat::new(cos, sin, 0.0, 0.0) * Quat::yaw(yaw.to_radians())
}

fn capture(
    ctx: &egui::Context,
    pixels_per_point: f32,
    draw: impl FnOnce(&Painter),
) -> Vec<egui::ClippedPrimitive> {
    let mut input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(400.0, 400.0))),
        ..Default::default()
    };
    input
        .viewports
        .entry(egui::ViewportId::ROOT)
        .or_default()
        .native_pixels_per_point = Some(pixels_per_point);
    let mut draw = Some(draw);
    let mut output = ctx.run_ui(input, |ui| {
        if let Some(draw) = draw.take() {
            draw(ui.painter());
        }
    });
    output.textures_delta.clear();
    ctx.tessellate(output.shapes, pixels_per_point)
}

fn tessellate(
    ctx: &egui::Context,
    rotation: Quat,
    scale: f32,
    pixels_per_point: f32,
) -> Vec<egui::ClippedPrimitive> {
    capture(ctx, pixels_per_point, |painter| {
        paint(painter, pos2(200.0, 200.0), scale, rotation, false);
    })
}

fn model_radius() -> f64 {
    let g = &*GEOMETRY;
    let mut radius = 0.0_f64;
    let mut include = |points: &[Vec3]| {
        for point in points {
            radius = radius.max(point.norm());
        }
    };
    for face in g.body.iter().flatten().chain(g.plate_sides.iter()) {
        include(&face.points);
    }
    for face in [&g.front, &g.back, &g.plate, &g.led, &g.usb] {
        include(&face.points);
    }
    for points in [&g.seam, &g.mark, &g.contact_slot] {
        include(points);
    }
    for points in g.pins.iter().chain(g.holes.iter()) {
        include(points);
    }
    for camera in &g.cameras {
        for face in &camera.bevel {
            include(&face.points);
        }
        include(&camera.window.points);
        for points in [&camera.bezel, &camera.glass, &camera.glint] {
            include(points);
        }
    }
    radius * PX_PER_MM
}

fn projection_bound(scale: f32, pixels_per_point: f32) -> f32 {
    let radius = model_radius();
    assert!(radius < EYE.z);
    // A sphere enclosing every model vertex projects to this circle for any
    // rotation. This uses the model geometry, not the larger scan guide circle.
    let projected = radius * EYE.z / (EYE.z * EYE.z - radius * radius).sqrt();
    let feathering = pixels_per_point.recip();
    let widest_stroke = 1.4 * PX_PER_MM as f32 * scale;
    // epaint expands thick strokes by half their width plus half the feather;
    // its thin-stroke branch can reach 1.5 feather widths from the input path.
    let fringe = (0.5 * widest_stroke + 0.5 * feathering).max(1.5 * feathering);
    projected as f32 * scale + 2.0 * fringe + 0.01
}

fn maximum_radius(primitives: Vec<egui::ClippedPrimitive>) -> f32 {
    maximum_radius_at(primitives, pos2(200.0, 200.0))
}

fn maximum_radius_at(primitives: Vec<egui::ClippedPrimitive>, center: Pos2) -> f32 {
    let mut maximum = 0.0_f32;
    for primitive in primitives {
        let Primitive::Mesh(mesh) = primitive.primitive else {
            continue;
        };
        assert!(mesh.is_valid());
        for vertex in mesh.vertices {
            assert!(vertex.pos.x.is_finite() && vertex.pos.y.is_finite());
            maximum = maximum.max(vertex.pos.distance(center));
        }
    }
    maximum
}

#[test]
fn actual_tessellation_stays_within_the_projected_model_bound() {
    let ctx = egui::Context::default();
    let mut worst = (0.0_f32, 0, 0);
    let bound = projection_bound(1.0, 1.0);
    for pitch in (-90..=90).step_by(5) {
        for yaw in (-90..=90).step_by(5) {
            let radius = maximum_radius(tessellate(
                &ctx,
                orientation(f64::from(pitch), f64::from(yaw)),
                1.0,
                1.0,
            ));
            if radius > worst.0 {
                worst = (radius, pitch, yaw);
            }
        }
    }
    eprintln!(
        "maximum tessellated radius {:.3}, pitch {}, yaw {}, geometry bound {:.3}",
        worst.0, worst.1, worst.2, bound
    );
    assert!(
        worst.0 <= bound,
        "tessellated tracker exceeds its projected geometry and stroke/AA margin: {worst:?}, bound {bound}"
    );
}

#[test]
fn grazing_and_former_ray_orientations_are_bounded_at_supported_scales_and_dpi() {
    for scale in [0.5, 1.0, 1.75] {
        for pixels_per_point in [1.0, 1.5, 2.0] {
            let ctx = egui::Context::default();
            for (pitch, yaw) in [(-76.05, 0.0), (15.0, -25.0), (80.0, 30.0), (90.0, 90.0)] {
                let radius = maximum_radius(tessellate(
                    &ctx,
                    orientation(pitch, yaw),
                    scale,
                    pixels_per_point,
                ));
                assert!(
                    radius <= projection_bound(scale, pixels_per_point),
                    "pitch={pitch}, yaw={yaw}, scale={scale}, dpi={pixels_per_point}: {radius}"
                );
            }
        }
    }
}

fn single_mesh(draw: impl FnOnce(&Painter), pixels_per_point: f32) -> Mesh {
    let ctx = egui::Context::default();
    let meshes = capture(&ctx, pixels_per_point, draw)
        .into_iter()
        .filter_map(|primitive| match primitive.primitive {
            Primitive::Mesh(mesh) => Some(mesh),
            Primitive::Callback(_) => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(meshes.len(), 1);
    meshes.into_iter().next().unwrap()
}

#[test]
fn ordinary_face_geometry_colors_and_antialiasing_match_the_original_renderer() {
    for pixels_per_point in [1.0, 1.5, 2.0] {
        for muted in [false, true] {
            let view = Projection::new(
                pos2(200.0, 200.0),
                1.0,
                Quat::yaw(45.0_f64.to_radians()),
                muted,
            );
            let palette = if muted { &MUTED } else { &ON };
            for face in &GEOMETRY.body[2][..2] {
                assert!(view.visible(face));
                let actual = single_mesh(
                    |painter| view.face(painter, face, palette.band),
                    pixels_per_point,
                );
                let (diffuse, specular) = view.shade(face);
                let fill = color(palette.band, diffuse, specular);
                let original = single_mesh(
                    |painter| {
                        painter.add(Shape::convex_polygon(
                            view.path(&face.points),
                            fill,
                            Stroke::new(0.7, fill),
                        ));
                    },
                    pixels_per_point,
                );
                assert_eq!(actual.indices, original.indices);
                assert_eq!(actual.vertices, original.vertices);
            }
        }
    }
}

fn cross_2d(a: Vec2, b: Vec2) -> f32 {
    a.x * b.y - a.y * b.x
}

fn alpha_at(mesh: &Mesh, point: Pos2) -> f32 {
    mesh.indices
        .as_chunks::<3>()
        .0
        .iter()
        .filter_map(|triangle| {
            let [a, b, c] = [
                mesh.vertices[triangle[0] as usize],
                mesh.vertices[triangle[1] as usize],
                mesh.vertices[triangle[2] as usize],
            ];
            let det = cross_2d(b.pos - a.pos, c.pos - a.pos);
            if det.abs() < 1.0e-6 {
                return None;
            }
            let v = cross_2d(point - a.pos, c.pos - a.pos) / det;
            let w = cross_2d(b.pos - a.pos, point - a.pos) / det;
            let u = 1.0 - v - w;
            if u.min(v).min(w) < -1.0e-5 {
                return None;
            }
            Some(
                (u * f32::from(a.color.a())
                    + v * f32::from(b.color.a())
                    + w * f32::from(c.color.a()))
                    / 255.0,
            )
        })
        .fold(0.0_f32, f32::max)
        .clamp(0.0, 1.0)
}

#[test]
fn shared_face_edges_cover_the_background_and_outer_edges_keep_antialiasing() {
    let view = Projection::new(
        pos2(200.0, 200.0),
        1.0,
        Quat::yaw(45.0_f64.to_radians()),
        false,
    );
    let [first, second] = [&GEOMETRY.body[2][0], &GEOMETRY.body[2][1]];
    let start = view.screen(first.points[1]);
    let end = view.screen(first.points[2]);
    assert_eq!(start, view.screen(second.points[0]));
    assert_eq!(end, view.screen(second.points[3]));
    let normal = (end - start).normalized().rot90();
    for pixels_per_point in [1.0, 1.5, 2.0] {
        let a = single_mesh(
            |painter| view.face(painter, first, ON.band),
            pixels_per_point,
        );
        let b = single_mesh(
            |painter| view.face(painter, second, ON.band),
            pixels_per_point,
        );
        for t in [0.25, 0.5, 0.75] {
            for side in [-0.2, 0.0, 0.2] {
                let point = start + (end - start) * t + normal * (side / pixels_per_point);
                let coverage = 1.0 - (1.0 - alpha_at(&a, point)) * (1.0 - alpha_at(&b, point));
                assert!(
                    coverage >= 0.90,
                    "background leaks between faces: coverage={coverage}, dpi={pixels_per_point}, t={t}, side={side}"
                );
            }
        }
        let edge_start = view.screen(first.points[0]);
        let edge_end = view.screen(first.points[1]);
        let midpoint = edge_start + (edge_end - edge_start) * 0.5;
        let mut outward = (edge_end - edge_start).normalized().rot90();
        if outward.dot(midpoint - view.screen(first.center)) < 0.0 {
            outward = -outward;
        }
        let alpha = alpha_at(&a, midpoint + outward * (0.5 / pixels_per_point));
        assert!(
            alpha > 0.01 && alpha < 0.99,
            "outer edge lost its antialiasing: alpha={alpha}, dpi={pixels_per_point}"
        );
    }
}

// Numeric model poses from PR #555, host-lost.record.jsonl at
// 9ac0592a49c12a0e552a1fae8d291684d771c39b. The public Replay decoder and
// default Scanner produced these aims, using each stream's first valid level
// pose as the test center, then the scan target_pose mapping. This centering
// rule reproduces the rendering input; it does not assert historical UI timing.
// The CSV contains only monotonic timestamps, model quaternions, and offsets.
#[test]
fn recorded_model_poses_replay_within_the_projected_model_bound() {
    let mut lines = include_str!("recorded-aim-model.csv").lines();
    assert_eq!(lines.next(), Some("mono_us,qw,qx,qy,qz,offset_x,offset_y"));
    let ctx = egui::Context::default();
    let bound = projection_bound(1.0, 1.0);
    let mut first_us = None;
    let mut previous_us = None;
    let mut maximum = 0.0_f32;
    let mut count = 0;
    for line in lines {
        let fields = line.split(',').collect::<Vec<_>>();
        assert_eq!(fields.len(), 7);
        let mono_us = fields[0].parse::<u64>().expect("numeric replay timestamp");
        assert!(previous_us.is_none_or(|previous| mono_us >= previous));
        previous_us = Some(mono_us);
        let start = *first_us.get_or_insert(mono_us);
        let quaternion = fields[1..5]
            .iter()
            .map(|field| field.parse::<f64>().expect("numeric replay quaternion"))
            .collect::<Vec<_>>();
        let orientation = Quat::new(quaternion[0], quaternion[1], quaternion[2], quaternion[3]);
        let offset = fields[5..7]
            .iter()
            .map(|field| field.parse::<f32>().expect("numeric replay offset"))
            .collect::<Vec<_>>();
        let center = pos2(200.0 + offset[0], 200.0 + offset[1]);
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(400.0, 400.0))),
                time: Some((mono_us - start) as f64 / 1_000_000.0),
                ..Default::default()
            },
            |ui| {
                paint(ui.painter(), center, 1.0, orientation, false);
            },
        );
        output.textures_delta.clear();
        let radius = maximum_radius_at(ctx.tessellate(output.shapes, 1.0), center);
        assert!(
            radius <= bound,
            "recorded pose at {mono_us} us exceeds bound: {radius} > {bound}"
        );
        maximum = maximum.max(radius);
        count += 1;
    }
    assert_eq!(count, 2_025, "replay must cover the whole numeric trace");
    eprintln!(
        "recorded model replay: {count} poses, maximum radius {maximum:.3}, bound {bound:.3}"
    );
}

#[test]
fn reported_visible_bounds_follow_the_painted_model_for_the_loss_badge() {
    for pixels_per_point in [1.0, 1.5] {
        for scale in [0.7, 1.0] {
            for (x, y) in [
                (0.0_f64, 0.0_f64),
                (45.0, 0.0),
                (90.0, 0.0),
                (135.0, 0.0),
                (0.0, 90.0),
                (-60.0, 60.0),
            ] {
                let length = x.hypot(y);
                let (sin, cos) = (length.to_radians() * 0.5).sin_cos();
                let orientation = if length == 0.0 {
                    Quat::IDENTITY
                } else {
                    Quat::new(cos, y / length * sin, x / length * sin, 0.0)
                };
                let center = pos2(200.0 - x as f32 * 0.5, 200.0 - y as f32 * 0.5);
                let mut bounds = Rect::NOTHING;
                let primitives = capture(&egui::Context::default(), pixels_per_point, |painter| {
                    bounds = paint(painter, center, scale, orientation, true);
                });
                assert!(bounds.is_finite() && bounds.is_positive());
                let feather = 1.0 / pixels_per_point;
                for primitive in primitives {
                    let egui::epaint::Primitive::Mesh(mesh) = primitive.primitive else {
                        panic!("tracker contains only geometry")
                    };
                    for vertex in mesh.vertices {
                        assert!(
                            bounds.expand(3.0 * scale + feather).contains(vertex.pos),
                            "visible geometry escaped reported bounds at {x},{y}: {:?} outside {:?}",
                            vertex.pos,
                            bounds
                        );
                    }
                }
                assert!(
                    bounds.contains(center),
                    "the bounding box follows this model rather than a fixed scan center"
                );
            }
        }
    }
}
