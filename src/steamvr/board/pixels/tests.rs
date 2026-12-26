use std::fs;
use std::sync::OnceLock;

use crate::calib_flow::devices::{
    CalibrationDevice, CalibrationDeviceKind, CalibrationDeviceState,
};
use crate::calib_flow::{CalibrationFailure, CalibrationHint, CalibrationPair, CalibrationStart};

use super::*;

fn local_font() -> Option<&'static DashboardFont> {
    static FONT: OnceLock<Option<DashboardFont>> = OnceLock::new();
    FONT.get_or_init(|| {
        system_font().or_else(|| {
            let bytes = fs::read("/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc").ok()?;
            let mut fonts = load_font(&bytes, "Noto Sans CJK JP")?;
            fonts.bold = load_bold(
                Path::new("/usr/share/fonts/opentype/noto/NotoSansCJK-Bold.ttc"),
                "Noto Sans CJK JP Bold",
            );
            Some(fonts)
        })
    })
    .as_ref()
}

fn view(status: CalibrationStatus) -> CalibrationView {
    let mut view = CalibrationView {
        status,
        has_calibration: false,
        needs_recalibration: false,
        devices: Default::default(),
        start: Some(CalibrationStart::LaserOnly),
        pair: None,
    };
    for (index, controller) in view.devices.controllers.iter_mut().enumerate() {
        controller.id = Some(3 + index as u32);
        controller.state = CalibrationDeviceState::Tracking;
    }
    for (index, slot) in view.devices.trackers.iter_mut().enumerate().take(3) {
        *slot = Some(CalibrationDevice {
            kind: CalibrationDeviceKind::Tracker,
            id: Some(index as u32 + 1),
            state: if index == 2 {
                CalibrationDeviceState::Waiting
            } else {
                CalibrationDeviceState::Tracking
            },
            moving: false,
        });
    }
    view
}

fn collecting(progress: u8, counting: bool, hint: Option<CalibrationHint>) -> CalibrationView {
    let pair = Some(CalibrationPair {
        tracker: 2,
        controller: Some(4),
    });
    let mut view = view(CalibrationStatus::Collecting {
        progress,
        counting,
        counted_ms: 2800,
        hint,
        remaining_s: 15,
        pair,
    });
    view.pair = pair;
    view.devices.controllers[1].moving = true;
    view.devices.trackers[1].as_mut().unwrap().moving = true;
    view
}

fn scenes() -> Vec<(&'static str, CalibrationView)> {
    let mut needed = view(CalibrationStatus::Needed);
    needed.start = Some(CalibrationStart::ByButton);
    let completed = view(CalibrationStatus::Completed {
        position_rms_m: 0.001,
        sample_count: 300,
    });
    let mut ready = completed;
    ready.devices.trackers[2].as_mut().unwrap().state = CalibrationDeviceState::Tracking;
    let mut fault = completed;
    fault.devices.trackers[2].as_mut().unwrap().state = CalibrationDeviceState::Fault;
    let mut saving = view(CalibrationStatus::Saving);
    saving.pair = Some(CalibrationPair {
        tracker: 2,
        controller: Some(4),
    });
    let mut save_failed = view(CalibrationStatus::Failed(CalibrationFailure::SaveFailed));
    save_failed.has_calibration = true;
    let mut scenes = vec![
        ("needed", needed),
        ("laser", view(CalibrationStatus::Needed)),
        (
            "unknown",
            CalibrationView {
                start: None,
                devices: Default::default(),
                ..view(CalibrationStatus::Needed)
            },
        ),
        ("count", collecting(35, true, None)),
        ("small", collecting(35, false, Some(CalibrationHint::Small))),
        ("apart", collecting(35, false, Some(CalibrationHint::Apart))),
        ("full", collecting(99, false, Some(CalibrationHint::Small))),
        ("saving", saving),
        ("done", completed),
        ("ready", ready),
        ("donefault", fault),
        ("calibrated", view(CalibrationStatus::Calibrated)),
        ("recal", view(CalibrationStatus::NeedsRecalibration)),
        ("save", save_failed),
    ];
    for (name, reason) in [
        ("no-motion", CalibrationFailure::NoMotion),
        ("fail-small", CalibrationFailure::Small),
        ("uncorrelated", CalibrationFailure::Uncorrelated),
        ("scale", CalibrationFailure::ScaleOutOfRange),
        ("grip", CalibrationFailure::GripSlipped),
        ("axis", CalibrationFailure::AxisMismatch),
        ("conflict", CalibrationFailure::AxisConflict),
        ("space-changed", CalibrationFailure::SpaceChanged),
        ("space-unavailable", CalibrationFailure::SpaceUnavailable),
        ("save-new", CalibrationFailure::SaveFailed),
    ] {
        scenes.push((name, view(CalibrationStatus::Failed(reason))));
    }
    scenes
}

