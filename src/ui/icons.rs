//! Select the approved identity and status assets without native UI state.

use openut_core::display::Overall;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Png {
    pub(super) size: u32,
    pub(super) bytes: &'static [u8],
}

pub(super) struct Icons {
    pub(super) window: Png,
    pub(super) frame: Png,
    pub(super) tray: Png,
}

macro_rules! png {
    ($family:expr, $size:literal) => {
        Png {
            size: $size,
            bytes: include_bytes!(concat!(
                "../../docs/design/ui/icons/",
                $family,
                "-",
                $size,
                ".png"
            )),
        }
    };
}

pub(super) fn select(overall: Overall, scale: Option<f64>) -> Icons {
    // Choose the first sufficient source size rather than enlarging a smaller
    // icon. Invalid/missing native DPI uses the approved 200% fallback.
    let scale = scale
        .filter(|value| value.is_finite() && *value > 0.0)
        .unwrap_or(2.0);
    let window_pixels = 24.0 * scale;
    let window = [
        png!("app", 24),
        png!("app", 30),
        png!("app", 36),
        png!("app", 40),
        png!("app", 48),
        png!("app", 60),
        png!("app", 64),
        png!("app", 72),
        png!("app", 80),
        png!("app", 96),
        png!("app", 256),
    ]
    .into_iter()
    .find(|image| f64::from(image.size) >= window_pixels)
    .unwrap_or(png!("app", 256));
    let size = if scale <= 1.0 {
        16
    } else if scale <= 1.25 {
        20
    } else if scale <= 1.5 {
        24
    } else {
        32
    };
    let frame = match size {
        16 => png!("frame", 16),
        20 => png!("frame", 20),
        24 => png!("frame", 24),
        _ => png!("frame", 32),
    };
    macro_rules! tray {
        ($state:literal) => {
            match size {
                16 => png!(concat!("tray-", $state), 16),
                20 => png!(concat!("tray-", $state), 20),
                24 => png!(concat!("tray-", $state), 24),
                _ => png!(concat!("tray-", $state), 32),
            }
        };
    }
    let tray = match overall {
        Overall::Ok => tray!("ok"),
        Overall::Waiting => tray!("wait"),
        Overall::Fault => tray!("fault"),
    };
    Icons {
        window,
        frame,
        tray,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png_size(image: Png) -> (u32, u32) {
        assert_eq!(&image.bytes[..8], b"\x89PNG\r\n\x1a\n");
        (
            u32::from_be_bytes(image.bytes[16..20].try_into().unwrap()),
            u32::from_be_bytes(image.bytes[20..24].try_into().unwrap()),
        )
    }

    #[test]
    fn window_and_frame_keep_the_symbol_across_all_overall_states() {
        for scale in [1.0, 1.25, 1.5, 2.0] {
            let [ok, wait, fault] = [Overall::Ok, Overall::Waiting, Overall::Fault]
                .map(|overall| select(overall, Some(scale)));
            assert_eq!(ok.window, wait.window);
            assert_eq!(wait.window, fault.window);
            assert_eq!(ok.frame, wait.frame);
            assert_eq!(wait.frame, fault.frame);
            assert_ne!(ok.tray, wait.tray);
            assert_ne!(wait.tray, fault.tray);
            assert_ne!(ok.tray, fault.tray);
            // Identity assets use the two approved green colours; frame and
            // window must not accidentally share the tray's status asset.
            assert_ne!(ok.window.bytes, ok.frame.bytes);
        }
    }

    #[test]
    fn identity_assets_follow_native_dpi_and_have_the_declared_png_dimensions() {
        for (scale, window, frame) in [
            (Some(1.0), 24, 16),
            (Some(1.25), 30, 20),
            (Some(1.5), 36, 24),
            (Some(2.0), 48, 32),
            (Some(2.5), 60, 32),
            (Some(3.0), 72, 32),
            (Some(4.0), 96, 32),
            (None, 48, 32),
            (Some(f64::NAN), 48, 32),
            (Some(0.0), 48, 32),
        ] {
            let icons = select(Overall::Fault, scale);
            assert_eq!(png_size(icons.window), (window, window));
            assert_eq!(png_size(icons.frame), (frame, frame));
            assert_eq!(png_size(icons.tray), (frame, frame));
        }
    }
}
