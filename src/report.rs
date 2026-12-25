//! Offline selection and privacy checks for user-created diagnostic bundles.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, Cursor};
use std::ops::Range;

use openut_core::time::{LogDate, LogTime, UtcOffset};
use openut_dongle::record::{Record, RecordReader};
use toml::{Table, Value};

use crate::config::{RunConfig, WatchConfig};

pub const LOG_BYTES: usize = 10 * 1024 * 1024;
pub const RECORD_BYTES: usize = 100 * 1024 * 1024;
pub const PREVIOUS_RECORD_MIN_BYTES: usize = 1024 * 1024;
pub const ZIP_BYTES: usize = 25 * 1024 * 1024;
pub const KEEP_REPORTS: usize = 5;
pub const ATTEMPT_FILES: usize = 10;
pub const ATTEMPT_BYTES: usize = 10 * 1024 * 1024;
const ATTEMPT_AGE_MS: i64 = 24 * 60 * 60 * 1000;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum SecretKind {
    Tracker,
    Radio,
    Wifi,
    WifiPassword,
    Pc,
    User,
    Universe,
}

impl SecretKind {
    fn prefix(self) -> &'static str {
        match self {
            Self::Tracker => "TRACKER",
            Self::Radio => "RADIO",
            Self::Wifi => "WIFI",
            Self::WifiPassword => "WIFI-SECRET",
            Self::Pc => "PC",
            Self::User => "USER",
            Self::Universe => "UNIVERSE",
        }
    }
}

/// Private source values. Deliberately has no Debug implementation.
#[derive(Clone, Default)]
pub struct KnownValues(Vec<(SecretKind, String)>, BTreeSet<Vec<u8>>);

impl KnownValues {
    pub fn add(&mut self, kind: SecretKind, value: impl Into<String>) {
        let value = value.into();
        if !value.is_empty()
            && !self.0.iter().any(|(existing, text)| {
                *existing == kind && text.to_lowercase() == value.to_lowercase()
            })
        {
            self.0.push((kind, value));
        }
    }

    pub fn add_user_profile(&mut self, profile: &str) {
        if !profile.is_empty() {
            self.add(SecretKind::User, profile.to_owned());
            self.add(SecretKind::User, profile.replace('\\', "/"));
            let windows = profile.replace('/', "\\");
            self.add(SecretKind::User, windows.replace('\\', "\\\\"));
            self.add(SecretKind::User, windows);
        }
    }

    /// Learns private identifiers without retaining or exporting the table.
    pub fn add_tracker_names(
        &mut self,
        bytes: &[u8],
    ) -> Result<(), crate::tracker_names::InvalidTrackerNames> {
        let names = crate::tracker_names::TrackerNames::from_json(bytes)?;
        let canonical = names.to_json()?;
        let value: serde_json::Value = serde_json::from_slice(&canonical)
            .map_err(|_| crate::tracker_names::InvalidTrackerNames)?;
        let rows = value
            .get("rows")
            .and_then(serde_json::Value::as_array)
            .ok_or(crate::tracker_names::InvalidTrackerNames)?;
        for row in rows {
            if let Some(serial) = row.get("serial").and_then(serde_json::Value::as_str) {
                self.add(SecretKind::Tracker, serial);
            }
            if let Some(id) = row.get("id").and_then(serde_json::Value::as_str) {
                self.add(SecretKind::Radio, id);
                if id.len().is_multiple_of(2) && id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                    let parts: Vec<_> = id
                        .as_bytes()
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .map(|part| std::str::from_utf8(part).unwrap_or_default())
                        .collect();
                    for separator in [":", "-", " "] {
                        self.add(SecretKind::Radio, parts.join(separator));
                    }
                }
            }
        }
        Ok(())
    }

    pub fn merge(&mut self, other: &Self) {
        for (kind, value) in &other.0 {
            self.add(*kind, value.clone());
        }
        self.1.extend(other.1.iter().cloned());
    }

    pub fn add_radio_identifier(&mut self, identifier: &[u8]) {
        // Pose packets repeat this identity at frame rate. Do not format four
        // private strings or scan the value list again for every pose.
        if self.1.contains(identifier) {
            return;
        }
        self.1.insert(identifier.to_vec());
        let parts: Vec<_> = identifier
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        for separator in ["", ":", "-", " "] {
            self.add(SecretKind::Radio, parts.join(separator));
        }
    }

    /// Observes all this-run values before UI/state filters can hide a device.
    /// The decoder's private WifiSecret is never formatted or logged.
    pub fn observe_report(
        &mut self,
        decoder: &mut openut_dongle::decode::Decoder,
        report: &openut_dongle::record::RawReport,
    ) -> bool {
        use openut_dongle::decode::{DeviceInfoField, DongleEvent, TrackerMessage};
        let before = self.0.len();
        let decoded = decoder.decode_with_secrets(&report.bytes);
        if let DongleEvent::Text {
            message:
                TrackerMessage::DeviceInfo {
                    field: DeviceInfoField::Nads | DeviceInfoField::Nass,
                    value,
                },
            ..
        } = &decoded.event
        {
            self.add(SecretKind::Tracker, value.expose());
        }
        if let DongleEvent::Text {
            message: TrackerMessage::WifiSetting(value),
            ..
        } = &decoded.event
        {
            let text = value.expose();
            if let Some(name) = text.strip_prefix("Ws") {
                self.add(SecretKind::Wifi, name);
            } else if let Some(password) = text.strip_prefix("Wp") {
                self.add(SecretKind::WifiPassword, password);
            }
        }
        let tracker = match &decoded.event {
            DongleEvent::Pair { tracker, .. }
            | DongleEvent::Text { tracker, .. }
            | DongleEvent::Pose { tracker, .. }
            | DongleEvent::OtherTrackerData { tracker, .. } => Some(*tracker),
            _ => None,
        };
        if let Some(identifier) = tracker.and_then(|tracker| decoder.tracker_identifier(tracker)) {
            self.add_radio_identifier(identifier.as_bytes());
        }
        if let Some(secret) = decoded.wifi_secret {
            for (index, field) in secret.fields().take(2).enumerate() {
                self.add(
                    if index == 0 {
                        SecretKind::Wifi
                    } else {
                        SecretKind::WifiPassword
                    },
                    field,
                );
            }
        }
        self.0.len() != before
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum DriverState {
    Registered,
    Missing,
    Disabled,
    Failed,
    #[default]
    Unknown,
}

impl DriverState {
    fn label(self) -> &'static str {
        match self {
            Self::Registered => "登録済み",
            Self::Missing => "未登録",
            Self::Disabled => "無効",
            Self::Failed => "確認できない",
            Self::Unknown => "不明",
        }
    }
}

