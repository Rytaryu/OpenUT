//! Font-independent dashboard dimensions and animation geometry.

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Rect {
    pub(super) x: f32,
    pub(super) y: f32,
    pub(super) width: f32,
    pub(super) height: f32,
}

impl Rect {
    pub(super) const fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub(super) fn contains(self, x: f32, y: f32) -> bool {
        x >= self.x && y >= self.y && x <= self.x + self.width && y <= self.y + self.height
    }
}

pub(super) const SCREEN: Rect = Rect::new(0.0, 0.0, 1280.0, 720.0);
pub(super) const STATUS_MARK: Rect = Rect::new(64.0, 62.0, 44.0, 44.0);
pub(super) const HEADLINE: Rect = Rect::new(128.0, 56.0, 1088.0, 56.0);
pub(super) const ACTION: Rect = Rect::new(128.0, 124.0, 1088.0, 42.0);
pub(super) const DEVICE_AREA: Rect = Rect::new(64.0, 190.0, 1152.0, 100.0);
pub(super) const MIDDLE: Rect = Rect::new(64.0, 314.0, 1152.0, 214.0);
pub(super) const FIGURE_EIGHT: Rect = Rect::new(172.0, 337.0, 400.0, 168.0);
pub(super) const PROGRESS: Rect = Rect::new(668.0, 371.0, 440.0, 68.0);
pub(super) const PROGRESS_BAR: Rect = Rect::new(668.0, 455.0, 440.0, 16.0);
pub(super) const GUIDE_PHASE: f32 = 0.16;
pub(super) const TRAIL_LENGTH: f32 = 0.12;

/// Flat order is left controller, right controller, then up to eight trackers.
pub(super) fn card_rect(index: usize) -> Option<Rect> {
    let x = match index {
        0..=1 => DEVICE_AREA.x + 108.0 * index as f32,
        2..=9 => DEVICE_AREA.x + 240.0 + 108.0 * (index - 2) as f32,
        _ => return None,
    };
    Some(Rect::new(x, DEVICE_AREA.y, 96.0, DEVICE_AREA.height))
}

#[cfg(test)]
pub(super) fn device_row_width(tracker_count: usize) -> f32 {
    let trackers = tracker_count.min(8);
    if trackers == 0 {
        204.0
    } else {
        240.0 + trackers as f32 * 96.0 + (trackers - 1) as f32 * 12.0
    }
}

pub(super) fn step_column(index: usize, count: usize) -> Option<Rect> {
    (matches!(count, 2 | 3) && index < count).then(|| {
        let left = 64.0 + (3 - count) as f32 * 192.0;
        Rect::new(left + index as f32 * 384.0, 314.0, 384.0, 214.0)
    })
}

pub(super) fn step_picture(index: usize, count: usize) -> Option<Rect> {
    step_column(index, count).map(|column| {
        if index + 1 == count {
            Rect::new(column.x + 82.0, 342.0, 220.0, 92.0)
        } else {
            Rect::new(column.x + 128.0, 340.0, 128.0, 96.0)
        }
    })
}

pub(super) fn step_text(index: usize, count: usize) -> Option<Rect> {
    step_column(index, count).map(|column| Rect::new(column.x + 12.0, 454.0, 360.0, 40.0))
}

pub(super) fn step_frame(index: usize, count: usize) -> Option<Rect> {
    step_column(index, count).map(|column| Rect::new(column.x + 12.0, 324.0, 360.0, 194.0))
}

pub(super) fn chevron(index: usize, count: usize) -> Option<Rect> {
    step_column(index, count)
        .filter(|_| index + 1 < count)
        .map(|column| Rect::new(column.x + 375.0, 374.0, 18.0, 32.0))
}

#[cfg(test)]
pub(super) fn button_rect(measured_label_width: f32) -> Rect {
    control_rect(measured_label_width, false, false)
}

pub(super) fn control_rect(measured_label_width: f32, filled: bool, right: bool) -> Rect {
    let width = (measured_label_width.max(0.0) + 80.0).max(if filled { 240.0 } else { 0.0 });
    Rect::new(
        if right { 1216.0 - width } else { 64.0 },
        584.0,
        width,
        80.0,
    )
}

