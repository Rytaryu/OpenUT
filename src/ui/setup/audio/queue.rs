//! Refill returned packets while keeping enough PCM queued for coarse worker wakeups.

pub(super) const FRAMES: usize = 512;
// 6 * 512 / 48_000 = 64 ms. After the first packet finishes, 53.3 ms
// remains: enough for a 30 ms late return and a 16 ms worker wakeup.
// Keeping the packets small also keeps new cues below 100 ms of queue latency.
pub(super) const BUFFER_COUNT: usize = 6;
pub(super) type Samples = [[i16; 2]; FRAMES];

pub(super) fn feed<B, E>(
    buffers: &mut [B],
    mut ready: impl FnMut(&mut B) -> Result<bool, E>,
    mut render: impl FnMut() -> Option<Samples>,
    mut submit: impl FnMut(&mut B, Samples) -> Result<(), E>,
) -> Result<(), E> {
    for buffer in buffers {
        if ready(buffer)?
            && let Some(samples) = render()
        {
            submit(buffer, samples)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::setup::audio::{SAMPLE_RATE, render_packet, speech, test_voice_wav};
    use std::cell::RefCell;
    use std::time::Duration;

    const POLL_FRAMES: usize = SAMPLE_RATE as usize * 16 / 1_000;
    const RETURN_DELAY_FRAMES: usize = SAMPLE_RATE as usize * 30 / 1_000;

    #[derive(Default)]
    struct Packet {
        returned_at: Option<usize>,
    }

    struct Playback {
        start: usize,
        samples: Samples,
    }

    impl Playback {
        fn end(&self) -> usize {
            self.start + self.samples.len()
        }
    }

    #[derive(Default)]
    struct Driver {
        // Playback consumes PCM at 48 kHz, independently of when ready is reported.
        timeline: Vec<Playback>,
    }

    impl Driver {
        fn submit(&mut self, now: usize, packet: &mut Packet, samples: Samples) {
            let start = self.timeline.last().map_or(now, |last| last.end().max(now));
            let playback = Playback { start, samples };
            packet.returned_at = Some(playback.end() + RETURN_DELAY_FRAMES);
            self.timeline.push(playback);
        }

        fn gaps(&self) -> usize {
            self.timeline
                .windows(2)
                .filter(|pair| pair[0].end() != pair[1].start)
                .count()
        }
    }

    fn refill(
        buffers: &mut [Packet],
        driver: &RefCell<Driver>,
        now: usize,
        render: impl FnMut() -> Option<Samples>,
    ) {
        feed(
            buffers,
            |packet| Ok::<_, ()>(packet.returned_at.is_none_or(|at| at <= now)),
            render,
            |packet, samples| {
                driver.borrow_mut().submit(now, packet, samples);
                Ok(())
            },
        )
        .unwrap();
    }

    fn play_continuously(buffer_count: usize) -> Driver {
        let mut buffers: Vec<_> = (0..buffer_count).map(|_| Packet::default()).collect();
        let driver = RefCell::new(Driver::default());
        let mut rendered = 0;
        for now in (0..SAMPLE_RATE as usize * 10).step_by(POLL_FRAMES) {
            refill(&mut buffers, &driver, now, || {
                Some(std::array::from_fn(|_| {
                    rendered += 1;
                    [(rendered % 30_000 + 1) as i16; 2]
                }))
            });
        }
        driver.into_inner()
    }

    #[test]
    fn delayed_completions_and_coarse_polls_do_not_interrupt_continuous_pcm() {
        let driver = play_continuously(BUFFER_COUNT);
        assert_eq!(driver.gaps(), 0);
        assert_eq!(FRAMES * BUFFER_COUNT * 1_000 / SAMPLE_RATE as usize, 64);
        let mut expected = 0;
        for playback in driver.timeline {
            for frame in playback.samples {
                expected += 1;
                assert_eq!(frame, [(expected % 30_000 + 1) as i16; 2]);
            }
        }
        // The same driver and worker model reproduce the previous two-packet underrun.
        assert!(play_continuously(2).gaps() > 0);
    }

    #[test]
    fn delayed_completions_keep_actual_voice_packets_continuous() {
        let wav = test_voice_wav(24_000, 8000);
        let mut speech = speech::Speech::default();
        speech.say(&wav, Duration::from_millis(150));
        let mut voices = Vec::new();
        let mut buffers: [Packet; BUFFER_COUNT] = std::array::from_fn(|_| Packet::default());
        let driver = RefCell::new(Driver::default());
        for now in (0..SAMPLE_RATE as usize * 2).step_by(POLL_FRAMES) {
            refill(&mut buffers, &driver, now, || {
                render_packet(&mut voices, &mut speech)
            });
        }
        let driver = driver.into_inner();
        assert_eq!(driver.gaps(), 0, "the delayed driver must not break speech");
        let pcm: Vec<_> = driver
            .timeline
            .into_iter()
            .flat_map(|p| p.samples)
            .collect();
        let start = SAMPLE_RATE as usize * 150 / 1000;
        let end = start + 2 * 24_000;
        assert!(pcm[..start].iter().all(|sample| *sample == [0, 0]));
        assert!(
            pcm[start..end]
                .iter()
                .all(|sample| sample[0] > 0 && sample[0] == sample[1])
        );
        assert!(pcm[end..].iter().all(|sample| *sample == [0, 0]));
    }

    #[test]
    fn idle_cues_start_immediately_and_busy_cues_stay_below_one_hundred_ms() {
        let mut buffers: Vec<_> = (0..BUFFER_COUNT).map(|_| Packet::default()).collect();
        let driver = RefCell::new(Driver::default());
        refill(&mut buffers, &driver, 0, || None);
        assert!(driver.borrow().timeline.is_empty());
        // receiver.recv wakes an idle worker; there is no silent prefilled queue.
        let arrival = 17;
        refill(&mut buffers, &driver, arrival, || Some([[1, 2]; FRAMES]));
        assert_eq!(driver.borrow().timeline[0].start, arrival);

        let mut maximum_latency = 0;
        // Sweep events throughout playback, including just after each worker poll.
        for arrival in (1..SAMPLE_RATE as usize / 2).step_by(31) {
            let mut buffers: Vec<_> = (0..BUFFER_COUNT).map(|_| Packet::default()).collect();
            let driver = RefCell::new(Driver::default());
            for now in (0..SAMPLE_RATE as usize).step_by(POLL_FRAMES) {
                refill(&mut buffers, &driver, now, || {
                    Some([[1, if now >= arrival { 2 } else { 0 }]; FRAMES])
                });
            }
            let driver = driver.into_inner();
            assert_eq!(driver.gaps(), 0);
            let onset = driver
                .timeline
                .iter()
                .find(|playback| playback.samples[0][1] == 2)
                .unwrap()
                .start;
            maximum_latency = maximum_latency.max(onset - arrival);
        }
        assert!(
            maximum_latency < SAMPLE_RATE as usize / 10,
            "cue latency: {maximum_latency} frames"
        );
        assert!(maximum_latency <= FRAMES * BUFFER_COUNT + POLL_FRAMES);
    }

    #[test]
    fn pending_packets_are_never_rendered_or_reused() {
        let mut buffers: Vec<_> = (0..BUFFER_COUNT).map(|_| Packet::default()).collect();
        let driver = RefCell::new(Driver::default());
        refill(&mut buffers, &driver, 0, || Some([[1; 2]; FRAMES]));
        // Actual playback may already have ended; the driver still owns the packet.
        refill(&mut buffers, &driver, FRAMES, || {
            panic!("rendered a pending packet")
        });
        assert_eq!(driver.borrow().timeline.len(), BUFFER_COUNT);
    }

    #[test]
    fn real_ready_and_submit_errors_end_feeding_without_rendering_more_audio() {
        for fail_ready in [false, true] {
            let mut buffers = [(); BUFFER_COUNT];
            let mut rendered = 0;
            let result = feed(
                &mut buffers,
                |_| if fail_ready { Err(17) } else { Ok(true) },
                || {
                    rendered += 1;
                    Some([[1; 2]; FRAMES])
                },
                |_, _| Err(23),
            );
            assert_eq!(result, Err(if fail_ready { 17 } else { 23 }));
            assert_eq!(rendered, usize::from(!fail_ready));
        }
    }
}
