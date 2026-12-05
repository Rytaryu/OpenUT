//! Plays the embedded setup cues on a worker independent of repainting.

pub(in crate::ui) use openut::run::setup_cue::SetupCue as Cue;

const SAMPLE_RATE: u32 = 48_000;
const WAVS: [&[u8]; 11] = [
    include_bytes!("../../../docs/design/ui/sound/setup-mark-1.wav"),
    include_bytes!("../../../docs/design/ui/sound/setup-mark-2.wav"),
    include_bytes!("../../../docs/design/ui/sound/setup-mark-3.wav"),
    include_bytes!("../../../docs/design/ui/sound/setup-mark-4.wav"),
    include_bytes!("../../../docs/design/ui/sound/setup-mark-5.wav"),
    include_bytes!("../../../docs/design/ui/sound/setup-mark-6.wav"),
    include_bytes!("../../../docs/design/ui/sound/setup-mark-7.wav"),
    include_bytes!("../../../docs/design/ui/sound/setup-area-done.wav"),
    include_bytes!("../../../docs/design/ui/sound/setup-area-start.wav"),
    include_bytes!("../../../docs/design/ui/sound/disconnect.wav"),
    include_bytes!("../../../docs/design/ui/sound/connect.wav"),
];

fn cue_index(cue: Cue) -> Option<usize> {
    match cue {
        Cue::Mark(n @ 1..=7) => Some(usize::from(n - 1)),
        Cue::AreaDone => Some(7),
        Cue::AreaStarted => Some(8),
        Cue::TrackingLost => Some(9),
        Cue::TrackingRestored => Some(10),
        Cue::Mark(_) => None,
    }
}

fn pitch_gain(cue: Cue, pitch: f32, gain: f32) -> (f64, f32) {
    if matches!(cue, Cue::Mark(_)) {
        let cents = (pitch * 2.0 - 1.0) * 12.0;
        let decibels = (gain * 2.0 - 1.0) * 0.8;
        (
            2.0_f64.powf(f64::from(cents) / 1200.0),
            10.0_f32.powf(decibels / 20.0),
        )
    } else {
        (1.0, 1.0)
    }
}

fn decode_wave(source: &[u8]) -> Option<Vec<[f32; 2]>> {
    if source.get(..4)? != b"RIFF" || source.get(8..12)? != b"WAVE" {
        return None;
    }
    // The adopted assets use 24-bit, 48 kHz stereo linear PCM.
    let expected = [1, 0, 2, 0, 0x80, 0xbb, 0, 0, 0, 0x65, 4, 0, 6, 0, 24, 0];
    let mut chunks = source.get(12..)?;
    let mut format_ok = false;
    let mut samples = None;
    while !chunks.is_empty() {
        let size = u32::from_le_bytes(chunks.get(4..8)?.try_into().ok()?) as usize;
        let body = chunks.get(8..)?.get(..size)?;
        match chunks.get(..4)? {
            b"fmt " => format_ok = body.starts_with(&expected),
            b"data" => samples = Some(body),
            _ => {}
        }
        chunks = chunks.get(8..)?.get(size..)?.get((size % 2)..)?;
    }
    let samples = samples?;
    let (frames, trailing) = samples.as_chunks::<6>();
    if !format_ok || frames.is_empty() || !trailing.is_empty() {
        return None;
    }
    let sample = |bytes: &[u8]| {
        i32::from_le_bytes([0, bytes[0], bytes[1], bytes[2]]) as f32 / 2_147_483_648.0
    };
    Some(
        frames
            .iter()
            .map(|frame| [sample(&frame[..3]), sample(&frame[3..])])
            .collect(),
    )
}

struct Voice<'a> {
    frames: &'a [[f32; 2]],
    position: f64,
    speed: f64,
    gain: f32,
}

impl Voice<'_> {
    fn next_frame(&mut self) -> Option<[f32; 2]> {
        let index = self.position as usize;
        let first = *self.frames.get(index)?;
        let second = self.frames.get(index + 1).copied().unwrap_or(first);
        let fraction = self.position.fract() as f32;
        self.position += self.speed;
        Some(std::array::from_fn(|channel| {
            (first[channel] + fraction * (second[channel] - first[channel])) * self.gain
        }))
    }
}

