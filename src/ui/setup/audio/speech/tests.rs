use super::super::test_voice_wav;
use super::*;

const EFFECTS: [f32; 2] = [0.5, -0.5];
const SPEECH_LEVEL: f32 = 0.125;

#[test]
fn say_waits_for_output_frames_and_starts_with_the_first_stereo_frame() {
    let wav = test_voice_wav(480, 4096);
    let mut speech = Speech::default();
    speech.say(&wav, Duration::from_millis(150));
    assert!(speech.rendering());
    for _ in 0..7200 {
        assert_eq!(speech.mix(EFFECTS), EFFECTS);
    }
    assert_eq!(speech.mix([0.0; 2]), [SPEECH_LEVEL; 2]);
}

#[test]
fn replacement_and_hush_drop_unstarted_speech() {
    let old = test_voice_wav(480, 4096);
    let new = test_voice_wav(480, -4096);
    let mut speech = Speech::default();
    speech.say(&old, Duration::from_millis(10));
    for _ in 0..240 {
        assert_eq!(speech.mix(EFFECTS), EFFECTS);
    }
    speech.say(&new, Duration::from_millis(10));
    for _ in 0..480 {
        assert_eq!(speech.mix(EFFECTS), EFFECTS);
    }
    assert_eq!(speech.mix([0.0; 2]), [-SPEECH_LEVEL; 2]);

    let mut speech = Speech::default();
    speech.say(&old, Duration::from_millis(10));
    assert_eq!(speech.mix(EFFECTS), EFFECTS);
    speech.hush();
    assert!(!speech.rendering());
    for _ in 0..480 {
        assert_eq!(speech.mix(EFFECTS), EFFECTS);
    }
}

#[test]
fn fading_speech_never_overlaps_its_replacement() {
    let old = test_voice_wav(12_000, 4096);
    let new = test_voice_wav(480, -4096);
    let mut speech = Speech::default();
    speech.say(&old, Duration::ZERO);
    for _ in 0..256 {
        speech.mix([0.0; 2]);
    }
    speech.say(&new, Duration::from_millis(20));
    let mut last = SPEECH_LEVEL;
    for frame in 1..=3840 {
        let actual = speech.mix([0.0; 2]);
        let expected = SPEECH_LEVEL * (1.0 - frame as f32 / 3840.0);
        assert!((actual[0] - expected).abs() < 0.0001, "frame {frame}");
        assert_eq!(actual[0], actual[1]);
        assert!((actual[0] - last).abs() < 0.0001, "frame {frame}");
        last = actual[0];
    }
    assert_eq!(last, 0.0);
    assert_eq!(speech.mix([0.0; 2]), [-SPEECH_LEVEL; 2]);
}

#[test]
fn repeated_hush_does_not_restart_the_eighty_millisecond_fade() {
    let wav = test_voice_wav(12_000, 4096);
    let mut speech = Speech::default();
    speech.say(&wav, Duration::ZERO);
    for _ in 0..256 {
        speech.mix([0.0; 2]);
    }
    speech.hush();
    for _ in 0..1000 {
        assert!(speech.mix([0.0; 2])[0] > 0.0);
    }
    speech.hush();
    for _ in 1000..3839 {
        assert!(speech.mix([0.0; 2])[0] > 0.0);
    }
    assert_eq!(speech.mix([0.0; 2]), [0.0; 2]);
    assert_eq!(speech.mix([0.0; 2]), [0.0; 2]);
}

#[test]
fn effects_duck_only_after_speech_starts_and_return_after_its_last_frame() {
    let wav = test_voice_wav(4800, 4096); // 200 ms of speech.
    let mut speech = Speech::default();
    speech.say(&wav, Duration::from_millis(1));
    for _ in 0..48 {
        assert_eq!(speech.mix(EFFECTS), EFFECTS);
    }
    let gain = |speech: &mut Speech<'_>| {
        let [left, right] = speech.mix(EFFECTS);
        left - right // The center speech has the same sample in both channels.
    };
    let target = 10.0_f32.powf(-6.0 / 20.0);
    for step in 1..=9600 {
        let expected = 1.0 + (target - 1.0) * (step as f32 / 2400.0).min(1.0);
        assert!((gain(&mut speech) - expected).abs() < 1.0e-6, "step {step}");
    }
    assert!(speech.rendering());
    for step in 1..=14_400 {
        let expected = target + (1.0 - target) * (step as f32 / 14_400.0);
        assert!((gain(&mut speech) - expected).abs() < 1.0e-6, "step {step}");
    }
    assert!(!speech.rendering());
    assert_eq!(speech.mix(EFFECTS), EFFECTS);
}

#[test]
fn malformed_speech_does_not_advance_or_duck_the_effects() {
    let mut speech = Speech::default();
    speech.say(b"not a WAV", Duration::ZERO);
    assert!(!speech.rendering());
    let effects = [-0.0_f32, 0.75];
    assert_eq!(
        speech.mix(effects).map(f32::to_bits),
        effects.map(f32::to_bits)
    );
}