/// Facts have no path, process-name, tracker-name, or arbitrary OS-name field.
#[derive(Clone, Debug, Default)]
pub struct Environment {
    pub windows_version: Option<String>,
    pub steamvr_found: bool,
    pub openut_driver: DriverState,
    pub hub_driver: DriverState,
    pub hub_running: Option<bool>,
    pub dongle_found: bool,
    pub tracker_firmware: Vec<Option<String>>,
}

impl Environment {
    pub fn text(&self, config: Option<&str>) -> String {
        let yes_no = |value| if value { "あり" } else { "なし" };
        let mut text = crate::build_info::current().environment_header();
        let windows = self.windows_version.as_deref().filter(|text| {
            !text.is_empty()
                && text.len() <= 80
                && text.bytes().any(|byte| byte.is_ascii_digit())
                && text
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || b". ()-".contains(&byte))
        });
        text.push_str(&format!(
            "Windows: {}\nSteamVR: {}\nOpenUT driver: {}\nVIVE Hub driver: {}\nVIVE Hub server: {}\nDongle: {}\nTrackers: {}\n",
            windows.unwrap_or("不明"),
            yes_no(self.steamvr_found),
            self.openut_driver.label(),
            self.hub_driver.label(),
            self.hub_running.map(yes_no).unwrap_or("不明"),
            yes_no(self.dongle_found),
            self.tracker_firmware.len(),
        ));
        for (index, firmware) in self.tracker_firmware.iter().enumerate() {
            let value = firmware.as_deref().filter(|value| numeric_version(value));
            text.push_str(&format!(
                "Tracker {} firmware: {}\n",
                index + 1,
                value.unwrap_or("不明")
            ));
        }
        if let Some(config) = config {
            text.push_str(&config_summary(config));
        }
        text
    }
}