#[test]
fn all_states_rasterize_opaque_rgba_and_all_lines_fit_the_approved_boxes() {
    let Some(font) = local_font() else {
        eprintln!("skipped raster test: no local Japanese font");
        return;
    };
    for (name, view) in scenes() {
        let screen = model::screen(Language::Ja, view);
        assert!(
            text_width(font, screen.headline, 44.0, true) <= 1088.0,
            "{name} headline"
        );
        assert!(
            text_width(font, screen.action, 30.0, false) <= 1088.0,
            "{name} action"
        );
        for label in screen.step_labels {
            assert!(text_width(font, label, 28.0, false) <= 360.0, "{name} step");
        }
        for text in [screen.headline, screen.action]
            .into_iter()
            .chain(screen.step_labels.iter().copied())
        {
            assert!(
                text.chars()
                    .all(|character| font.regular.has_glyph(character)),
                "missing glyph in {name}"
            );
        }
        let image = board(Language::Ja, font, view, 0, 100, false);
        assert_eq!(image.len(), WIDTH as usize * HEIGHT as usize * 4);
        assert!(
            image.as_chunks::<4>().0.iter().all(|pixel| pixel[3] == 255),
            "{name} opacity"
        );
        assert!(
            image
                .as_chunks::<4>()
                .0
                .iter()
                .any(|pixel| pixel[..3] != BG),
            "{name} drawn"
        );
        if let Some(directory) = std::env::var_os("OPENUT_CALIB_PREVIEW_DIR")
            && [
                "needed",
                "laser",
                "count",
                "small",
                "saving",
                "save",
                "done",
                "grip",
                "conflict",
                "unknown",
                "no-motion",
            ]
            .contains(&name)
        {
            let directory = std::path::PathBuf::from(directory);
            fs::create_dir_all(&directory).unwrap();
            fs::write(directory.join(format!("{name}.rgba")), image).unwrap();
        }
    }
}

#[test]
fn thumbnail_has_a_transparent_background_and_only_the_normal_mark() {
    let image = thumbnail();
    assert_eq!(image.len(), THUMBNAIL as usize * THUMBNAIL as usize * 4);
    assert_eq!(&image[..4], &[0, 0, 0, 0]);
    assert_eq!(image[(64 * 128 + 64) * 4 + 3], 255);
    assert_eq!(image[(64 * 128 + 92) * 4 + 3], 0);
    assert!(
        image
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|pixel| pixel[3] != 0)
            .all(|pixel| pixel[..3] == OK)
    );
    assert_eq!(image[(32 * 128 + 96) * 4 + 3], 0, "open quarter of ring");
    assert_eq!(image[(60 * 128 + 68) * 4 + 3], 255, "centre dot remains");
}

#[test]
fn thumbnail_matches_every_alpha_value_of_the_approved_design_png() {
    use std::io::Read;

    // The checked-in design export is RGBA8 with filter 0 on every row. Keep
    // this fixture decoder deliberately limited to that documented exporter.
    let png = include_bytes!("../../../../docs/design/ui/icons/steamvr-thumbnail-128.png");
    assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
    assert_eq!(
        u32::from_be_bytes(png[16..20].try_into().unwrap()),
        THUMBNAIL
    );
    assert_eq!(
        u32::from_be_bytes(png[20..24].try_into().unwrap()),
        THUMBNAIL
    );
    assert_eq!(&png[24..29], &[8, 6, 0, 0, 0]);
    let mut compressed = Vec::new();
    let mut at = 8;
    while at < png.len() {
        let length = u32::from_be_bytes(png[at..at + 4].try_into().unwrap()) as usize;
        if &png[at + 4..at + 8] == b"IDAT" {
            compressed.extend_from_slice(&png[at + 8..at + 8 + length]);
        }
        at += length + 12;
    }
    let mut decoded = Vec::new();
    flate2::read::ZlibDecoder::new(compressed.as_slice())
        .read_to_end(&mut decoded)
        .unwrap();
    let stride = THUMBNAIL as usize * 4;
    assert_eq!(decoded.len(), (stride + 1) * THUMBNAIL as usize);
    let reference: Vec<_> = decoded
        .chunks_exact(stride + 1)
        .flat_map(|row| {
            assert_eq!(row[0], 0);
            row[1..].iter().copied()
        })
        .collect();
    let actual = thumbnail();
    let maximum = actual
        .as_chunks::<4>()
        .0
        .iter()
        .zip(reference.as_chunks::<4>().0.iter())
        .map(|(actual, expected)| {
            if actual[3] != 0 {
                assert_eq!(&actual[..3], &expected[..3]);
            }
            actual[3].abs_diff(expected[3])
        })
        .max()
        .unwrap();
    assert!(maximum <= 2, "maximum alpha difference: {maximum}");
}