fn mix_frame(voices: &mut [Voice<'_>]) -> [f32; 2] {
    let mut mixed = [0.0; 2];
    for voice in voices {
        if let Some([left, right]) = voice.next_frame() {
            mixed[0] += left;
            mixed[1] += right;
        }
    }
    mixed
}

#[cfg(windows)]
mod playback {
    use super::{Cue, Voice, WAVS, cue_index, decode_wave, mix_frame, pitch_gain, wave_out};
    use std::hash::{BuildHasher, RandomState};
    use std::sync::mpsc::{self, Receiver, SyncSender};
    use std::thread;
    use std::time::Duration;

    const VOICE_LIMIT: usize = 16;

    pub(in crate::ui) struct SetupAudio(SyncSender<Cue>);

    impl SetupAudio {
        pub(in crate::ui) fn new() -> Self {
            let (sender, receiver) = mpsc::sync_channel(VOICE_LIMIT);
            let _ = thread::Builder::new()
                .name("openut-setup-audio".into())
                .spawn(move || play(receiver));
            Self(sender)
        }

        pub(in crate::ui) fn sender(&self) -> SyncSender<Cue> {
            self.0.clone()
        }
    }

    fn play(receiver: Receiver<Cue>) {
        let sounds = WAVS.map(decode_wave);
        let mut random = RandomState::new().hash_one(0_u8).max(1);
        let mut voices = Vec::with_capacity(VOICE_LIMIT);
        let mut device = None;
        loop {
            if voices.is_empty() && device.as_ref().is_none_or(wave_out::Device::idle) {
                let Ok(cue) = receiver.recv() else { break };
                if device.is_none() {
                    device = wave_out::Device::open();
                }
                if device.is_none() {
                    continue;
                }
                add_voice(cue, &sounds, &mut random, &mut voices);
            }
            for cue in receiver.try_iter().take(VOICE_LIMIT) {
                add_voice(cue, &sounds, &mut random, &mut voices);
            }
            let Some(device) = &mut device else { break };
            if device
                .feed(|| {
                    if voices.is_empty() {
                        return None;
                    }
                    let samples = std::array::from_fn(|_| {
                        mix_frame(&mut voices).map(|sample| {
                            (sample * 32_768.0).round().clamp(-32_768.0, 32_767.0) as i16
                        })
                    });
                    voices.retain(|voice| (voice.position as usize) < voice.frames.len());
                    Some(samples)
                })
                .is_err()
            {
                return;
            }
            if !device.idle() {
                thread::sleep(Duration::from_millis(2));
            }
        }
    }

    fn add_voice<'a>(
        cue: Cue,
        sounds: &'a [Option<Vec<[f32; 2]>>],
        random: &mut u64,
        voices: &mut Vec<Voice<'a>>,
    ) {
        if voices.len() < VOICE_LIMIT
            && let Some(frames) = cue_index(cue).and_then(|index| sounds[index].as_deref())
        {
            let (speed, gain) = pitch_gain(cue, next_random(random), next_random(random));
            voices.push(Voice {
                frames,
                position: 0.0,
                speed,
                gain,
            });
        }
    }

    fn next_random(state: &mut u64) -> f32 {
        *state ^= *state << 13;
        *state ^= *state >> 7;
        *state ^= *state << 17;
        (*state >> 40) as f32 / 16_777_216.0
    }
}

#[cfg(windows)]
pub(in crate::ui) use playback::SetupAudio;

#[cfg(windows)]
mod wave_out;

#[cfg(any(windows, test))]
mod queue;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adopts_the_success_sounds_and_existing_tracking_sounds() {
        for (index, cue) in (1..=7)
            .map(Cue::Mark)
            .chain([
                Cue::AreaDone,
                Cue::AreaStarted,
                Cue::TrackingLost,
                Cue::TrackingRestored,
            ])
            .enumerate()
        {
            assert_eq!(cue_index(cue), Some(index));
            let frames = decode_wave(WAVS[index]).unwrap();
            assert!(frames.len() > SAMPLE_RATE as usize / 2);
            assert!(frames.iter().flatten().any(|&sample| sample != 0.0));
        }
        assert_eq!(cue_index(Cue::Mark(0)), None);
        assert_eq!(cue_index(Cue::Mark(8)), None);
        assert!(decode_wave(&WAVS[0][..40]).is_none());
    }

    #[test]
    fn only_marks_vary_by_the_documented_pitch_and_gain() {
        for (unit, sign) in [(0.0, -1.0), (0.5, 0.0), (1.0, 1.0)] {
            let (speed, gain) = pitch_gain(Cue::Mark(1), unit, unit);
            assert!((speed.log2() * 1200.0 - 12.0 * f64::from(sign)).abs() < 0.001);
            assert!((gain.log10() * 20.0 - 0.8 * sign).abs() < 0.001);
            for cue in [
                Cue::AreaDone,
                Cue::AreaStarted,
                Cue::TrackingLost,
                Cue::TrackingRestored,
            ] {
                assert_eq!(pitch_gain(cue, unit, unit), (1.0, 1.0));
            }
        }
    }

    #[test]
    fn overlapping_cues_mix_without_stopping_the_first() {
        let mut voices = [
            Voice {
                frames: &[[0.5, 0.0], [0.0, 1.0]],
                position: 0.0,
                speed: 0.5,
                gain: 0.5,
            },
            Voice {
                frames: &[[0.0, -0.5]],
                position: 0.0,
                speed: 1.0,
                gain: 1.0,
            },
        ];
        assert_eq!(mix_frame(&mut voices), [0.25, -0.5]);
        assert_eq!(mix_frame(&mut voices), [0.125, 0.25]);
        assert_eq!(mix_frame(&mut voices), [0.0, 0.5]);
    }
}
