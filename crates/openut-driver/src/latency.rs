//! Exact, clock-independent latency summaries. Times and samples are in microseconds.

const WINDOW_US: u64 = 10_000_000;

#[derive(Default)]
pub(crate) struct Latency {
    window_start_us: Option<u64>,
    last_frame_us: Option<u64>,
    intervals_us: Vec<u64>,
    waits_us: Vec<u64>,
}

impl Latency {
    /// Closes elapsed windows before admitting the current frame and its poses.
    pub(crate) fn frame(&mut self, at_us: u64) -> Option<Summary> {
        // A regressing clock must neither reopen an old window nor exaggerate
        // the interval when it catches up again.
        let at_us = self.last_frame_us.map_or(at_us, |last| at_us.max(last));
        let start = *self.window_start_us.get_or_insert(at_us);
        let elapsed = at_us.saturating_sub(start);
        let summary = if elapsed >= WINDOW_US {
            let summary = (!self.waits_us.is_empty()).then(|| Summary {
                runframe_interval: Distribution::of(&mut self.intervals_us),
                pose_wait: Distribution::of(&mut self.waits_us),
                updates: self.waits_us.len(),
            });
            self.intervals_us.clear();
            self.waits_us.clear();
            // Skip empty windows without drifting the original ten-second grid.
            self.window_start_us = Some(at_us - elapsed % WINDOW_US);
            summary
        } else {
            None
        };
        if let Some(last) = self.last_frame_us {
            self.intervals_us.push(at_us.saturating_sub(last));
        }
        self.last_frame_us = Some(at_us);
        summary
    }

    /// Records one successful Sample publication, including repeats in a frame.
    pub(crate) fn pose(&mut self, wait_us: u64) {
        self.waits_us.push(wait_us);
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Distribution {
    pub(crate) p50_us: f64,
    pub(crate) p95_us: u64,
    pub(crate) max_us: u64,
}

impl Distribution {
    fn of(values: &mut [u64]) -> Self {
        if values.is_empty() {
            return Self::default();
        }
        values.sort_unstable();
        let len = values.len();
        // Median averages the middle pair for even lengths. Divide before
        // adding so even u64::MAX samples cannot overflow an integer sum.
        let p50_us = values[(len - 1) / 2] as f64 / 2.0 + values[len / 2] as f64 / 2.0;
        // Nearest-rank p95: ceil(0.95 * len) - 1, without multiplying len.
        Self {
            p50_us,
            p95_us: values[len - len / 20 - 1],
            max_us: values[len - 1],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Summary {
    pub(crate) runframe_interval: Distribution,
    pub(crate) pose_wait: Distribution,
    pub(crate) updates: usize,
}

impl Summary {
    pub(crate) fn line(self) -> String {
        format!(
            "openut: latency runframe_interval_ms p50={:.1} p95={:.1} max={:.1} pose_wait_ms p50={:.1} p95={:.1} max={:.1} updates={}",
            self.runframe_interval.p50_us / 1_000.0,
            self.runframe_interval.p95_us as f64 / 1_000.0,
            self.runframe_interval.max_us as f64 / 1_000.0,
            self.pose_wait.p50_us / 1_000.0,
            self.pose_wait.p95_us as f64 / 1_000.0,
            self.pose_wait.max_us as f64 / 1_000.0,
            self.updates,
        )
    }
}

#[cfg(test)]
mod tests;
