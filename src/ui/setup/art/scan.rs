//! Draw the live scan ring and the mirrored tracker inside it.

use openut_runtime::setup::scan::{Aim, ReachAngles, reached_direction};
use openut_space::Quat;

use super::super::model::ScanCue;
use super::*;

const RING: f32 = 184.0;
const RING_ANGLE: [f32; 4] = [-90.0, 90.0, 180.0, 0.0];
const ARC_LENGTH: [f32; 3] = [0.0, 36.0, 80.0];

#[derive(Default)]
pub(super) struct Motion {
    area: Option<u8>,
    marks: [u8; 4],
    mark_times: [Option<f64>; 4],
    completed_at: Option<f64>,
    pose: Option<Pose>,
    last_redraw_at: Option<f64>,
}

#[derive(Clone, Copy)]
struct Pose {
    offset: Vec2,
    orientation: Quat,
}

impl Motion {
    pub(super) fn paint(
        &mut self,
        canvas: &Canvas<'_>,
        view: &SetupView,
        cue: ScanCue,
        reach_angles: ReachAngles,
        now: f64,
        animate: bool,
    ) -> bool {
        let lost = super::super::model::tracking_lost(view);
        let ring_color = |color| if lost { opacity(color, 0.55) } else { color };
        let area = view.area.map(|area| area.index);
        let marks = view.marks.map(|count| count.min(2));
        let closed = marks == [2; 4];
        if self.area != area || self.last_redraw_at.is_none() {
            self.area = area;
            self.mark_times = [None; 4];
            self.completed_at = closed.then_some(now);
            self.pose = None;
        } else if animate {
            let increased: [bool; 4] =
                std::array::from_fn(|index| marks[index] > self.marks[index]);
            for (time, increased) in self.mark_times.iter_mut().zip(increased) {
                if increased {
                    *time = Some(now);
                }
            }
            if closed && self.marks != [2; 4] {
                self.completed_at = Some(now);
            }
        }
        self.marks = marks;

        let painter = canvas.painter;
        let center = canvas.point(200.0, 200.0);
        let radius = RING * canvas.scale;
        field(canvas);
        painter.circle_stroke(
            center,
            radius,
            Stroke::new(4.0 * canvas.scale, ring_color(LINE)),
        );
        let mut repaint = false;
        if closed {
            if !lost
                && animate
                && let Some(elapsed) = recent(self.completed_at, now, AREA_FINISH_SECONDS)
            {
                let glow = opacity(
                    OK,
                    (0.28 - 0.17 * (elapsed / AREA_FINISH_SECONDS) as f32).max(0.0),
                );
                painter.circle_stroke(center, radius, Stroke::new(24.0 * canvas.scale, glow));
                repaint = true;
            }
            painter.circle_stroke(
                center,
                radius,
                Stroke::new(10.0 * canvas.scale, ring_color(OK)),
            );
        } else {
            let holding = if !lost && view.armed && view.hint.is_none() && !view.area_done {
                holding_direction(marks, view.aim, reach_angles)
            } else {
                None
            };
            for (index, (angle, count)) in RING_ANGLE.into_iter().zip(marks).enumerate() {
                let is_holding = holding == Some(index);
                if is_holding {
                    let half = ARC_LENGTH[usize::from(count) + 1] * 0.5;
                    arc(
                        painter,
                        center,
                        radius,
                        angle - half,
                        angle + half,
                        Stroke::new(10.0 * canvas.scale, WAIT),
                    );
                }
                if count > 0 {
                    let mut width = 10.0;
                    if !lost
                        && animate
                        && let Some(elapsed) = recent(self.mark_times[index], now, 0.24)
                    {
                        width += 4.0 * (1.0 - (2.0 * elapsed as f32 / 0.24 - 1.0).abs());
                        repaint = true;
                    }
                    let half = ARC_LENGTH[usize::from(count)] * 0.5;
                    arc(
                        painter,
                        center,
                        radius,
                        angle - half,
                        angle + half,
                        Stroke::new(width * canvas.scale, ring_color(OK)),
                    );
                } else if !is_holding {
                    painter.circle_filled(
                        on_circle(center, radius, angle),
                        5.0 * canvas.scale,
                        ring_color(IDLE),
                    );
                }
            }
        }

        if !lost && cue == ScanCue::TurnRight {
            canvas.path(&[(178.0, 132.0), (246.0, 200.0), (178.0, 268.0)], 20.0, INK);
            self.pose = None;
        } else {
            let target = target_pose(view.aim, view.orientation);
            let dt = self
                .last_redraw_at
                .map_or(0.0, |last| (now - last).max(0.0));
            let pose = match self.pose.filter(|_| animate && view.aim.is_some()) {
                Some(previous) if dt < 0.4 => {
                    // Exponential settling with an 80 ms time constant.
                    let blend = 1.0 - (-dt / 0.08).exp();
                    let pose = Pose {
                        offset: previous.offset + (target.offset - previous.offset) * blend as f32,
                        orientation: previous
                            .orientation
                            .slerp(target.orientation, blend)
                            .unwrap_or(target.orientation),
                    };
                    repaint |= (pose.offset - target.offset).length_sq() > 0.01
                        || (1.0 - quaternion_alignment(pose.orientation, target.orientation))
                            > 1e-5;
                    pose
                }
                _ => target,
            };
            let bounds = super::tracker::paint(
                painter,
                center + pose.offset * canvas.scale,
                canvas.scale,
                pose.orientation,
                lost || view.hint.is_some(),
            );
            if lost {
                let center = bounds.right_top() + vec2(2.0, -2.0) * canvas.scale;
                painter.circle_filled(center, 34.0 * canvas.scale, BG);
                mark(
                    painter,
                    center - vec2(0.0, 2.0) * canvas.scale,
                    54.0 * canvas.scale,
                    Mark::Fault,
                    FAULT,
                    BG,
                );
            }
            self.pose = Some(pose);
        }
        self.last_redraw_at = Some(now);
        repaint
    }
}

