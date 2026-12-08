//! Causal velocity compensation for constant deceleration during prediction.

use crate::Vec3;

const WINDOW: usize = 5;
const MAX_GAP_US: u64 = 50_000;

#[derive(Clone, Copy, Debug, Default)]
struct Sample {
    received_us: u64,
    velocity: Vec3,
}

/// The five most recent usable velocities of one continuously tracked device.
/// Callers clear this history when tracking or velocity validation changes.
#[derive(Clone, Debug, Default)]
pub struct DecelHistory {
    samples: [Sample; WINDOW],
    len: usize,
}

impl DecelHistory {
    pub fn clear(&mut self) {
        self.len = 0;
    }

    /// Estimates deceleration without looking beyond the current sample.
    /// Non-decelerating samples are returned unchanged, including their bits.
    pub fn apply(&mut self, received_us: u64, velocity: Vec3, horizon_s: f64) -> Vec3 {
        if !finite(velocity) || !horizon_s.is_finite() || horizon_s <= 0.0 {
            self.clear();
            return velocity;
        }
        if self.len > 0 {
            let previous_us = self.samples[self.len - 1].received_us;
            if received_us <= previous_us || received_us - previous_us > MAX_GAP_US {
                self.clear();
            }
        }
        if self.len == WINDOW {
            self.samples.copy_within(1..WINDOW, 0);
            self.len -= 1;
        }
        self.samples[self.len] = Sample {
            received_us,
            velocity,
        };
        self.len += 1;
        if self.len < 3 {
            return velocity;
        }
        let speed = velocity.norm();
        if speed == 0.0 || !speed.is_finite() {
            return velocity;
        }

        let samples = &self.samples[..self.len];
        // Subtract integer timestamps before converting: absolute clock values
        // can exceed the exact-integer range of f64, but this window is short.
        let first = samples[0];
        let seconds = |sample: &Sample| (sample.received_us - first.received_us) as f64 * 1e-6;
        let mean_t = samples.iter().map(seconds).sum::<f64>() / self.len as f64;
        let mut covariance = Vec3::ZERO;
        let mut variance = 0.0;
        for sample in samples {
            let centered = seconds(sample) - mean_t;
            covariance = covariance + (sample.velocity - first.velocity) * centered;
            variance += centered * centered;
        }
        let acceleration = covariance * variance.recip();
        let previous = samples[self.len - 2];
        let interval_s = (received_us - previous.received_us) as f64 * 1e-6;
        let latest_acceleration = (velocity - previous.velocity) * interval_s.recip();
        let direction = velocity * speed.recip();
        let window_deceleration = -acceleration.dot(direction);
        let latest_deceleration = -latest_acceleration.dot(direction);
        if !window_deceleration.is_finite() || !latest_deceleration.is_finite() {
            self.clear();
            return velocity;
        }
        // A trailing slope may still contain old deceleration immediately after
        // acceleration resumes. The latest interval caps that estimate.
        compensate_velocity(
            velocity,
            window_deceleration.min(latest_deceleration),
            horizon_s,
        )
    }
}

/// Replaces velocity by predicted travel divided by the prediction horizon.
/// The returned vector has the original direction and no greater magnitude.
pub fn compensate_velocity(velocity: Vec3, decel_m_s2: f64, horizon_s: f64) -> Vec3 {
    if !finite(velocity)
        || !decel_m_s2.is_finite()
        || decel_m_s2 <= 0.0
        || !horizon_s.is_finite()
        || horizon_s <= 0.0
    {
        return velocity;
    }
    let speed = velocity.norm();
    if speed == 0.0 || !speed.is_finite() {
        return velocity;
    }
    let ratio = decel_m_s2 * horizon_s / speed;
    let factor = if ratio <= 1.0 {
        1.0 - ratio * 0.5
    } else {
        0.5 / ratio
    };
    if factor >= 1.0 {
        velocity
    } else {
        velocity * factor
    }
}

fn finite(vector: Vec3) -> bool {
    [vector.x, vector.y, vector.z]
        .into_iter()
        .all(f64::is_finite)
}

#[cfg(test)]
mod tests {
    use super::{DecelHistory, compensate_velocity};
    use crate::Vec3;

    fn direction() -> Vec3 {
        Vec3::new(2.0 / 7.0, -3.0 / 7.0, 6.0 / 7.0)
    }

    fn bits(vector: Vec3) -> [u64; 3] {
        [vector.x.to_bits(), vector.y.to_bits(), vector.z.to_bits()]
    }

    fn sequence(speeds: &[f64]) -> Vec<Vec3> {
        let mut history = DecelHistory::default();
        speeds
            .iter()
            .enumerate()
            .map(|(index, speed)| history.apply(index as u64 * 8_000, direction() * *speed, 0.025))
            .collect()
    }

    #[test]
    fn reacceleration_and_a_constant_tail_are_bit_exact_passthroughs() {
        let speeds = [1.0, 0.8, 0.6, 0.5, 0.6];
        let actual = sequence(&speeds);
        assert_eq!(bits(actual[4]), bits(direction() * 0.6));
        let constant = sequence(&[1.0, 0.8, 0.6, 0.5, 0.5, 0.5, 0.5]);
        for velocity in &constant[4..] {
            assert_eq!(bits(*velocity), bits(direction() * 0.5));
        }
    }

    #[test]
    fn the_latest_interval_caps_the_five_sample_deceleration() {
        let actual = sequence(&[1.0, 0.8, 0.6, 0.5, 0.49]);
        assert!((actual[4].norm() - 0.474_375).abs() < 1e-12);
        assert!((actual[4] - direction() * 0.474_375).norm() < 1e-12);
    }