#[test]
fn bold_uses_the_local_bold_face_and_remaining_seconds_stay_in_the_progress_row() {
    let Some(font) = local_font() else { return };
    if Path::new("/usr/share/fonts/opentype/noto/NotoSansCJK-Bold.ttc").is_file()
        && font
            .regular
            .name()
            .is_some_and(|name| name.contains("Noto"))
    {
        assert!(
            font.bold.is_some(),
            "the installed Bold collection must be selected"
        );
        assert!(!font.synthetic_bold(true));
    }
    let image = board(
        Language::Ja,
        font,
        collecting(35, true, None),
        0,
        100,
        false,
    );
    let mut pixels = Vec::new();
    for y in 371..455 {
        for x in 600..1216 {
            let offset = (y * WIDTH as usize + x) * 4;
            if image[offset..offset + 3] == INK_2 {
                pixels.push((x, y));
            }
        }
    }
    assert!(!pixels.is_empty());
    let left = pixels.iter().map(|point| point.0).min().unwrap();
    let right = pixels.iter().map(|point| point.0).max().unwrap();
    let expected = text_width(font, "残り15秒", 30.0, false);
    assert!(
        right <= 1108,
        "remaining seconds must not spill past the progress width"
    );
    assert!((right - left) as f32 <= expected + 1.0);
    assert!(left as f32 >= 1108.0 - expected - 1.0);
}

#[test]
fn counted_time_moves_the_dot_without_changing_progress_and_stopping_changes_its_shape() {
    let Some(font) = local_font() else { return };
    let first = collecting(98, true, None);
    let mut later = first;
    if let CalibrationStatus::Collecting { counted_ms, .. } = &mut later.status {
        *counted_ms += 100;
    }
    assert!(!same_content(Language::Ja, first, later));
    let a = board(Language::Ja, font, first, 0, 100, false);
    let b = board(Language::Ja, font, later, 0, 100, false);
    assert_ne!(a, b);
    let mut stopped = first;
    if let CalibrationStatus::Collecting { counting, .. } = &mut stopped.status {
        *counting = false;
    }
    assert_ne!(a, board(Language::Ja, font, stopped, 0, 100, false));
}

#[test]
fn rocking_and_hover_change_pixels_and_no_button_is_drawn_while_saving() {
    let Some(font) = local_font() else { return };
    let view = collecting(35, true, None);
    assert_ne!(
        board(Language::Ja, font, view, 0, 100, false),
        board(Language::Ja, font, view, 1, 100, false)
    );
    assert_ne!(
        board(Language::Ja, font, view, 0, 100, false),
        board_with_controls(Language::Ja, font, view, false, 0, 100, [false, true])
    );
    let saving = self::view(CalibrationStatus::Saving);
    let image = board(Language::Ja, font, saving, 0, 100, true);
    for y in 584..664 {
        for x in 64..600 {
            let offset = (y * WIDTH as usize + x) * 4;
            assert_eq!(&image[offset..offset + 3], &BG);
        }
    }
    assert_eq!(button_text_width(Language::Ja, font, saving), None);
}

#[test]
fn eight_tracker_cards_fit_and_use_no_device_identifiers_as_text() {
    let Some(font) = local_font() else { return };
    let mut view = view(CalibrationStatus::Needed);
    for (index, slot) in view.devices.trackers.iter_mut().enumerate() {
        *slot = Some(CalibrationDevice {
            kind: CalibrationDeviceKind::Tracker,
            id: Some(100 + index as u32),
            state: CalibrationDeviceState::Tracking,
            moving: index % 2 == 0,
        });
    }
    let image = board(Language::Ja, font, view, 0, 100, false);
    assert_eq!(layout::device_row_width(8), 1092.0);
    for y in 190..290 {
        for x in 1156..1216 {
            let offset = (y * WIDTH as usize + x) * 4;
            assert_eq!(&image[offset..offset + 3], &BG);
        }
    }
    let mut other_ids = view;
    for device in other_ids.devices.trackers.iter_mut().flatten() {
        device.id = device.id.map(|id| id + 1000);
    }
    assert_eq!(image, board(Language::Ja, font, other_ids, 0, 100, false));
}