fn recent(since: Option<f64>, now: f64, length: f64) -> Option<f64> {
    since
        .map(|start| now - start)
        .filter(|&dt| (0.0..length).contains(&dt))
}

fn holding_direction(marks: [u8; 4], aim: Option<Aim>, reach_angles: ReachAngles) -> Option<usize> {
    reached_direction(aim, reach_angles).filter(|&index| marks[index] < 2)
}

fn quaternion_alignment(a: Quat, b: Quat) -> f64 {
    (a.w * b.w + a.x * b.x + a.y * b.y + a.z * b.z).abs()
}

fn target_pose(aim: Option<Aim>, orientation: Option<Quat>) -> Pose {
    let straight = Pose {
        offset: Vec2::ZERO,
        orientation: Quat::IDENTITY,
    };
    let model_orientation = super::super::model::scan_model_orientation(aim, orientation);
    let Some((aim, _)) = aim.zip(orientation) else {
        return straight;
    };
    let length = aim.x.hypot(aim.y);
    if !length.is_finite() {
        return straight;
    }
    if length <= f64::EPSILON {
        return Pose {
            orientation: model_orientation,
            ..straight
        };
    }

    let alpha = length.min(180.0);
    let (x, y) = (aim.x / length, aim.y / length);
    let shift = (92.0 * alpha.min(180.0 - alpha) / 90.0) as f32;
    Pose {
        offset: vec2(-x as f32, -y as f32) * shift,
        orientation: model_orientation,
    }
}

fn field(canvas: &Canvas<'_>) {
    const SLICES: u32 = 64;
    const RINGS: u32 = 12;
    let center = canvas.point(200.0, 200.0);
    let light = canvas.point(200.0, 176.0);
    let color = |at: Pos2| {
        let fraction = ((at - light).length() / (194.0 * canvas.scale)).clamp(0.0, 1.0);
        let mix = |from: u8, to: u8| {
            (f32::from(from) * (1.0 - fraction) + f32::from(to) * fraction).round() as u8
        };
        Color32::from_rgb(
            mix(PANEL.r(), BG.r()),
            mix(PANEL.g(), BG.g()),
            mix(PANEL.b(), BG.b()),
        )
    };
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(center, color(center));
    for ring in 0..RINGS {
        let radius = 170.0 * canvas.scale * (ring + 1) as f32 / RINGS as f32;
        for slice in 0..SLICES {
            let point = on_circle(center, radius, 360.0 * slice as f32 / SLICES as f32);
            mesh.colored_vertex(point, color(point));
            let ring_offset = 1 + ring * SLICES;
            let near = ring_offset + slice;
            let next = ring_offset + (slice + 1) % SLICES;
            if ring == 0 {
                mesh.add_triangle(0, near, next);
            } else {
                mesh.add_triangle(near - SLICES, near, next);
                mesh.add_triangle(near - SLICES, next, next - SLICES);
            }
        }
    }
    canvas.painter.add(Shape::mesh(mesh));
}

#[cfg(test)]
mod tests {
    use openut_space::Vec3;

    use super::*;

    #[test]
    fn aim_rotates_towards_the_swing_and_returns_the_model_past_ninety_degrees() {
        let left = target_pose(
            Some(Aim { x: 90.0, y: 0.0 }),
            Some(Quat::yaw(std::f64::consts::FRAC_PI_2)),
        );
        assert_eq!(left.offset, vec2(-92.0, 0.0));
        assert!((left.orientation.rotate(Vec3::new(0.0, 0.0, -1.0)).x + 1.0).abs() < 1e-9);
        assert_eq!(
            target_pose(Some(Aim { x: 135.0, y: 0.0 }), Some(Quat::IDENTITY))
                .offset
                .x,
            -46.0
        );
        assert_eq!(
            target_pose(Some(Aim { x: 0.0, y: 90.0 }), Some(Quat::IDENTITY))
                .offset
                .y,
            -92.0
        );
        assert_eq!(
            target_pose(None, Some(Quat::IDENTITY)).orientation,
            Quat::IDENTITY
        );
    }

