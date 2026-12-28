use std::f64::consts::TAU;

use super::*;

fn synthetic_wav(samples: &[i16]) -> Vec<u8> {
    let size = u32::try_from(samples.len() * 2).unwrap();
    let mut wav = b"RIFF".to_vec();
    wav.extend_from_slice(&(36 + size).to_le_bytes());
    wav.extend_from_slice(
        b"WAVEfmt \x10\0\0\0\x01\0\x01\0\xc0\x5d\0\0\x80\xbb\0\0\x02\0\x10\0data",
    );
    wav.extend_from_slice(&size.to_le_bytes());
    wav.extend(samples.iter().flat_map(|sample| sample.to_le_bytes()));
    wav
}

fn set_riff_length(wav: &mut [u8]) {
    let size = u32::try_from(wav.len() - 8).unwrap();
    wav[4..8].copy_from_slice(&size.to_le_bytes());
}

#[test]
fn pcm_is_borrowed_and_even_frames_match_the_source_in_both_channels() {
    let input = [i16::MIN, 0, 12345, i16::MAX, -104];
    let wav = synthetic_wav(&input);
    let mut samples = SpeechSamples::from_wav(&wav).unwrap();
    assert!(std::ptr::eq(
        samples.pcm.as_ptr().cast::<u8>(),
        wav[44..].as_ptr()
    ));
    for expected in input {
        assert!(samples.has_frames());
        let [left, right] = samples.next_frame().unwrap();
        assert_eq!(left, f32::from(expected) / 32_768.0);
        assert_eq!(right, left);
        let [left, right] = samples.next_frame().unwrap();
        assert_eq!(right, left);
        assert!(left.is_finite());
    }
    assert!(!samples.has_frames());
    assert_eq!(samples.next_frame(), None);
    assert_eq!(samples.next_frame(), None);
}

#[test]
fn malformed_or_wrong_format_waves_return_no_speech() {
    let wav = synthetic_wav(&[100, 200]);
    for end in 0..wav.len() {
        assert!(SpeechSamples::from_wav(&wav[..end]).is_none(), "end {end}");
    }
    for (index, value) in [
        (0, b'X'),
        (8, b'X'),
        (4, 0),
        (20, 3), // Floating point.
        (22, 2), // Stereo.
        (24, 0), // Wrong sample rate.
        (28, 0), // Wrong byte rate.
        (32, 6), // Wrong stride.
        (34, 24),
        (36, b'X'), // Missing data chunk.
        (40, 5),    // Invalid data length.
    ] {
        let mut invalid = wav.clone();
        invalid[index] = value;
        assert!(SpeechSamples::from_wav(&invalid).is_none(), "byte {index}");
    }
    assert!(SpeechSamples::from_wav(&synthetic_wav(&[])).is_none());
    let mut odd_pcm = wav.clone();
    odd_pcm[40] = 3; // There is a pad byte, but PCM data is not whole samples.
    assert!(SpeechSamples::from_wav(&odd_pcm).is_none());
}

#[test]
fn optional_chunks_honor_riff_padding_and_pcm_extension() {
    let mut wav = synthetic_wav(&[5000, 1000]);
    wav[16] = 18;
    wav.splice(36..36, [0, 0]); // Empty PCM extension.
    wav.splice(12..12, *b"JUNK\x03\0\0\0abc\0");
    set_riff_length(&mut wav);

    let mut samples = SpeechSamples::from_wav(&wav).unwrap();
    assert_eq!(samples.next_frame(), Some([5000.0 / 32_768.0; 2]));

    let mut wrong_extension = wav.clone();
    wrong_extension[48] = 1;
    assert!(SpeechSamples::from_wav(&wrong_extension).is_none());

    wav.remove(23); // Omit the pad after JUNK.
    set_riff_length(&mut wav);
    assert!(SpeechSamples::from_wav(&wav).is_none());
}

fn upsample(input: &[i16]) -> Vec<f64> {
    let wav = synthetic_wav(input);
    let mut samples = SpeechSamples::from_wav(&wav).unwrap();
    std::iter::from_fn(move || {
        let [left, right] = samples.next_frame()?;
        assert_eq!(left, right);
        Some(f64::from(left))
    })
    .collect()
}

fn bin(samples: &[f64], frequency: f64) -> f64 {
    let (real, imaginary) = samples
        .iter()
        .enumerate()
        .fold((0.0, 0.0), |sums, (n, sample)| {
            let (sin, cos) = (TAU * n as f64 * frequency / 48_000.0).sin_cos();
            (sums.0 + cos * sample, sums.1 + sin * sample)
        });
    real.hypot(imaginary)
}

#[test]
fn passes_the_required_tones_and_rejects_their_resampling_images() {
    for frequency in [1000.0, 8000.0] {
        let input: Vec<_> = (0..2448)
            .map(|n| (16_384.0 * (TAU * n as f64 * frequency / 24_000.0).sin()).round() as i16)
            .collect();
        let output = upsample(&input);
        // Measure 100 ms containing whole periods, clear of the zero-padded ends.
        let center = &output[48..output.len() - 48];
        assert_eq!(center.len(), 4800);
        let wanted = bin(center, frequency);
        let gain = 20.0 * (wanted * 2.0 / center.len() as f64 / 0.5).log10();
        assert!(gain.abs() <= 0.1, "{frequency} Hz: {gain} dB");
        let image = 20.0 * (bin(center, 24_000.0 - frequency) / wanted).log10();
        assert!(image <= -60.0, "{frequency} Hz: image at {image} dB");
    }
}

#[test]
fn the_impulse_response_stays_below_minus_sixty_decibels_above_14_khz() {
    let mut input = [0; 49];
    input[24] = 16_384;
    let output = upsample(&input);
    let dc = bin(&output, 0.0);
    assert!((dc - 1.0).abs() <= 1e-6);
    for frequency in (14_000..=24_000).step_by(25) {
        let gain = 20.0 * (bin(&output, f64::from(frequency)) / dc).log10();
        assert!(gain <= -60.0, "{frequency} Hz: {gain} dB");
    }
}