fn numeric_version(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 80
        && value
            .split('.')
            .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum SettingKind {
    Run,
    Watch,
    Private,
    Release(bool),
}

/// A closed list: new/free-form fields cannot accidentally become report data.
fn setting_kind(key: &str) -> Option<SettingKind> {
    Some(match key {
        "log_dir" | "watch.hub_process_names" => SettingKind::Private,
        "update.check" | "steamvr.ask_hub_off" => SettingKind::Release(true),
        "update.beta" => SettingKind::Release(false),
        "bridge.port"
        | "bridge.send_velocity"
        | "bridge.angular_velocity"
        | "bridge.extra_prediction_ms"
        | "bridge.identify_wait_ms"
        | "space.axis_map"
        | "space.body_rotation"
        | "space.body_origin"
        | "calibration.fix_scale"
        | "record.motion"
        | "k4.host_pick_ms"
        | "k4.host_wifi_wait_ms"
        | "k4.restart_wait_ms"
        | "k4.client_relink_max"
        | "k4.standby_restart_s"
        | "k4.handover"
        | "k4.send_gap_ms"
        | "k4.hub_check_ms"
        | "k4.wake"
        | "k4.rewake"
        | "k4.wake_watch_ms"
        | "k4.wake_reply_ms"
        | "k4.reconnect_hint_s"
        | "k4.wifi_country"
        | "tracker.camera_fps"
        | "setup.button_short_s"
        | "setup.identify_every_s"
        | "setup.settle_s"
        | "setup.start_wait_s"
        | "setup.intro_s"
        | "setup.next_area_s"
        | "setup.high_next_s"
        | "setup.turn_hold_s"
        | "setup.lost_show_s"
        | "setup.lost_max_s"
        | "setup.refine_wait_s"
        | "setup.save_delay_s"
        | "setup.save_wait_s"
        | "setup.sync_grace_s"
        | "setup.max_s"
        | "setup.level_deg"
        | "setup.reach_up_deg"
        | "setup.reach_down_deg"
        | "setup.reach_side_deg"
        | "setup.turn_tol_deg"
        | "setup.max_turn_deg_s"
        | "setup.hold_s"
        | "setup.overspeed_hold_s"
        | "setup.area_max_s"
        | "setup.area_timer_s"
        | "setup.handedness"
        | "setup.camera_axis"
        | "setup.progress" => SettingKind::Run,
        "notify.steamvr"
        | "notify.desktop"
        | "steamvr.show_s"
        | "watch.process_check_s"
        | "watch.start_wait_s"
        | "watch.poll_ms"
        | "watch.lateness_ms"
        | "watch.hmd_distance"
        | "rules.r1.count"
        | "rules.r1.span_s"
        | "rules.r1.gap_s"
        | "rules.r1.escalate_s"
        | "rules.r1.quiet_s"
        | "rules.r2.wait_s"
        | "rules.r3.wait_s"
        | "rules.r3.clients"
        | "rules.r4.cmd_window_s"
        | "rules.r4.min_connected_s"
        | "rules.r4.burst_s"
        | "rules.r4.server_s"
        | "rules.r4.exclude_power_off"
        | "rules.r4.notice_before_s"
        | "rules.r4.notice_after_s"
        | "rules.r4.back_s"
        | "rules.r5.wait_s"
        | "rules.r5.enabled"
        | "state.dup_ms"
        | "notice.cooldown_s"
        | "notice.min_gap_s"
        | "notice.battery_low_percent"
        | "summary.gap_s"
        | "summary.finalize_delay_s"
        | "summary.map_time_wait_s" => SettingKind::Watch,
        _ => return None,
    })
}

/// Lists only non-default values, using the same parser that accepts the setting.
pub fn config_summary(source: &str) -> String {
    let Ok(table) = source.parse::<Table>() else {
        return "設定: （読めない値）\n".to_owned();
    };
    let mut leaves = Vec::new();
    flatten_settings("", &table, &mut leaves);
    let mut result = String::new();
    let mut unknown = 0;
    for (key, value) in leaves {
        let Some(kind) = setting_kind(&key) else {
            unknown += 1;
            continue;
        };
        let description = match kind {
            SettingKind::Private => {
                if key == "watch.hub_process_names" && value.as_array().is_some_and(Vec::is_empty) {
                    continue;
                }
                "（既定と違う。値は入れない）".to_owned()
            }
            SettingKind::Release(default) => match value.as_bool() {
                Some(value) if value == default => continue,
                Some(value) => value.to_string(),
                None => "（読めない値）".to_owned(),
            },
            SettingKind::Run | SettingKind::Watch => {
                let one = single_setting(&key, value.clone()).to_string();
                let accepted = match kind {
                    SettingKind::Run => RunConfig::parse_with_warning(&one)
                        .ok()
                        .filter(|(_, warning)| warning.is_none())
                        .map(|(settings, _)| settings == RunConfig::default()),
                    SettingKind::Watch => WatchConfig::parse(&one)
                        .ok()
                        .filter(|(_, warning)| warning.is_none())
                        .map(|(settings, _)| settings == WatchConfig::default()),
                    _ => None,
                };
                match accepted {
                    Some(true) => continue,
                    Some(false) if safe_setting_value(&key, value) => value.to_string(),
                    _ => "（読めない値）".to_owned(),
                }
            }
        };
        result.push_str(&format!("{key} = {description}\n"));
    }
    if unknown > 0 {
        result.push_str(&format!("知らない設定の項目: {unknown}\n"));
    }
    result
}

fn flatten_settings<'a>(prefix: &str, table: &'a Table, result: &mut Vec<(String, &'a Value)>) {
    for (key, value) in table {
        let key = if prefix.is_empty() {
            key.clone()
        } else {
            format!("{prefix}.{key}")
        };
        if let Value::Table(table) = value {
            flatten_settings(&key, table, result);
        } else {
            result.push((key, value));
        }
    }
}

fn single_setting(key: &str, value: Value) -> Table {
    let mut parts = key.splitn(2, '.');
    let first = parts.next().unwrap_or_default();
    let value = if let Some(rest) = parts.next() {
        Value::Table(single_setting(rest, value))
    } else {
        value
    };
    Table::from_iter([(first.to_owned(), value)])
}

fn safe_setting_value(key: &str, value: &Value) -> bool {
    match value {
        Value::Boolean(_) | Value::Integer(_) => true,
        Value::Float(value) => value.is_finite(),
        Value::String(value) => match key {
            "bridge.angular_velocity" => ["off", "body", "local"].contains(&value.as_str()),
            "space.axis_map" => value.parse::<openut_space::AxisMap>().is_ok(),
            "space.body_rotation" => value.parse::<openut_space::BodyRotation>().is_ok(),
            "space.body_origin" => ["vive_hub", "dongle"].contains(&value.as_str()),
            "setup.handedness" => ["right", "left"].contains(&value.as_str()),
            "setup.camera_axis" => ["+X", "-X", "+Y", "-Y", "+Z", "-Z"].contains(&value.as_str()),
            "setup.progress" => ["pose", "timer", "button"].contains(&value.as_str()),
            "k4.wifi_country" => {
                value.len() == 2 && value.bytes().all(|byte| byte.is_ascii_uppercase())
            }
            _ => false,
        },
        _ => false,
    }
}

#[derive(Default)]
pub struct Redactor {
    known: KnownValues,
    aliases: BTreeMap<(SecretKind, String), String>,
    next: BTreeMap<SecretKind, u64>,
}

impl Redactor {
    pub fn new(known: KnownValues) -> Self {
        Self {
            known,
            ..Self::default()
        }
    }

    fn alias(&mut self, kind: SecretKind, value: &str) -> String {
        let key = (kind, value.to_lowercase());
        if let Some(alias) = self.aliases.get(&key) {
            return alias.clone();
        }
        let next = self.next.entry(kind).or_default();
        *next += 1;
        let alias = format!("{}-{next}", kind.prefix());
        self.aliases.insert(key, alias.clone());
        alias
    }

    /// Replaces recognized contexts, then checks independently for residuals.
    pub fn redact(&mut self, source: &str) -> Option<String> {
        let mut ranges = Vec::new();
        for (range, kind) in path_names(source) {
            let value = &source[range.clone()];
            self.known.add(kind, value);
            ranges.push((range, self.alias(kind, value)));
        }
        // Keep the original input intact while finding complete known values.
        // A contextual token may end at whitespace inside a known profile or
        // name; rewriting that prefix first would hide the remaining suffix.
        for (kind, value) in self.known.0.clone() {
            if value.chars().count() >= 3 {
                let alias = self.alias(kind, &value);
                for range in case_insensitive_ranges(source, &value) {
                    ranges.push((range, alias.clone()));
                }
            }
        }
        let text = replace_ranges(source, ranges);
        self.check(&text).then_some(text)
    }

    pub fn check(&self, text: &str) -> bool {
        self.known.0.iter().all(|(_, value)| {
            value.chars().count() < 3 || case_insensitive_ranges(text, value).is_empty()
        }) && path_names(text).into_iter().all(|(range, kind)| {
            let value = &text[range];
            value
                .strip_prefix(&format!("{}-", kind.prefix()))
                .is_some_and(|number| {
                    !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit())
                })
        })
    }
}

