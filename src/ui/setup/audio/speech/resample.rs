//! Borrow 24 kHz mono PCM and interpolate it to 48 kHz stereo on demand.

// Positive odd offsets 1 through 23 in a symmetric 47-tap filter. Each
// tap is sinc(k/2) * I0(6 * sqrt(1 - (k/23)^2)) / I0(6), with
// sinc(x) = sin(pi*x)/(pi*x). The odd phase is normalized to unity DC.
const ODD_TAPS: [f32; 12] = [
    0.633_385_66,
    -0.202_531_96,
    0.111_727_6,
    -0.070_197_24,
    0.045_806_11,
    -0.029_852_249,
    0.018_969_884,
    -0.011_516_738,
    0.006_524_668,
    -0.003_328_973,
    0.001_424_938_6,
    -0.000_411_715_15,
];

const PCM_FORMAT: [u8; 16] = [1, 0, 1, 0, 0xc0, 0x5d, 0, 0, 0x80, 0xbb, 0, 0, 2, 0, 16, 0];

pub(super) struct SpeechSamples<'a> {
    pcm: &'a [[u8; 2]],
    position: usize,
}

impl<'a> SpeechSamples<'a> {
    pub(super) fn from_wav(wav: &'a [u8]) -> Option<Self> {
        Some(Self {
            pcm: pcm_data(wav)?,
            position: 0,
        })
    }

    pub(super) fn has_frames(&self) -> bool {
        self.position / 2 < self.pcm.len()
    }

    pub(super) fn next_frame(&mut self) -> Option<[f32; 2]> {
        if !self.has_frames() {
            return None;
        }
        let index = self.position / 2;
        let sample = if self.position.is_multiple_of(2) {
            pcm_sample(self.pcm.get(index))
        } else {
            // Center the filter between two source samples. Read the taps
            // directly from the WAV and zero-pad beyond either end.
            ODD_TAPS
                .iter()
                .enumerate()
                .map(|(offset, tap)| {
                    let left = index.checked_sub(offset).and_then(|i| self.pcm.get(i));
                    let right = self.pcm.get(index + 1 + offset);
                    pcm_sample(left) * tap + pcm_sample(right) * tap
                })
                .sum()
        };
        self.position += 1;
        Some([sample, sample])
    }
}

fn pcm_sample(bytes: Option<&[u8; 2]>) -> f32 {
    bytes.map_or(0.0, |bytes| {
        f32::from(i16::from_le_bytes(*bytes)) / 32_768.0
    })
}

fn pcm_data(wav: &[u8]) -> Option<&[[u8; 2]]> {
    if wav.get(..4)? != b"RIFF"
        || wav.get(8..12)? != b"WAVE"
        || u32::from_le_bytes(wav.get(4..8)?.try_into().ok()?) as usize
            != wav.len().checked_sub(8)?
    {
        return None;
    }
    let mut chunks = wav.get(12..)?;
    let mut have_format = false;
    let mut data = None;
    while !chunks.is_empty() {
        let size = u32::from_le_bytes(chunks.get(4..8)?.try_into().ok()?) as usize;
        let rest = chunks.get(8..)?;
        let chunk = rest.get(..size)?;
        match chunks.get(..4)? {
            b"fmt " if !have_format => {
                // Plain PCM accepts a 16-byte format, or a zero-length extension.
                if chunk.get(..16)? != PCM_FORMAT || !matches!(chunk.get(16..)?, [] | [0, 0]) {
                    return None;
                }
                have_format = true;
            }
            b"data" if have_format && data.is_none() => {
                let (frames, remainder) = chunk.as_chunks::<2>();
                if frames.is_empty() || !remainder.is_empty() {
                    return None;
                }
                data = Some(frames);
            }
            b"fmt " | b"data" => return None,
            _ => {}
        }
        chunks = rest.get(size..)?.get(size % 2..)?;
    }
    data
}

#[cfg(test)]
mod tests;