/// A frame number comes from the dashboard timer, never from the drawing time.
/// Interval zero represents the degraded, non-animated presentation.
pub(super) fn rock_angle(frame: u64, interval_ms: u64, moving: bool) -> f32 {
    if !moving {
        return 0.0;
    }
    match interval_ms {
        100 => [12.0, 0.0, -12.0, 0.0][(frame % 4) as usize],
        200 => [12.0, -12.0][(frame % 2) as usize],
        _ => 12.0,
    }
}

pub(super) fn counted_phase(counted_ms: u64) -> f32 {
    (counted_ms % 2500) as f32 / 2500.0
}

const CURVE_SEGMENTS: usize = 480;
type Point = (f32, f32);

pub(super) struct FigureEight {
    points: Vec<Point>,
    lengths: Vec<f32>,
    total: f32,
}

impl FigureEight {
    pub(super) fn new(width: f32, height: f32, line: f32) -> Self {
        let center = (width.max(0.0) / 2.0, height.max(0.0) / 2.0);
        let a = (center.0 - line.max(0.0) * 2.5).max(0.0);
        let mut points = Vec::with_capacity(CURVE_SEGMENTS + 1);
        let mut lengths = Vec::with_capacity(CURVE_SEGMENTS + 1);
        let mut total = 0.0;
        for index in 0..=CURVE_SEGMENTS {
            let t = std::f32::consts::FRAC_PI_2
                + std::f32::consts::TAU * index as f32 / CURVE_SEGMENTS as f32;
            let (sin, cos) = t.sin_cos();
            let divisor = 1.0 + sin * sin;
            let point = (
                center.0 + a * cos / divisor,
                center.1 + a * sin * cos / divisor,
            );
            if let Some(&(x, y)) = points.last() {
                total += f32::hypot(point.0 - x, point.1 - y);
            }
            points.push(point);
            lengths.push(total);
        }
        Self {
            points,
            lengths,
            total,
        }
    }

    pub(super) fn points(&self) -> &[Point] {
        &self.points
    }

    pub(super) fn at(&self, phase: f32) -> Point {
        let phase = if phase.is_finite() {
            phase.rem_euclid(1.0)
        } else {
            0.0
        };
        let distance = phase * self.total;
        let index = self
            .lengths
            .partition_point(|&length| length < distance)
            .clamp(1, CURVE_SEGMENTS);
        let before = self.points[index - 1];
        let after = self.points[index];
        let length = self.lengths[index] - self.lengths[index - 1];
        let fraction = if length > 0.0 {
            (distance - self.lengths[index - 1]) / length
        } else {
            0.0
        };
        (
            before.0 + (after.0 - before.0) * fraction,
            before.1 + (after.1 - before.1) * fraction,
        )
    }