fn replace_ranges(source: &str, mut ranges: Vec<(Range<usize>, String)>) -> String {
    ranges.sort_by(|a, b| a.0.start.cmp(&b.0.start).then(b.0.end.cmp(&a.0.end)));
    let mut covered: Vec<(Range<usize>, String)> = Vec::new();
    for (range, alias) in ranges {
        if let Some((previous, _)) = covered.last_mut()
            && range.start < previous.end
        {
            // Cover both original values when known/context spans overlap.
            previous.end = previous.end.max(range.end);
        } else {
            covered.push((range, alias));
        }
    }
    let mut result = String::new();
    let mut end = 0;
    for (range, alias) in covered {
        result.push_str(&source[end..range.start]);
        result.push_str(&alias);
        end = range.end;
    }
    result.push_str(&source[end..]);
    result
}

fn case_insensitive_ranges(source: &str, needle: &str) -> Vec<Range<usize>> {
    let needle = needle.to_lowercase();
    if needle.is_empty() {
        return Vec::new();
    }
    let lower = source.to_lowercase();
    let same_width = source.chars().all(|character| {
        character.to_lowercase().map(char::len_utf8).sum::<usize>() == character.len_utf8()
    });
    if same_width {
        return lower
            .match_indices(&needle)
            .map(|(at, _)| at..at + needle.len())
            .collect();
    }
    // Only width-changing Unicode lowercase expansions need an offset map.
    // Ordinary multi-megabyte ASCII/Japanese logs do not allocate one.
    let mut boundaries = Vec::new();
    let mut lower_at = 0;
    for (at, character) in source.char_indices() {
        boundaries.push((lower_at, at));
        lower_at += character.to_lowercase().map(char::len_utf8).sum::<usize>();
    }
    boundaries.push((lower_at, source.len()));
    let original_at = |at| {
        boundaries
            .binary_search_by_key(&at, |(lower_at, _)| *lower_at)
            .ok()
            .map(|index| boundaries[index].1)
    };
    lower
        .match_indices(&needle)
        .filter_map(|(at, _)| Some(original_at(at)?..original_at(at + needle.len())?))
        .collect()
}

fn path_names(source: &str) -> Vec<(Range<usize>, SecretKind)> {
    let bytes = source.as_bytes();
    let lower = source.to_ascii_lowercase();
    let mut ranges = Vec::new();
    let mut at = 0;
    let mut ignore_unc_until = 0;
    let separators_end = |start: usize| {
        let mut end = start;
        while bytes.get(end).is_some_and(|byte| b"\\/".contains(byte)) {
            end += 1;
        }
        end
    };
    let component_end = |start: usize| {
        source[start..]
            .find(['\\', '/'])
            .map_or(source.len(), |end| start + end)
    };
    while at < bytes.len() {
        let mut name = None;
        if lower[at..].starts_with("\\users\\") || lower[at..].starts_with("/users/") {
            // Debug/JSON text may escape each separator. Keep the delimiters,
            // but consume the whole separator group before the private name.
            name = Some((separators_end(at + 6), SecretKind::User, true));
        } else if (bytes[at..].starts_with(b"\\\\") || bytes[at..].starts_with(b"//"))
            && at >= ignore_unc_until
            && (at == 0 || !b":\\/".contains(&bytes[at - 1]))
        {
            let first = separators_end(at);
            let end = component_end(first);
            match &source[first..end] {
                "?" => {
                    let unc = separators_end(end);
                    let unc_end = component_end(unc);
                    if source[unc..unc_end].eq_ignore_ascii_case("UNC") {
                        name = Some((separators_end(unc_end), SecretKind::Pc, false));
                    }
                }
                "." => {}
                component if !component.contains(':') => {
                    name = Some((first, SecretKind::Pc, false))
                }
                _ => {}
            }
            // Later escaped directory separators belong to this same path,
            // rather than starting another UNC host. Users components are
            // still handled independently by the branch above.
            ignore_unc_until = source[at..]
                .char_indices()
                .find_map(|(offset, character)| {
                    (character.is_whitespace() || ['\'', '"'].contains(&character))
                        .then_some(at + offset)
                })
                .unwrap_or(source.len());
        }
        if let Some((start, kind, user)) = name {
            let end = source[start..]
                .char_indices()
                .find_map(|(offset, character)| {
                    (character == '\\'
                        || character == '/'
                        || character.is_whitespace()
                        || ['\'', '"'].contains(&character))
                    .then_some(start + offset)
                })
                .unwrap_or(source.len());
            // A UNC host must end at an actual path separator, not at the
            // quote/space after a final directory name in escaped log text.
            if end > start && (user || bytes.get(end).is_some_and(|byte| b"\\/".contains(byte))) {
                ranges.push((start..end, kind));
                at = end;
                continue;
            }
        }
        at += source[at..].chars().next().map_or(1, char::len_utf8);
    }
    ranges
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Omission {
    EnvironmentPrivacy,
    LogsPrivacy,
    RecordingPrivacy,
    RecordingSize,
    LogsSize,
    UnreadableLog,
}

impl Omission {
    pub fn message(self) -> &'static str {
        match self {
            Self::EnvironmentPrivacy => {
                "environment.txt は、個人の情報を除けなかったため、入れていません"
            }
            Self::LogsPrivacy => {
                "アプリのログの一部は、個人の情報を除けなかったため、入れていません"
            }
            Self::RecordingPrivacy => "個人の情報を除けなかった dongle/ のファイルは入れていません",
            Self::RecordingSize => "大きさの上限を超える dongle/ のファイルは入れていません",
            Self::LogsSize => "大きさの上限を超えるアプリのログは、入れていません",
            Self::UnreadableLog => "読めないアプリのログは、入れていません",
        }
    }
}

