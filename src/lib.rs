//! OpenUT: an unofficial runtime and tools for VIVE Ultimate Tracker on
//! Windows + SteamVR.

pub mod autostart;
pub mod bridge_out;
pub mod build_info;
pub mod calib_attempt;
pub mod calib_attempt_report;
pub mod calib_compare;
pub mod calib_file;
pub mod calib_flow;
pub mod calib_history;
pub mod config;
pub mod discover;
pub mod dongle_send;
pub mod driver_reg;
pub mod early_error;
pub mod experiment;
pub mod hmd_distance;
pub mod hub_camera_rate;
pub mod hub_process;
pub mod installer;
pub mod installer_io;
pub mod language;
pub mod motion_eval;
pub mod motion_record;
pub mod notify;
pub mod paths;
pub mod pose_compare;
pub mod pose_quality;
pub mod replay;
pub mod report;
pub mod report_io;
pub mod restart;
pub mod run;
pub mod single_instance;
pub mod source_fs;
pub mod steamvr;
pub mod steamvr_settings;
pub mod summary_io;
pub mod text;
pub mod tracker_names;
pub mod update;
pub mod update_io;
pub mod verified;
mod vrpaths;
pub mod watcher;
mod windows_path;

/// The version of this build, from `Cargo.toml`.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[cfg(test)]
mod tests {
    use openut_core::time::LogTime;
    use openut_hublog::{
        decode::Decoder,
        header::{ParsedLine, parse_line},
    };

    use super::VERSION;

    #[test]
    fn version_comes_from_the_manifest() {
        let manifest: toml::Value = toml::from_str(include_str!("../Cargo.toml")).unwrap();
        assert_eq!(
            VERSION,
            manifest["workspace"]["package"]["version"]
                .as_str()
                .unwrap()
        );
    }

    #[test]
    fn decodes_incremental_hub_log_bytes_and_parses_the_header() {
        let text = "[2026-11-27 22:53:10.123 +9 0x0 INFO Startup] [1] Hub started\r\n";
        let mut bytes = vec![0xff, 0xfe];
        bytes.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
        let mut decoder = Decoder::new();
        let lines: Vec<_> = bytes
            .chunks(3)
            .flat_map(|chunk| decoder.push(chunk))
            .collect();
        assert_eq!(lines.len(), 1);
        let ParsedLine::Entry(entry) = parse_line(&lines[0]) else {
            panic!("expected a log entry");
        };
        assert_eq!(entry.at, LogTime(1_795_787_590_123));
        assert_eq!(entry.body, "Hub started");
    }
}