#[test]
fn finish_calibrated_and_retry_render_the_approved_buttons_marks_and_guidance() {
    let Some(font) = local_font() else {
        eprintln!("skipped raster test: no local Japanese font");
        return;
    };
    let completed = view(CalibrationStatus::Completed {
        position_rms_m: 0.001,
        sample_count: 300,
    });
    let mut ready = completed;
    ready.devices.trackers[2].as_mut().unwrap().state = CalibrationDeviceState::Tracking;
    let mut calibrated = ready;
    calibrated.status = CalibrationStatus::Calibrated;
    let mut waiting = completed;
    waiting.status = CalibrationStatus::Calibrated;
    let mut fault = waiting;
    fault.devices.trackers[2].as_mut().unwrap().state = CalibrationDeviceState::Fault;
    let unknown = CalibrationView {
        devices: Default::default(),
        ..calibrated
    };
    for (name, current, retry) in [
        ("completed-waiting", completed, false),
        ("completed-ready", ready, false),
        ("calibrated-ready", calibrated, false),
        ("calibrated-waiting", waiting, false),
        ("calibrated-fault", fault, false),
        ("calibrated-unknown", unknown, false),
        ("retry", calibrated, true),
    ] {
        let screen = model::screen_for(Language::Ja, current, retry);
        assert!(text_width(font, screen.headline, 44.0, true) <= layout::HEADLINE.width);
        assert!(text_width(font, screen.action, 30.0, false) <= layout::ACTION.width);
        let image = board_with_controls(Language::Ja, font, current, retry, 0, 100, [false; 2]);
        let pixel = |x: usize, y: usize| &image[(y * WIDTH as usize + x) * 4..][..3];
        assert_eq!(
            pixel(80, 620),
            if screen.button.is_some() { &INK } else { &BG },
            "{name}: left button"
        );
        assert_eq!(
            pixel(1215, 620),
            match screen.side {
                Some(button) if button.filled => &INK,
                Some(_) => &IDLE,
                None => &BG,
            },
            "{name}: right button"
        );
        for (index, button) in [screen.button, screen.side].into_iter().enumerate() {
            if let Some(button) = button {
                let rect = layout::control_rect(
                    text_width(font, button.label, 32.0, true),
                    button.filled,
                    index == 1,
                );
                assert!(rect.x >= 64.0 && rect.x + rect.width <= 1216.0);
                let mut hovered = [false; 2];
                hovered[index] = true;
                assert_ne!(
                    image,
                    board_with_controls(Language::Ja, font, current, retry, 0, 100, hovered),
                    "{name}: hover {index}"
                );
            }
        }
        if let Some(directory) = std::env::var_os("OPENUT_CALIB_PREVIEW_DIR") {
            let directory = std::path::PathBuf::from(directory);
            fs::create_dir_all(&directory).unwrap();
            fs::write(directory.join(format!("{name}.rgba")), image).unwrap();
        }
    }
}

#[test]
fn hover_uses_the_drawn_buttons_including_the_narrower_back_button() {
    let Some(font) = local_font() else { return };
    let current = view(CalibrationStatus::Calibrated);
    let width = button_text_widths(Language::Ja, font, current, false)[1].unwrap();
    let retry = layout::control_rect(width, false, true);
    let point = Some((retry.x + 1.0, 624.0));
    assert_eq!(
        hovered_buttons(Language::Ja, font, current, false, point),
        [false, true]
    );
    assert_eq!(
        hovered_buttons(Language::Ja, font, current, true, point),
        [false, false]
    );
    assert_eq!(
        hovered_buttons(Language::Ja, font, current, true, Some((1150.0, 624.0))),
        [false, true]
    );
    assert_eq!(
        hovered_buttons(Language::Ja, font, current, true, Some((100.0, 624.0))),
        [true, false]
    );
    assert_eq!(
        hovered_buttons(Language::Ja, font, current, true, None),
        [false; 2]
    );
}