pub struct Entry {
    pub name: String,
    pub bytes: Vec<u8>,
}

pub struct PreparedBundle {
    pub entries: Vec<Entry>,
    pub omissions: Vec<Omission>,
    pub omitted_record_lines: usize,
    pub omitted_log_lines: usize,
    pub includes_recording: bool,
    pub created_ms: i64,
    pub recordings: Vec<RecordingSummary>,
    pub attempts: Vec<AttemptSummary>,
    pub attempt_omissions: BTreeMap<AttemptOmission, usize>,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum AttemptOmission {
    Name,
    Age,
    Unreadable,
    Version,
    Privacy,
    Count,
    Size,
}

impl AttemptOmission {
    fn label(self) -> &'static str {
        match self {
            Self::Name => "名前が既定の形式でない",
            Self::Age => "開始時刻が過去24時間の範囲外",
            Self::Unreadable => "読めない",
            Self::Version => "記録のバージョンが3でない",
            Self::Privacy => "個人情報の検査に失敗",
            Self::Count => "件数の上限",
            Self::Size => "大きさの上限",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AttemptSummary {
    pub name: String,
    pub started_ms: i64,
    pub end: crate::calib_attempt::AttemptEnd,
    pub has_after: bool,
}

/// Pure selection state. A caller reads one candidate at a time, so rejected
/// traces never accumulate alongside the at-most-10-MiB export.
pub(crate) struct AttemptSelection {
    entries: Vec<Entry>,
    summaries: Vec<AttemptSummary>,
    omissions: BTreeMap<AttemptOmission, usize>,
    checker: Redactor,
    now_ms: i64,
    count_limit: usize,
    remaining_bytes: usize,
}

impl AttemptSelection {
    pub(crate) fn new(known: KnownValues, now_ms: i64) -> Self {
        Self::with_limits(known, now_ms, ATTEMPT_FILES, ATTEMPT_BYTES)
    }

    fn with_limits(known: KnownValues, now_ms: i64, count_limit: usize, byte_limit: usize) -> Self {
        Self {
            entries: Vec::new(),
            summaries: Vec::new(),
            omissions: BTreeMap::new(),
            checker: Redactor::new(known),
            now_ms,
            count_limit,
            remaining_bytes: byte_limit,
        }
    }

    pub(crate) fn omit(&mut self, reason: AttemptOmission) {
        *self.omissions.entry(reason).or_default() += 1;
    }

    /// Only canonical writer-generated names can become ZIP entry names.
    pub(crate) fn candidates(&mut self, names: impl IntoIterator<Item = String>) -> Vec<String> {
        let mut selected = Vec::new();
        for name in names {
            let Some(order) = crate::calib_attempt::attempt_order(&name) else {
                self.omit(AttemptOmission::Name);
                continue;
            };
            if !i64::try_from(order.0).ok().is_some_and(|started| {
                (0..=ATTEMPT_AGE_MS).contains(&self.now_ms.saturating_sub(started))
            }) {
                self.omit(AttemptOmission::Age);
                continue;
            }
            selected.push((order, name));
        }
        selected.sort_unstable_by_key(|(order, _)| std::cmp::Reverse(*order));
        selected.into_iter().map(|(_, name)| name).collect()
    }

    pub(crate) fn needs_read(&mut self) -> bool {
        if self.entries.len() >= self.count_limit {
            self.omit(AttemptOmission::Count);
            false
        } else {
            true
        }
    }

    pub(crate) fn include(&mut self, name: &str, trace: &crate::calib_attempt::AttemptTrace) {
        if !self.needs_read() {
            return;
        }
        let Some((started, _)) = crate::calib_attempt::attempt_order(name) else {
            self.omit(AttemptOmission::Name);
            return;
        };
        if started != trace.started_at_unix_ms {
            self.omit(AttemptOmission::Unreadable);
            return;
        }
        let Ok(started_ms) = i64::try_from(started) else {
            self.omit(AttemptOmission::Age);
            return;
        };
        if !(0..=ATTEMPT_AGE_MS).contains(&self.now_ms.saturating_sub(started_ms)) {
            self.omit(AttemptOmission::Age);
            return;
        }
        let Ok(bytes) = crate::calib_attempt::to_bytes(trace) else {
            self.omit(AttemptOmission::Unreadable);
            return;
        };
        if !std::str::from_utf8(&bytes).is_ok_and(|text| self.checker.check(text)) {
            self.omit(AttemptOmission::Privacy);
            return;
        }
        if bytes.len() > self.remaining_bytes {
            self.omit(AttemptOmission::Size);
            return;
        }
        self.remaining_bytes -= bytes.len();
        let name = format!("calibration-attempts/{name}");
        self.summaries.push(AttemptSummary {
            name: name.clone(),
            started_ms,
            end: trace.end,
            has_after: trace.after.is_some(),
        });
        self.entries.push(Entry { name, bytes });
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RecordingSummary {
    pub name: String,
    pub first_wall_ms: Option<i64>,
    pub last_wall_ms: Option<i64>,
    pub omitted_lines: usize,
    pub has_footer: bool,
}

impl PreparedBundle {
    pub fn readme(&self) -> String {
        let mut text = format!(
            "OpenUTの問題の報告\n作成日時（UTC）: {}\n\n中身:\nREADME.txt\n",
            utc_stamp(self.created_ms, true)
        );
        for entry in &self.entries {
            text.push_str(&entry.name);
            text.push('\n');
        }
        for omission in &self.omissions {
            text.push_str(omission.message());
            text.push('\n');
        }
        if self.omitted_log_lines > 0 {
            text.push_str(&format!(
                "アプリのログの先頭から{}行を除きました。\n",
                self.omitted_log_lines
            ));
        }
        for recording in &self.recordings {
            let stamp =
                |at: Option<i64>| at.map_or_else(|| "不明".to_owned(), |at| utc_stamp(at, true));
            text.push_str(&format!(
                "{} の範囲（UTC）: {} ～ {}\n{} の先頭から{}行を除きました。\n{} の締めの行: {}\n",
                recording.name,
                stamp(recording.first_wall_ms),
                stamp(recording.last_wall_ms),
                recording.name,
                recording.omitted_lines,
                recording.name,
                if recording.has_footer {
                    "あり"
                } else {
                    "なし"
                },
            ));
        }
        for attempt in &self.attempts {
            text.push_str(&format!(
                "{} の開始日時（UTC）: {}\n{} の終了状態: {}\n{} の完了後の記録: {}\n",
                attempt.name,
                utc_stamp(attempt.started_ms, true),
                attempt.name,
                attempt_end_label(attempt.end),
                attempt.name,
                if attempt.has_after {
                    "あり"
                } else {
                    "なし"
                },
            ));
        }
        for (reason, count) in &self.attempt_omissions {
            text.push_str(&format!(
                "calibration-attempts/ のファイルを{count}件除きました（{}）\n",
                reason.label(),
            ));
        }
        text
    }

    /// Re-trim the same anonymized snapshot, newest session first.
    pub fn limit_recordings(&mut self, limit: usize) {
        self.limit_recordings_with(limit, PREVIOUS_RECORD_MIN_BYTES);
    }

    fn limit_recordings_with(&mut self, limit: usize, previous_min: usize) {
        let mut remaining = limit;
        let mut index = 0;
        let mut summaries = Vec::new();
        let mut omitted = false;
        self.entries.retain_mut(|entry| {
            if !entry.name.starts_with("dongle/") {
                return true;
            }
            let previous = index > 0;
            index += 1;
            if previous && remaining < previous_min {
                omitted = true;
                return false;
            }
            let Some((bytes, removed)) = trim_recording(&entry.bytes, remaining) else {
                omitted = true;
                return false;
            };
            let before = self
                .recordings
                .iter()
                .find(|summary| summary.name == entry.name)
                .map_or(0, |summary| summary.omitted_lines);
            let Some(summary) =
                recording_summary(&entry.name, &bytes, before.saturating_add(removed))
            else {
                omitted = true;
                return false;
            };
            remaining = remaining.saturating_sub(bytes.len());
            entry.bytes = bytes;
            summaries.push(summary);
            true
        });
        self.omitted_record_lines = summaries.iter().map(|summary| summary.omitted_lines).sum();
        self.includes_recording = !summaries.is_empty();
        self.recordings = summaries;
        if omitted || self.omitted_record_lines > 0 {
            self.omissions.push(Omission::RecordingSize);
        }
        self.omissions.sort_by_key(|item| *item as u8);
        self.omissions.dedup();
    }

    pub fn omit_recording_for_size(&mut self) {
        self.entries
            .retain(|entry| !entry.name.starts_with("dongle/"));
        self.includes_recording = false;
        self.omitted_record_lines = 0;
        self.recordings.clear();
        if !self.omissions.contains(&Omission::RecordingSize) {
            self.omissions.push(Omission::RecordingSize);
        }
    }

    /// Attempts are inserted newest first; remove a complete oldest trace.
    pub(crate) fn omit_oldest_attempt_for_size(&mut self) -> bool {
        let Some(oldest) = self.attempts.pop() else {
            return false;
        };
        self.entries.retain(|entry| entry.name != oldest.name);
        *self
            .attempt_omissions
            .entry(AttemptOmission::Size)
            .or_default() += 1;
        true
    }
}

fn attempt_end_label(end: crate::calib_attempt::AttemptEnd) -> &'static str {
    use crate::calib_attempt::AttemptEnd;
    use crate::calib_flow::CalibrationFailure;
    match end {
        AttemptEnd::Completed => "完了",
        AttemptEnd::Cancelled => "取り消し",
        AttemptEnd::Incomplete => "記録の範囲では判定未完了",
        AttemptEnd::Failed(reason) => match reason {
            CalibrationFailure::NoMotion => "失敗: 八の字の見本が不足",
            CalibrationFailure::Small => "失敗: 八の字の広がりが不足",
            CalibrationFailure::Uncorrelated => "失敗: トラッカーとコントローラーの動きが合わない",
            CalibrationFailure::GripSlipped => "失敗: 残差または向きのばらつきが上限を超過",
            CalibrationFailure::AxisMismatch => "失敗: 軸の判定に失敗",
            CalibrationFailure::AxisConflict => "失敗: 既知の組との不整合",
            CalibrationFailure::ScaleOutOfRange => "失敗: 倍率が範囲外",
            CalibrationFailure::SpaceUnavailable => "失敗: SteamVRの空間を取得できない",
            CalibrationFailure::SpaceChanged => "失敗: SteamVRの空間が変化",
            CalibrationFailure::SaveFailed => "失敗: キャリブレーション結果の保存に失敗",
        },
    }
}

pub struct SessionRecording {
    pub session: String,
    pub recording: CheckedRecording,
}

/// Archive names are generated timestamps, never a private directory name.
pub(crate) fn valid_session_name(name: &str) -> bool {
    if !name.is_ascii() || name.len() < 15 {
        return false;
    }
    let (stamp, suffix) = name.split_at(15);
    if stamp.as_bytes()[8] != b'-'
        || !stamp
            .bytes()
            .enumerate()
            .all(|(index, byte)| index == 8 || byte.is_ascii_digit())
    {
        return false;
    }
    let date = LogDate {
        year: stamp[..4].parse().unwrap_or(0),
        month: stamp[4..6].parse().unwrap_or(0),
        day: stamp[6..8].parse().unwrap_or(0),
    };
    if LogTime::from_local(
        date,
        stamp[9..11].parse().unwrap_or(255),
        stamp[11..13].parse().unwrap_or(255),
        stamp[13..15].parse().unwrap_or(255),
        0,
        UtcOffset(0),
    )
    .is_none()
    {
        return false;
    }
    suffix.is_empty()
        || suffix.strip_prefix('-').is_some_and(|number| {
            !number.starts_with('0')
                && number.bytes().all(|byte| byte.is_ascii_digit())
                && number.parse::<u64>().is_ok_and(|number| number >= 2)
        })
}

pub(crate) fn record_wall_ms(record: &Record) -> Option<i64> {
    match record {
        Record::Input(report) => Some(report.wall_ms),
        Record::Tick { wall_ms, .. }
        | Record::Note { wall_ms, .. }
        | Record::Omitted { wall_ms, .. } => Some(*wall_ms),
        Record::Footer { wall_ms, .. } => *wall_ms,
    }
}

fn recording_summary(name: &str, bytes: &[u8], omitted_lines: usize) -> Option<RecordingSummary> {
    let mut reader = RecordReader::new(Cursor::new(bytes)).ok()?;
    let mut first_wall_ms = None;
    let mut last_wall_ms = None;
    let mut has_footer = false;
    while let Some(record) = reader.read_record().ok()? {
        if let Some(at) = record_wall_ms(&record) {
            first_wall_ms.get_or_insert(at);
            last_wall_ms = Some(at);
        }
        has_footer = matches!(record, Record::Footer { .. });
    }
    Some(RecordingSummary {
        name: name.to_owned(),
        first_wall_ms,
        last_wall_ms,
        omitted_lines,
        has_footer,
    })
}

pub struct LogInput {
    pub date: LogDate,
    pub bytes: Vec<u8>,
}

pub fn prepare(
    environment: &Environment,
    config: Option<&str>,
    logs: Vec<LogInput>,
    recordings: impl IntoIterator<Item = SessionRecording>,
    known: KnownValues,
    now_ms: i64,
) -> Option<PreparedBundle> {
    prepare_with_attempts(
        environment,
        config,
        logs,
        recordings,
        known,
        now_ms,
        AttemptSelection::new(KnownValues::default(), now_ms),
    )
}

pub(crate) fn prepare_with_attempts(
    environment: &Environment,
    config: Option<&str>,
    logs: Vec<LogInput>,
    recordings: impl IntoIterator<Item = SessionRecording>,
    known: KnownValues,
    now_ms: i64,
    attempts: AttemptSelection,
) -> Option<PreparedBundle> {
    let mut redactor = Redactor::new(known);
    let mut result = PreparedBundle {
        entries: Vec::new(),
        omissions: Vec::new(),
        omitted_record_lines: 0,
        omitted_log_lines: 0,
        includes_recording: false,
        created_ms: now_ms,
        recordings: Vec::new(),
        attempts: attempts.summaries,
        attempt_omissions: attempts.omissions,
    };
    if let Some(text) = redactor.redact(&environment.text(config)) {
        result.entries.push(Entry {
            name: "environment.txt".to_owned(),
            bytes: text.into_bytes(),
        });
    } else {
        result.omissions.push(Omission::EnvironmentPrivacy);
    }
    let mut logs = logs;
    logs.sort_by_key(|log| std::cmp::Reverse(log.date));
    let today = LogTime(now_ms).to_local(UtcOffset(0)).0.days_since_epoch();
    let mut remaining = LOG_BYTES;
    let mut newest = true;
    for log in logs
        .into_iter()
        .filter(|log| {
            today
                .zip(log.date.days_since_epoch())
                .is_some_and(|(today, date)| (0..7).contains(&(today - date)))
        })
        .take(7)
    {
        let is_newest = std::mem::replace(&mut newest, false);
        let Ok(text) = String::from_utf8(log.bytes) else {
            result.omissions.push(Omission::UnreadableLog);
            continue;
        };
        let Some(text) = redactor.redact(&text) else {
            result.omissions.push(Omission::LogsPrivacy);
            continue;
        };
        let (bytes, removed) = if text.len() > remaining {
            if is_newest {
                complete_tail(text.as_bytes(), remaining)
            } else {
                result.omissions.push(Omission::LogsSize);
                continue;
            }
        } else {
            complete_tail(text.as_bytes(), text.len())
        };
        remaining = remaining.saturating_sub(bytes.len());
        result.omitted_log_lines += removed;
        if removed > 0 {
            result.omissions.push(Omission::LogsSize);
        }
        if !bytes.is_empty() {
            result.entries.push(Entry {
                name: log_entry_name(log.date),
                bytes,
            });
        }
    }
    for session in recordings.into_iter().take(2) {
        if valid_session_name(&session.session)
            && std::str::from_utf8(&session.recording.bytes).is_ok_and(|text| redactor.check(text))
        {
            result.entries.push(Entry {
                name: format!("dongle/{}.jsonl", session.session),
                bytes: session.recording.bytes,
            });
        } else {
            result.omissions.push(Omission::RecordingPrivacy);
        }
    }
    result.limit_recordings(RECORD_BYTES);
    result.entries.extend(attempts.entries);
    (!result.entries.is_empty()).then_some(result)
}

/// The bytes cannot be supplied without running the dongle exporter/checker.
pub struct CheckedRecording {
    bytes: Vec<u8>,
}

pub fn anonymized_recording(input: impl BufRead) -> Option<CheckedRecording> {
    openut_dongle::anonymize::anonymize_recording(input, None)
        .ok()
        .and_then(|recording| {
            // Native writers generate this field, but an edited JSONL can put
            // arbitrary text there. The exporter preserves it, so do not copy
            // an unrecognized free-form header into a report.
            let reader = RecordReader::new(Cursor::new(recording.as_bytes())).ok()?;
            let tool = reader.header().tool.as_str();
            let version = tool
                .strip_prefix("openut ")
                .or_else(|| tool.strip_prefix("openut-dongle "))?;
            let version = semver::Version::parse(version).ok()?;
            if !version.build.is_empty() {
                return None;
            }
            if !version.pre.is_empty() {
                let number = version.pre.as_str().strip_prefix("beta.")?;
                if number.is_empty()
                    || number.starts_with('0')
                    || !number.bytes().all(|byte| byte.is_ascii_digit())
                {
                    return None;
                }
            }
            Some(CheckedRecording {
                bytes: recording.as_bytes().to_owned(),
            })
        })
}

/// Keeps complete tail rows; an incomplete final row is never included.
pub fn complete_tail(bytes: &[u8], limit: usize) -> (Vec<u8>, usize) {
    let end = bytes
        .iter()
        .rposition(|byte| *byte == b'\n')
        .map_or(0, |at| at + 1);
    let start = end.saturating_sub(limit);
    let start = if start == 0 || bytes.get(start.wrapping_sub(1)) == Some(&b'\n') {
        start
    } else {
        bytes[start..end]
            .iter()
            .position(|byte| *byte == b'\n')
            .map_or(end, |at| start + at + 1)
    };
    let removed = bytes[..start].iter().filter(|byte| **byte == b'\n').count();
    (bytes[start..end].to_vec(), removed)
}

pub fn trim_recording(bytes: &[u8], limit: usize) -> Option<(Vec<u8>, usize)> {
    let header_end = bytes.iter().position(|byte| *byte == b'\n')? + 1;
    if header_end > limit {
        return None;
    }
    let mut original = RecordReader::new(Cursor::new(bytes)).ok()?;
    if !original.header().anonymized {
        return None;
    }
    while original.read_record().ok()?.is_some() {}
    let (tail, omitted) = complete_tail(&bytes[header_end..], limit - header_end);
    let mut result = bytes[..header_end].to_vec();
    result.extend(tail);
    let mut checked = RecordReader::new(Cursor::new(&result)).ok()?;
    while checked.read_record().ok()?.is_some() {}
    Some((result, omitted))
}

pub fn log_entry_name(date: LogDate) -> String {
    format!(
        "logs/openut-{:04}{:02}{:02}.log",
        date.year, date.month, date.day
    )
}

pub fn parse_log_name(name: &str) -> Option<LogDate> {
    let digits = name.strip_prefix("openut-")?.strip_suffix(".log")?;
    if digits.len() != 8 || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let date = LogDate {
        year: digits[..4].parse().ok()?,
        month: digits[4..6].parse().ok()?,
        day: digits[6..].parse().ok()?,
    };
    date.days_since_epoch()?;
    Some(date)
}

pub fn utc_stamp(at_ms: i64, readable: bool) -> String {
    let (date, clock) = LogTime(at_ms).to_local(UtcOffset(0));
    if readable {
        format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
            date.year, date.month, date.day, clock.hour, clock.minute, clock.second
        )
    } else {
        format!(
            "{:04}{:02}{:02}-{:02}{:02}{:02}",
            date.year, date.month, date.day, clock.hour, clock.minute, clock.second
        )
    }
}

#[cfg(test)]
mod tests;