    /// The end may pass one to wrap a trail through the center crossing.
    pub(super) fn span(&self, from: f32, to: f32) -> Vec<Point> {
        let length = (to - from).clamp(0.0, 1.0);
        if !length.is_finite() || !from.is_finite() {
            return vec![self.at(0.0)];
        }
        let segments = (length * CURVE_SEGMENTS as f32).ceil().max(2.0) as usize;
        (0..=segments)
            .map(|index| self.at(from + length * index as f32 / segments as f32))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_dashboard_rectangles_match_the_design_table() {
        assert_eq!(SCREEN, Rect::new(0.0, 0.0, 1280.0, 720.0));
        assert_eq!(STATUS_MARK, Rect::new(64.0, 62.0, 44.0, 44.0));
        assert_eq!(HEADLINE, Rect::new(128.0, 56.0, 1088.0, 56.0));
        assert_eq!(ACTION, Rect::new(128.0, 124.0, 1088.0, 42.0));
        assert_eq!(DEVICE_AREA, Rect::new(64.0, 190.0, 1152.0, 100.0));
        assert_eq!(MIDDLE, Rect::new(64.0, 314.0, 1152.0, 214.0));
        assert_eq!(FIGURE_EIGHT, Rect::new(172.0, 337.0, 400.0, 168.0));
        assert_eq!(PROGRESS, Rect::new(668.0, 371.0, 440.0, 68.0));
        assert_eq!(PROGRESS_BAR, Rect::new(668.0, 455.0, 440.0, 16.0));
    }

    #[test]
    fn two_controllers_and_zero_to_eight_trackers_fit_the_device_area() {
        for trackers in 0..=8 {
            let cards: Vec<_> = (0..trackers + 2)
                .map(|index| card_rect(index).unwrap())
                .collect();
            assert_eq!(cards[0], Rect::new(64.0, 190.0, 96.0, 100.0));
            assert_eq!(cards[1], Rect::new(172.0, 190.0, 96.0, 100.0));
            for (index, pair) in cards.windows(2).enumerate() {
                assert_eq!(
                    pair[1].x - (pair[0].x + pair[0].width),
                    if index == 1 { 36.0 } else { 12.0 }
                );
            }
            let last = cards.last().unwrap();
            assert_eq!(
                last.x + last.width - DEVICE_AREA.x,
                device_row_width(trackers)
            );
            assert!(last.x + last.width <= DEVICE_AREA.x + DEVICE_AREA.width);
        }
        assert_eq!(device_row_width(8), 1092.0);
        assert_eq!(device_row_width(usize::MAX), 1092.0);
        assert_eq!(card_rect(10), None);
        assert_eq!(card_rect(usize::MAX), None);
    }

    #[test]
    fn step_pictures_text_frames_and_chevrons_match_the_three_columns() {
        for index in 0..3 {
            let x = 64.0 + index as f32 * 384.0;
            assert_eq!(
                step_column(index, 3),
                Some(Rect::new(x, 314.0, 384.0, 214.0))
            );
            assert_eq!(
                step_frame(index, 3),
                Some(Rect::new(x + 12.0, 324.0, 360.0, 194.0))
            );
            assert_eq!(
                step_text(index, 3),
                Some(Rect::new(x + 12.0, 454.0, 360.0, 40.0))
            );
            let picture = step_picture(index, 3).unwrap();
            assert_eq!(picture.x + picture.width / 2.0, x + 192.0);
            assert_eq!(picture.y + picture.height / 2.0, 388.0);
        }
        assert_eq!(
            step_picture(0, 3),
            Some(Rect::new(192.0, 340.0, 128.0, 96.0))
        );
        assert_eq!(
            step_picture(2, 3),
            Some(Rect::new(914.0, 342.0, 220.0, 92.0))
        );
        assert_eq!(chevron(0, 3), Some(Rect::new(439.0, 374.0, 18.0, 32.0)));
        assert_eq!(chevron(1, 3), Some(Rect::new(823.0, 374.0, 18.0, 32.0)));
        assert_eq!(step_frame(3, 3), None);
        assert_eq!(step_column(usize::MAX, 3), None);
        assert_eq!(chevron(2, 3), None);
    }

    #[test]
    fn two_steps_keep_the_column_sizes_and_are_centered_with_one_chevron() {
        assert_eq!(
            step_column(0, 2),
            Some(Rect::new(256.0, 314.0, 384.0, 214.0))
        );
        assert_eq!(
            step_column(1, 2),
            Some(Rect::new(640.0, 314.0, 384.0, 214.0))
        );
        assert_eq!(
            step_picture(0, 2),
            Some(Rect::new(384.0, 340.0, 128.0, 96.0))
        );
        assert_eq!(
            step_picture(1, 2),
            Some(Rect::new(722.0, 342.0, 220.0, 92.0))
        );
        assert_eq!(
            step_frame(0, 2),
            Some(Rect::new(268.0, 324.0, 360.0, 194.0))
        );
        assert_eq!(step_text(1, 2), Some(Rect::new(652.0, 454.0, 360.0, 40.0)));
        assert_eq!(chevron(0, 2), Some(Rect::new(631.0, 374.0, 18.0, 32.0)));
        assert_eq!(chevron(1, 2), None);
        for count in [0, 1, 4, usize::MAX] {
            assert_eq!(step_column(0, count), None);
        }
        assert_eq!(step_column(2, 2), None);
    }

    #[test]
    fn button_hit_area_uses_measured_text_and_has_no_extra_click_margin() {
        let button = button_rect(417.0);
        assert_eq!(button, Rect::new(64.0, 584.0, 497.0, 80.0));
        for (x, y) in [(64.0, 584.0), (561.0, 664.0), (300.0, 624.0)] {
            assert!(button.contains(x, y));
        }
        for (x, y) in [
            (63.0, 624.0),
            (562.0, 624.0),
            (300.0, 583.0),
            (300.0, 665.0),
        ] {
            assert!(!button.contains(x, y));
        }
        assert!(!button.contains(f32::NAN, 624.0));
        assert_eq!(button_rect(257.0).width, 337.0);
    }

    #[test]
    fn finish_retry_and_start_rectangles_cannot_overlap() {
        let finish = control_rect(64.0, true, false);
        assert_eq!(finish, Rect::new(64.0, 584.0, 240.0, 80.0));
        let retry = control_rect(128.0, false, true);
        assert_eq!(retry, Rect::new(1008.0, 584.0, 208.0, 80.0));
        let back = control_rect(64.0, false, true);
        assert_eq!(back, Rect::new(1072.0, 584.0, 144.0, 80.0));
        let start = control_rect(417.0, true, false);
        assert!(finish.x + finish.width < retry.x);
        assert!(start.x + start.width < retry.x);
        assert!(start.x + start.width < back.x);
        assert_eq!(start, button_rect(417.0));
    }

    #[test]
    fn rocking_uses_the_frame_and_degradation_stage_only() {
        assert_eq!(
            (0..8)
                .map(|frame| rock_angle(frame, 100, true))
                .collect::<Vec<_>>(),
            [12.0, 0.0, -12.0, 0.0, 12.0, 0.0, -12.0, 0.0]
        );
        assert_eq!(
            (0..4)
                .map(|frame| rock_angle(frame, 200, true))
                .collect::<Vec<_>>(),
            [12.0, -12.0, 12.0, -12.0]
        );
        for frame in 0..8 {
            assert_eq!(rock_angle(frame, 0, true), 12.0);
            for interval in [0, 100, 200] {
                assert_eq!(rock_angle(frame, interval, false), 0.0);
            }
        }
    }

    fn near(point: Point, expected: Point) {
        assert!(
            f32::hypot(point.0 - expected.0, point.1 - expected.1) < 0.01,
            "{point:?} versus {expected:?}"
        );
    }

    #[test]
    fn the_figure_eight_starts_at_the_crossing_and_uses_arc_length() {
        let curve = FigureEight::new(400.0, 168.0, 6.0);
        assert_eq!(curve.points().len(), 481);
        near(curve.at(0.0), (200.0, 84.0));
        near(curve.at(0.25), (15.0, 84.0));
        near(curve.at(0.5), (200.0, 84.0));
        near(curve.at(0.75), (385.0, 84.0));
        near(curve.at(1.0), curve.at(0.0));
        near(curve.at(-0.25), curve.at(0.75));
        let first = curve.at(0.01);
        assert!(first.0 < 200.0 && first.1 < 84.0);
        let lengths: Vec<_> = (0..4)
            .map(|quarter| {
                curve
                    .span(quarter as f32 / 4.0, (quarter + 1) as f32 / 4.0)
                    .windows(2)
                    .map(|points| f32::hypot(points[1].0 - points[0].0, points[1].1 - points[0].1))
                    .sum::<f32>()
            })
            .collect();
        assert!(
            lengths
                .iter()
                .all(|length| (length - lengths[0]).abs() < 0.01)
        );
        let trail = curve.span(GUIDE_PHASE - TRAIL_LENGTH, GUIDE_PHASE);
        near(*trail.last().unwrap(), curve.at(GUIDE_PHASE));
        let step = FigureEight::new(220.0, 92.0, 4.5);
        near(step.at(0.25), (11.25, 46.0));
    }

    #[test]
    fn dot_phase_comes_only_from_counted_milliseconds_and_is_stable_for_large_values() {
        assert_eq!(counted_phase(0), 0.0);
        assert_eq!(counted_phase(625), 0.25);
        assert_eq!(counted_phase(1250), 0.5);
        assert_eq!(counted_phase(2500), 0.0);
        assert_eq!(counted_phase(3125), 0.25);
        assert_eq!(counted_phase(u64::MAX), (u64::MAX % 2500) as f32 / 2500.0);
        let curve = FigureEight::new(400.0, 168.0, 6.0);
        near(curve.at(counted_phase(625)), (15.0, 84.0));
        assert_eq!(curve.at(counted_phase(625)), curve.at(counted_phase(625)));
    }
}