    #[test]
    fn constant_acceleration_and_perpendicular_acceleration_are_not_weakened() {
        let actual = sequence(&[0.5, 0.6, 0.7, 0.8, 0.9]);
        for (index, velocity) in actual.into_iter().enumerate() {
            assert_eq!(
                bits(velocity),
                bits(direction() * (0.5 + index as f64 * 0.1))
            );
        }
        let mut history = DecelHistory::default();
        for (index, x) in [-0.2, -0.1, 0.0].into_iter().enumerate() {
            let original = Vec3::new(x, 1.0, 0.0);
            let velocity = history.apply(index as u64 * 8_000, original, 0.025);
            if index == 2 {
                assert_eq!(bits(velocity), bits(original));
            }
        }
    }

    #[test]
    fn branch_boundary_is_continuous_and_tiny_deceleration_tends_to_passthrough() {
        let velocity = direction();
        let left = compensate_velocity(velocity, 40.0 * (1.0 - 1e-12), 0.025);
        let exact = compensate_velocity(velocity, 40.0, 0.025);
        let right = compensate_velocity(velocity, 40.0 * (1.0 + 1e-12), 0.025);
        assert!((left - right).norm() < 1e-9);
        assert!((exact - velocity * 0.5).norm() < 1e-15);
        assert!((compensate_velocity(velocity, 1e-16, 0.025) - velocity).norm() < 1e-15);
        let with_negative_zero = Vec3::new(-0.0, 0.5, -0.7);
        assert_eq!(
            bits(compensate_velocity(with_negative_zero, 0.0, 0.025)),
            bits(with_negative_zero)
        );
    }

    #[test]
    fn timing_breaks_and_explicit_clear_restart_the_three_sample_warmup() {
        for last in [16_000, 8_000, 66_001] {
            let mut history = DecelHistory::default();
            for (time, speed) in [(0, 1.0), (8_000, 0.9), (16_000, 0.8)] {
                history.apply(time, direction() * speed, 0.025);
            }
            let current = direction() * 0.7;
            assert_eq!(bits(history.apply(last, current, 0.025)), bits(current));
            assert_eq!(
                bits(history.apply(last + 8_000, direction() * 0.6, 0.025)),
                bits(direction() * 0.6)
            );
            assert!(
                history
                    .apply(last + 16_000, direction() * 0.5, 0.025)
                    .norm()
                    < 0.5
            );
            history.clear();
            assert_eq!(
                bits(history.apply(last + 24_000, direction() * 0.4, 0.025)),
                bits(direction() * 0.4)
            );
        }
    }

    #[test]
    fn exactly_fifty_milliseconds_is_usable_and_large_absolute_clocks_are_stable() {
        let mut history = DecelHistory::default();
        history.apply(0, direction(), 0.025);
        history.apply(8_000, direction() * 0.9, 0.025);
        assert!(history.apply(58_000, direction() * 0.8, 0.025).norm() < 0.8);
        let mut late = DecelHistory::default();
        let mut early = DecelHistory::default();
        for (index, speed) in [1.0, 0.9, 0.8, 0.7, 0.6].into_iter().enumerate() {
            let offset = index as u64 * 8_000;
            assert_eq!(
                bits(late.apply(u64::MAX - 32_000 + offset, direction() * speed, 0.025)),
                bits(early.apply(offset, direction() * speed, 0.025))
            );
        }
    }

    #[test]
    fn disabled_or_invalid_inputs_clear_history_and_do_not_introduce_nonfinite_values() {
        for horizon in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            let mut history = DecelHistory::default();
            history.apply(0, direction(), 0.025);
            history.apply(8_000, direction() * 0.9, 0.025);
            let original = direction() * 0.8;
            assert_eq!(
                bits(history.apply(16_000, original, horizon)),
                bits(original)
            );
            assert_eq!(
                bits(history.apply(24_000, direction() * 0.7, 0.025)),
                bits(direction() * 0.7)
            );
            assert_eq!(history.len, 1);
        }
        for invalid in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let mut history = DecelHistory::default();
            history.apply(0, direction(), 0.025);
            let original = Vec3::new(invalid, 0.0, 1.0);
            assert_eq!(bits(history.apply(8_000, original, 0.025)), bits(original));
            assert_eq!(history.len, 0);
        }
        assert_eq!(compensate_velocity(Vec3::ZERO, 10.0, 0.025), Vec3::ZERO);
        let huge = Vec3::new(1e300, -1e300, 1e300);
        let result = compensate_velocity(huge, f64::MAX, f64::MAX);
        assert!(super::finite(result));
        assert!(result.norm() <= huge.norm());
    }

    #[test]
    fn generated_velocities_preserve_direction_and_never_increase_speed() {
        let mut state = 0x5a32_eb08_371d_42cf_u64;
        let mut random = || {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1);
            (state >> 11) as f64 / (1_u64 << 53) as f64
        };
        for _ in 0..10_000 {
            let original = Vec3::new(
                random() * 20.0 - 10.0,
                random() * 20.0 - 10.0,
                random() * 20.0 - 10.0,
            );
            let deceleration = random() * 200.0 - 100.0;
            let horizon = random() * 0.06;
            let result = compensate_velocity(original, deceleration, horizon);
            assert!(super::finite(result));
            assert!(result.norm() <= original.norm() * (1.0 + 1e-15));
            assert!(result.dot(original) >= 0.0);
            assert!((result.x * original.y - result.y * original.x).abs() < 1e-12);
            assert!((result.z * original.y - result.y * original.z).abs() < 1e-12);
        }
    }
}