    fn same_rotation(actual: Quat, expected: Quat) {
        for axis in [
            Vec3::new(1.0, 0.0, 0.0),
            Vec3::new(0.0, 1.0, 0.0),
            Vec3::new(0.0, 0.0, -1.0),
        ] {
            assert!((actual.rotate(axis) - expected.rotate(axis)).norm() < 1e-9);
        }
    }

    #[test]
    fn model_target_preserves_wrist_roll_and_subdegree_rotation_with_zero_aim() {
        let (sin, cos) = (30.0_f64.to_radians() * 0.5).sin_cos();
        let rolled = Quat::new(cos, 0.0, 0.0, -sin);
        let zero = Some(Aim { x: 0.0, y: 0.0 });
        let target = target_pose(zero, Some(rolled));
        same_rotation(target.orientation, rolled);
        assert_eq!(target.offset, Vec2::ZERO);
        let (sin, cos) = (0.5_f64.to_radians() * 0.5).sin_cos();
        let tilted = Quat::new(cos, sin, 0.0, 0.0);
        same_rotation(target_pose(zero, Some(tilted)).orientation, tilted);
        same_rotation(target_pose(None, Some(rolled)).orientation, Quat::IDENTITY);
        same_rotation(target_pose(zero, None).orientation, Quat::IDENTITY);
        assert_eq!(target_pose(None, Some(rolled)).offset, Vec2::ZERO);
        assert_eq!(target_pose(zero, None).offset, Vec2::ZERO);
    }

    fn paint_motion(motion: &mut Motion, view: &SetupView, time: f64) {
        let ctx = egui::Context::default();
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::splat(400.0));
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(rect),
                time: Some(time),
                ..Default::default()
            },
            |ui| {
                let canvas = Canvas::square(ui.painter(), rect);
                motion.paint(
                    &canvas,
                    view,
                    ScanCue::Swing,
                    openut_runtime::setup::scan::ScanConfig::default().reach_angles(),
                    time,
                    true,
                );
            },
        );
        output.textures_delta.clear();
    }

    #[test]
    fn every_area_uses_the_supplied_rotation_and_entry_snaps_before_smoothing() {
        use openut_runtime::setup::scan::ScanHeight;
        use openut_runtime::setup::{Setup, SetupArea, SetupConfig};
        let mut motion = Motion::default();
        let mut view = Setup::new(SetupConfig::default()).view();
        let up = Quat::new(
            std::f64::consts::FRAC_1_SQRT_2,
            std::f64::consts::FRAC_1_SQRT_2,
            0.0,
            0.0,
        );
        for area in 0..8 {
            view.area = Some(SetupArea {
                index: area,
                height: if area < 4 {
                    ScanHeight::Low
                } else {
                    ScanHeight::High
                },
                wall: area % 4,
            });
            view.aim = Some(Aim { x: 0.0, y: 90.0 });
            view.orientation = Some(up);
            view.next_area_started = true;
            paint_motion(&mut motion, &view, 1.0 + f64::from(area) * 0.1);
            same_rotation(motion.pose.unwrap().orientation, up);
            // Leave a different interpolated pose behind before the next entry.
            view.orientation = Some(Quat::IDENTITY);
            paint_motion(&mut motion, &view, 1.05 + f64::from(area) * 0.1);
            assert!(quaternion_alignment(motion.pose.unwrap().orientation, up) < 1.0 - 1e-5);
        }
    }

    #[test]
    fn holding_uses_the_shared_direction_and_live_angles_before_filtering_done_counts() {
        use openut_runtime::setup::scan::{ScanConfig, ScanSettings};
        let defaults = ScanConfig::default().reach_angles();
        let custom = ScanConfig::try_from(ScanSettings {
            reach_up_deg: 42.0,
            reach_down_deg: 28.0,
            reach_side_deg: 47.0,
            ..ScanSettings::default()
        })
        .unwrap()
        .reach_angles();
        let cases = [
            Aim { x: 0.0, y: 41.0 },
            Aim { x: 0.0, y: 39.0 },
            Aim { x: 0.0, y: -26.0 },
            Aim { x: 0.0, y: -24.0 },
            Aim { x: 46.0, y: 0.0 },
            Aim { x: 44.0, y: 0.0 },
            Aim { x: -46.0, y: 0.0 },
            Aim { x: -44.0, y: 0.0 },
            Aim { x: 50.0, y: 42.0 },
            Aim { x: 45.0, y: 45.0 },
            Aim { x: 0.0, y: 120.0 },
        ];
        for angles in [defaults, custom] {
            for aim in cases.map(Some).into_iter().chain([None]) {
                let expected = reached_direction(aim, angles);
                assert_eq!(holding_direction([0; 4], aim, angles), expected);
                if let Some(index) = expected {
                    let mut marks = [0; 4];
                    marks[index] = 2;
                    assert_eq!(holding_direction(marks, aim, angles), None);
                }
            }
        }
        assert_eq!(holding_direction([0; 4], Some(cases[0]), defaults), Some(0));
        assert_eq!(holding_direction([0; 4], Some(cases[0]), custom), None);
        assert_eq!(holding_direction([0; 4], Some(cases[8]), defaults), Some(2));
        assert_eq!(holding_direction([0; 4], Some(cases[9]), defaults), Some(0));
    }
}
