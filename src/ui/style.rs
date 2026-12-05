use openut_core::display::Overall;

use super::view::DeviceTone;

type Rgb = [u8; 3];

pub(super) const INK: Rgb = [0xec, 0xef, 0xf4];
pub(super) const INK_2: Rgb = [0xa2, 0xab, 0xba];
pub(super) const MUTED: Rgb = [0x8b, 0x94, 0xa4];
pub(super) const IDLE: Rgb = [0x6b, 0x75, 0x88];
const OK: Rgb = [0x45, 0xc4, 0x86];
const WAIT: Rgb = [0x4b, 0xa3, 0xff];
pub(super) const FAULT: Rgb = [0xff, 0x72, 0x66];

pub(super) fn indicator(tone: DeviceTone) -> Rgb {
    match tone {
        DeviceTone::Ok => OK,
        DeviceTone::Waiting => WAIT,
        DeviceTone::Fault => FAULT,
        DeviceTone::Standby => INK_2,
        DeviceTone::Disconnected => IDLE,
    }
}

pub(super) fn overall(overall: Overall) -> (DeviceTone, Rgb) {
    let tone = match overall {
        Overall::Ok => DeviceTone::Ok,
        Overall::Waiting => DeviceTone::Waiting,
        Overall::Fault => DeviceTone::Fault,
    };
    (tone, indicator(tone))
}

pub(super) fn notice(tone: Option<Overall>, greyed: bool) -> (DeviceTone, Rgb, Rgb) {
    let tone = match tone {
        Some(Overall::Ok) => DeviceTone::Ok,
        Some(Overall::Waiting) => DeviceTone::Waiting,
        Some(Overall::Fault) | None => DeviceTone::Fault,
    };
    let (indicator, text) = if greyed {
        (MUTED, INK_2)
    } else {
        (indicator(tone), INK)
    };
    (tone, indicator, text)
}

pub(super) fn status_value(
    tone: Option<DeviceTone>,
    greyed: bool,
) -> (Option<(DeviceTone, Rgb)>, Rgb) {
    let mark = tone.map(|tone| (tone, if greyed { MUTED } else { indicator(tone) }));
    let text = if greyed || matches!(tone, None | Some(DeviceTone::Disconnected)) {
        INK_2
    } else {
        INK
    };
    (mark, text)
}
