//! One setup voice, a replaceable waiting clip, and the effect gain envelope.

mod resample;

use std::time::Duration;

use super::SAMPLE_RATE;
use resample::SpeechSamples;

const FADE_OUT: u32 = SAMPLE_RATE * 80 / 1000;
const DUCK_ATTACK: u32 = SAMPLE_RATE * 50 / 1000;
const DUCK_RELEASE: u32 = SAMPLE_RATE * 300 / 1000;
const DUCK_GAIN: f32 = 0.501_187_2; // −6 dB

#[derive(Default)]
pub(super) struct Speech<'a> {
    playing: Option<Playing<'a>>,
    waiting: Option<Waiting<'a>>,
    duck: Duck,
}

struct Waiting<'a> {
    samples: SpeechSamples<'a>,
    frames: u128,
}

struct Playing<'a> {
    samples: SpeechSamples<'a>,
    fade_left: Option<u32>,
}

impl Playing<'_> {
    fn next_frame(&mut self) -> Option<[f32; 2]> {
        let frame = self.samples.next_frame()?;
        if let Some(left) = &mut self.fade_left {
            *left -= 1;
            let gain = *left as f32 / FADE_OUT as f32;
            Some(frame.map(|sample| sample * gain))
        } else {
            Some(frame)
        }
    }

    fn has_frames(&self) -> bool {
        self.fade_left != Some(0) && self.samples.has_frames()
    }
}

impl<'a> Speech<'a> {
    pub(super) fn say(&mut self, wav: &'a [u8], wait: Duration) {
        self.hush();
        self.waiting = SpeechSamples::from_wav(wav).map(|samples| Waiting {
            samples,
            frames: (wait.as_nanos() * u128::from(SAMPLE_RATE)).div_ceil(1_000_000_000),
        });
    }

    pub(super) fn hush(&mut self) {
        self.waiting = None;
        if let Some(playing) = &mut self.playing {
            // Another command must not restart the fade or raise its gain.
            playing.fade_left.get_or_insert(FADE_OUT);
        }
    }

    /// Waiting silence and release frames count toward the same output clock.
    pub(super) fn rendering(&self) -> bool {
        self.playing.is_some() || self.waiting.is_some() || self.duck.gain < 1.0
    }

    pub(super) fn mix(&mut self, effects: [f32; 2]) -> [f32; 2] {
        if self.playing.is_none()
            && self
                .waiting
                .as_ref()
                .is_some_and(|waiting| waiting.frames == 0)
            && let Some(waiting) = self.waiting.take()
        {
            self.playing = Some(Playing {
                samples: waiting.samples,
                fade_left: None,
            });
        }
        if let Some(waiting) = &mut self.waiting {
            waiting.frames = waiting.frames.saturating_sub(1);
        }

        let spoken = self.playing.as_mut().and_then(Playing::next_frame);
        if self
            .playing
            .as_ref()
            .is_some_and(|playing| !playing.has_frames())
        {
            self.playing = None;
        }
        let gain = self.duck.step(spoken.is_some());
        if let Some([left, right]) = spoken {
            keep_headroom([effects[0] * gain + left, effects[1] * gain + right])
        } else if gain == 1.0 {
            effects
        } else {
            effects.map(|sample| sample * gain)
        }
    }
}

fn keep_headroom(frame: [f32; 2]) -> [f32; 2] {
    // During the ducking attack, the tracked effects can still be louder
    // than their settled -6 dB levels. Compress only excess peaks and apply
    // the same gain to both channels. Effects alone keep their old mix.
    const KNEE: f32 = 0.99;
    const MARGIN: f32 = 0.0099;
    let peak = frame[0].abs().max(frame[1].abs());
    if peak <= KNEE {
        return frame;
    }
    let excess = peak - KNEE;
    let level = KNEE + MARGIN * (excess / (excess + MARGIN));
    frame.map(|sample| sample * (level / peak))
}

struct Duck {
    active: bool,
    start: f32,
    gain: f32,
    elapsed: u32,
}

impl Default for Duck {
    fn default() -> Self {
        Self {
            active: false,
            start: 1.0,
            gain: 1.0,
            elapsed: 0,
        }
    }
}

impl Duck {
    fn step(&mut self, active: bool) -> f32 {
        if active != self.active {
            self.active = active;
            self.start = self.gain;
            self.elapsed = 0;
        }
        let (target, frames) = if active {
            (DUCK_GAIN, DUCK_ATTACK)
        } else {
            (1.0, DUCK_RELEASE)
        };
        if self.gain != target {
            self.elapsed += 1;
            self.gain = if self.elapsed >= frames {
                target
            } else {
                self.start + (target - self.start) * (self.elapsed as f32 / frames as f32)
            };
        }
        self.gain
    }
}

#[cfg(test)]
mod tests;
