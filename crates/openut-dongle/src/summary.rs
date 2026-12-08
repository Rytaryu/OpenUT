//! Summarize a recording in stream order, without retaining its raw reports.

use std::collections::BTreeMap;
use std::io::{self, BufRead, Write};

use openut_core::time::{LogTime, UtcOffset};

use crate::anonymize::{SHAREABLE_POSE_MASK, checked_known_pose, shareable_pose};
use crate::decode::{
    DeviceInfoField, DongleEvent, POSE_SIZE, TrackerMessage, WifiFieldShape, pose_payload,
    wifi_field_shapes,
};
use crate::record::{ReadError, TrackerLabel};
use crate::replay::{Replay, ReplayStats, ReplayStep};
use crate::tracker::{Link, TrackerTable, Transition};
use crate::view::{elapsed_text, map_text, tracking_text};

const RAW_POSE_WARNING: &str = "この出力には、意味を確かめていないバイトの値が入っています。PC の中だけで使い、ほかの人に渡したり、レポジトリや Issue に貼ったりしないでください。";
// The two unknown bytes are absent from the shareable pose.
const RAW_UNKNOWN_34_35: std::ops::Range<usize> = 34..36;
const LONG_LOSS_US: u64 = 5_000_000;
const LONG_LOSS_LIMIT: usize = 20;

/// Detailed timelines are opt-in; unknown pose bytes remain a separate local-only option.
#[derive(Clone, Copy, Debug, Default)]
pub struct SummaryOptions {
    pub setup_timeline: bool,
    pub tracking_timeline: bool,
    pub raw_pose_bytes: bool,
}

/// Parse a signed UTC offset such as +9, -05 or +09:30.
pub fn parse_utc_offset(text: &str) -> Option<UtcOffset> {
    let (sign, rest) = if let Some(rest) = text.strip_prefix('+') {
        (1, rest)
    } else {
        (-1, text.strip_prefix('-')?)
    };
    let (hours, minutes) = match rest.split_once(':') {
        Some((hours, minutes)) if minutes.len() == 2 => (hours, offset_number(minutes)?),
        Some(_) => return None,
        None => (rest, 0),
    };
    let hours = offset_number(hours)?;
    (hours <= 23 && minutes <= 59).then_some(UtcOffset(sign * (hours * 60 + minutes)))
}

fn offset_number(part: &str) -> Option<i16> {
    if (1..=2).contains(&part.len()) && part.bytes().all(|byte| byte.is_ascii_digit()) {
        part.parse().ok()
    } else {
        None
    }
}

/// Replay and summarize a recording with elapsed and wall-clock times.
pub fn write_summary(
    input: impl BufRead,
    output: impl Write,
    offset: Option<UtcOffset>,
) -> Result<(), ReadError> {
    write_summary_with_options(input, output, offset, SummaryOptions::default())
}

/// Replay a local recording and include changes in unshared pose bytes.
pub fn write_summary_with_raw_pose_bytes(
    input: impl BufRead,
    output: impl Write,
    offset: Option<UtcOffset>,
) -> Result<(), ReadError> {
    write_summary_with_options(
        input,
        output,
        offset,
        SummaryOptions {
            raw_pose_bytes: true,
            ..SummaryOptions::default()
        },
    )
}

/// Replay a recording with independently selected safe and local-only detail.
pub fn write_summary_with_options(
    input: impl BufRead,
    mut output: impl Write,
    offset: Option<UtcOffset>,
    options: SummaryOptions,
) -> Result<(), ReadError> {
    let mut replay = Replay::new(input)?;
    let mut local_poses = (options.raw_pose_bytes && !replay.header().anonymized)
        .then(BTreeMap::<(char, usize), Vec<u8>>::new);
    if options.raw_pose_bytes {
        writeln!(output, "{RAW_POSE_WARNING}").map_err(ReadError::Io)?;
    }
    let mut summary = Summary {
        last: Stamp {
            mono_us: 0,
            wall: Some(LogTime(replay.header().started_wall_ms)),
        },
        trackers: BTreeMap::new(),
        options,
    };
    // Export aliases can change whether a Wi-Fi field consists of digits.
    let inspect_wifi_fields = !replay.header().anonymized;
    let mut previous_rf_status = None;
    let mut rf_status_reports = 0_u64;
    loop {
        let mut pose = None;
        let mut local_pose = None;
        let Some(step) = replay
            .read_step_observing(|bytes, event| match event {
                DongleEvent::Pose { tracker, .. } => {
                    if let Some(payload) = pose_payload(bytes) {
                        pose = shareable_pose(payload, event).ok();
                        if local_poses.is_some() && checked_known_pose(payload, event).is_ok() {
                            let private_bytes: Vec<_> = payload[RAW_UNKNOWN_34_35]
                                .iter()
                                .chain(&payload[POSE_SIZE..])
                                .copied()
                                .collect();
                            local_pose = Some((*tracker, payload.len(), private_bytes));
                        }
                    }
                }
                DongleEvent::Text {
                    tracker,
                    message: TrackerMessage::WifiHostInfo,
                } if inspect_wifi_fields => {
                    if let Some(fields) = wifi_field_shapes(bytes) {
                        summary.observe_wifi_fields(*tracker, fields);
                    }
                }
                _ => {}
            })
            .map_err(ReadError::Io)?
        else {
            break;
        };
        summary.observe(&step, pose);
        if let Some(DongleEvent::RfStatus { slots }) = &step.event {
            rf_status_reports = rf_status_reports.saturating_add(1);
            // Only the known state and flag bytes are safe to compare or display.
            let current = slots.map(|slot| (slot.status, slot.flags));
            if previous_rf_status != Some(current) {
                write_rf_status(&mut output, summary.last, offset, current)
                    .map_err(ReadError::Io)?;
                previous_rf_status = Some(current);
            }
        }
        if let Some(prev) = &mut local_poses
            && let Some((tracker, size, current)) = local_pose
        {
            // A shorter report must not replace the last report of this size.
            let previous = prev.entry((tracker.0, size)).or_default();
            write_raw_pose_changes(
                &mut output,
                tracker,
                summary.last,
                offset,
                previous,
                &current,
            )
            .map_err(ReadError::Io)?;
            *previous = current;
        }
    }

    writeln!(output, "ドングルの枠の状態: {rf_status_reports} 件").map_err(ReadError::Io)?;
    summary
        .write(output, offset, replay.table(), replay.stats())
        .map_err(ReadError::Io)
}

fn write_rf_status(
    out: &mut impl Write,
    at: Stamp,
    offset: Option<UtcOffset>,
    slots: [(u8, u8); 5],
) -> io::Result<()> {
    write!(out, "{}  枠の状態:", at.text(offset))?;
    for (slot, (status, flags)) in slots.into_iter().enumerate() {
        write!(out, " 枠{slot} 状態{status}・ビット0x{flags:02X}")?;
    }
    writeln!(out)
}

fn write_raw_pose_changes(
    out: &mut impl Write,
    tracker: TrackerLabel,
    at: Stamp,
    offset: Option<UtcOffset>,
    previous: &[u8],
    current: &[u8],
) -> io::Result<()> {
    // The first report of this size has no previous values.
    let mut changes = RAW_UNKNOWN_34_35
        .chain(POSE_SIZE..)
        .zip(previous.iter().zip(current))
        .filter_map(|(index, (old, new))| (old != new).then_some((index, new)))
        .peekable();
    if changes.peek().is_none() {
        return Ok(());
    }
    write!(
        out,
        "{} us  トラッカー {}  姿勢バイト差分",
        at.mono_us, tracker.0
    )?;
    for (index, value) in changes {
        write!(out, " +{index:02}={value:02X}")?;
    }
    writeln!(out, "\t{}", at.text(offset))
}

#[derive(Clone, Copy)]
struct Stamp {
    mono_us: u64,
    wall: Option<LogTime>,
}

impl Stamp {
    fn at(self, mono_us: u64) -> Self {
        let delta_us = i128::from(mono_us) - i128::from(self.mono_us);
        let wall = self.wall.and_then(|wall| {
            i64::try_from(i128::from(wall.0) + delta_us.div_euclid(1_000))
                .ok()
                .map(LogTime)
        });
        Self { mono_us, wall }
    }

    fn text(self, offset: Option<UtcOffset>) -> String {
        let elapsed = elapsed_text(self.mono_us);
        match (self.wall, offset) {
            (None, _) => format!("{elapsed} 秒"),
            (Some(wall), None) => format!("{elapsed} 秒 ({wall} UTC)"),
            (Some(wall), Some(offset)) => {
                let (date, clock) = wall.to_local(offset);
                let sign = if offset.0 < 0 { '-' } else { '+' };
                let minutes = offset.0.unsigned_abs();
                format!(
                    "{elapsed} 秒 ({wall} UTC / {date} {clock} {sign}{:02}:{:02})",
                    minutes / 60,
                    minutes % 60,
                )
            }
        }
    }
}

struct Summary {
    last: Stamp,
    trackers: BTreeMap<char, TrackerSummary>,
    options: SummaryOptions,
}

impl Summary {
    fn tracker(&mut self, label: TrackerLabel) -> &mut TrackerSummary {
        self.trackers
            .entry(label.0)
            .or_insert_with(|| TrackerSummary {
                setup: SetupTimeline {
                    keep_entries: self.options.setup_timeline,
                    ..SetupTimeline::default()
                },
                ..TrackerSummary::default()
            })
    }

    fn observe_wifi_fields(&mut self, tracker: TrackerLabel, fields: Vec<WifiFieldShape>) {
        let tracker = self.tracker(tracker);
        let count = tracker.wifi_fields.entry(fields).or_default();
        *count = count.saturating_add(1);
    }

    fn observe(&mut self, step: &ReplayStep, pose: Option<[u8; POSE_SIZE]>) {
        let now = Stamp {
            wall: step
                .wall_ms
                .map(LogTime)
                .or_else(|| self.last.at(step.mono_us).wall),
            mono_us: step.mono_us,
        };
        self.last = now;
        for transition in &step.transitions {
            let tracker = self.tracker(transition.tracker);
            if transition.to == Link::Unpaired
                && matches!(&step.event, Some(DongleEvent::Text { tracker, .. }) if *tracker == transition.tracker)
                && let Some(interval) = &mut tracker.receiving
            {
                interval.texts += 1;
            }
            tracker.transition(transition, now);
        }

        match &step.event {
            Some(DongleEvent::Pair { tracker, .. }) => {
                let tracker = self.tracker(*tracker);
                tracker.saw_pair = true;
                tracker.seen_at(now);
            }
            Some(DongleEvent::Pose { tracker, sample }) => {
                let tracker = self.tracker_data(*tracker, now);
                if let Some(bytes) = pose {
                    tracker.setup.observe_pose(now, bytes);
                }
                let status = i64::from(sample.tracking_status);
                if tracker.pose_status.observe(status, now) {
                    tracker.setup.tracking_change(now, "姿勢", status);
                }
                if sample.tracking_flags != 0 {
                    *tracker.pose_flags.entry(sample.tracking_flags).or_default() += 1;
                }
                if let Some(percent) = sample.battery_percent() {
                    tracker.battery_percent = Some(percent);
                }
                if let Some(pressed) = sample.power_button_pressed() {
                    if pressed && tracker.power_button_pressed != Some(true) {
                        tracker.power_button_presses =
                            tracker.power_button_presses.saturating_add(1);
                    }
                    tracker.power_button_pressed = Some(pressed);
                }
                if let Some(interval) = &mut tracker.receiving {
                    interval.poses += 1;
                }
            }
            Some(DongleEvent::Text { tracker, message }) => {
                let tracker = self.tracker_data(*tracker, now);
                tracker.setup.observe_text(now, message);
                if let TrackerMessage::SlamStatus { key: 6, value } = message
                    && tracker.slam_status.observe(*value, now)
                {
                    tracker.setup.tracking_change(now, "P61:6", *value);
                }
                if let Some(interval) = &mut tracker.receiving {
                    interval.texts += 1;
                }
            }
            Some(DongleEvent::OtherTrackerData { tracker, .. }) => {
                self.tracker_data(*tracker, now);
            }
            _ => {
                if let Some(tracker) = step.omitted_tracker.or(step.malformed_tracker) {
                    self.tracker_data(tracker, now);
                }
            }
        }
    }

    fn tracker_data(&mut self, label: TrackerLabel, now: Stamp) -> &mut TrackerSummary {
        let tracker = self.tracker(label);
        tracker.saw_tracker_data = true;
        tracker.seen_at(now);
        tracker
    }

    fn write(
        &self,
        mut out: impl Write,
        offset: Option<UtcOffset>,
        table: &TrackerTable,
        stats: ReplayStats,
    ) -> io::Result<()> {
        let pair_only = self
            .trackers
            .values()
            .filter(|tracker| tracker.saw_pair && !tracker.saw_tracker_data)
            .count();
        let lost = stats.estimated_lost.map_or_else(
            || "不明（締めの行に記録なし）".to_owned(),
            |n| format!("{n} 件（旧版に記録された参考値）"),
        );
        writeln!(out, "記録の終わり: {}", self.last.text(offset))?;
        writeln!(
            out,
            "受信報告: {} 件、不明 {} 件、不正 {} 件、省略 {} 件",
            stats.reports, stats.unknown_reports, stats.malformed_reports, stats.omitted_reports,
        )?;
        writeln!(
            out,
            "記録の行: 不明 {} 件、不正 {} 件",
            stats.rows.unknown, stats.rows.malformed,
        )?;
        writeln!(out, "取りこぼし（推定）: {lost}")?;
        writeln!(
            out,
            "記録に入らなかった項目〔書き込みの遅れ、保存先の上限〕: {} 件",
            stats.record_gap_items,
        )?;
        if let Some(dropped) = stats.dropped_reports {
            writeln!(out, "読み取りの破棄: {dropped} 件")?;
        }
        writeln!(
            out,
            "時刻が戻った行 (time_reversed): {}",
            stats.time_reversed
        )?;
        writeln!(out, "ペアリングの知らせだけに現れた名前: {pair_only}")?;

        for (&label, tracker) in &self.trackers {
            writeln!(out, "トラッカー {label}")?;
            tracker.write(&mut out, self.last, offset, self.options)?;
            if let Some(view) = table.view(TrackerLabel(label)) {
                writeln!(out, "  {}", map_text(view))?;
            }
        }
        Ok(())
    }
}

#[derive(Default)]
struct TrackerSummary {
    first: Option<Stamp>,
    last: Option<Stamp>,
    saw_pair: bool,
    saw_tracker_data: bool,
    receiving: Option<Interval>,
    completed: Vec<(Interval, Stamp)>,
    pose_status: TrackingStats,
    pose_flags: BTreeMap<u8, u64>,
    battery_percent: Option<u8>,
    power_button_pressed: Option<bool>,
    power_button_presses: u64,
    slam_status: TrackingStats,
    wifi_fields: BTreeMap<Vec<WifiFieldShape>, u64>,
    setup: SetupTimeline,
}

impl TrackerSummary {
    fn seen_at(&mut self, now: Stamp) {
        self.first.get_or_insert(now);
        self.last = Some(now);
    }

    fn transition(&mut self, transition: &Transition, now: Stamp) {
        if transition.to == Link::Receiving {
            self.receiving = Some(Interval {
                from: now.at(transition.at_us),
                poses: 0,
                texts: 0,
            });
        } else if let Some(interval) = self.receiving.take() {
            let anchor = if transition.to == Link::Silent {
                self.last.unwrap_or(now)
            } else {
                now
            };
            let end = anchor.at(transition.at_us);
            self.pose_status.close(end);
            self.slam_status.close(end);
            self.completed.push((interval, end));
        }
    }

    fn write(
        &self,
        out: &mut impl Write,
        recording_end: Stamp,
        offset: Option<UtcOffset>,
        options: SummaryOptions,
    ) -> io::Result<()> {
        if let (Some(first), Some(last)) = (self.first, self.last) {
            writeln!(
                out,
                "  見えた時間: {} 〜 {}",
                first.text(offset),
                last.text(offset),
            )?;
        }
        for (interval, end) in &self.completed {
            interval.write(out, *end, offset, "")?;
        }
        if let Some(interval) = &self.receiving {
            interval.write(out, recording_end, offset, "（記録終了時も受信中）")?;
        }
        self.pose_status.write(
            out,
            "姿勢",
            offset,
            recording_end,
            options.tracking_timeline,
        )?;
        if !self.pose_flags.is_empty() {
            let counts: Vec<_> = self
                .pose_flags
                .iter()
                .map(|(flags, count)| format!("0x{flags:02X} {count} 件"))
                .collect();
            writeln!(out, "  追跡の印（姿勢）: {}", counts.join("、"))?;
        }
        if let Some(percent) = self.battery_percent {
            writeln!(out, "  電池（最後の値）: {percent}%")?;
        }
        if self.power_button_pressed.is_some() {
            writeln!(out, "  電源ボタン押下: {} 回", self.power_button_presses)?;
        }
        self.slam_status.write(
            out,
            "P61:6",
            offset,
            recording_end,
            options.tracking_timeline,
        )?;
        for (fields, count) in &self.wifi_fields {
            let details: Vec<_> = fields
                .iter()
                .map(|field| {
                    let kind = if field.digits_only {
                        "数字"
                    } else {
                        "文字"
                    };
                    format!("{kind} {}", field.len)
                })
                .collect();
            if details.is_empty() {
                writeln!(out, "  WH 0 欄（{count} 件）")?;
            } else {
                writeln!(
                    out,
                    "  WH {} 欄: {}（{count} 件）",
                    fields.len(),
                    details.join("、")
                )?;
            }
        }
        self.setup.write(out, offset)
    }
}

#[derive(Default)]
struct SetupTimeline {
    keep_entries: bool,
    previous_pose: Option<[u8; POSE_SIZE]>,
    entries: Vec<(Stamp, SetupObservation)>,
    count: u64,
    first: Option<Stamp>,
    last: Option<Stamp>,
    sensitive_counts: BTreeMap<&'static str, u64>,
}

impl SetupTimeline {
    fn observe(&mut self, now: Stamp, observation: SetupObservation) {
        self.count = self.count.saturating_add(1);
        self.first.get_or_insert(now);
        self.last = Some(now);
        if self.keep_entries {
            self.entries.push((now, observation));
        }
    }

    fn observe_pose(&mut self, now: Stamp, bytes: [u8; POSE_SIZE]) {
        let changed = match self.previous_pose.replace(bytes) {
            None => SHAREABLE_POSE_MASK,
            Some(previous) => bytes
                .iter()
                .zip(previous)
                .enumerate()
                .fold(0, |changed, (index, (&new, old))| {
                    changed | (u64::from(new != old) << index)
                }),
        };
        if changed != 0 {
            self.observe(now, SetupObservation::Pose { bytes, changed });
        }
    }

    fn observe_text(&mut self, now: Stamp, message: &TrackerMessage) {
        match text_kind(message) {
            Some(TextKind::Timed(kind)) => {
                self.observe(now, SetupObservation::Text(kind));
            }
            Some(TextKind::Counted(kind)) => {
                *self.sensitive_counts.entry(kind).or_default() += 1;
            }
            None => {}
        }
    }

    fn tracking_change(&mut self, now: Stamp, source: &'static str, status: i64) {
        self.observe(now, SetupObservation::Tracking { source, status });
    }

    fn write(&self, out: &mut impl Write, offset: Option<UtcOffset>) -> io::Result<()> {
        if !self.keep_entries {
            if let (Some(first), Some(last)) = (self.first, self.last) {
                writeln!(
                    out,
                    "  セットアップ用の時系列: {} 件（{} 〜 {}）。詳細: --setup-timeline",
                    self.count,
                    first.text(offset),
                    last.text(offset),
                )?;
            } else {
                writeln!(out, "  セットアップ用の時系列: 0 件")?;
            }
        }
        if !self.entries.is_empty() {
            writeln!(out, "  セットアップ用の時系列:")?;
        }
        for (at, observation) in &self.entries {
            write!(out, "    {} ", at.text(offset))?;
            match observation {
                SetupObservation::Pose { bytes, changed } => {
                    write!(out, "姿勢バイト: ")?;
                    if changed & 1 != 0 {
                        write!(out, "先頭 [0]=0x{:02x}", bytes[0])?;
                    }
                    if changed & !1 != 0 {
                        if changed & 1 != 0 {
                            write!(out, "、")?;
                        }
                        write!(out, "残り")?;
                        for (index, byte) in bytes.iter().enumerate().skip(1) {
                            if changed & (1 << index) != 0 {
                                write!(out, " [{index}]=0x{byte:02x}")?;
                            }
                        }
                    }
                    writeln!(out)?;
                }
                SetupObservation::Text(kind) => writeln!(out, "文字列: {kind}")?,
                SetupObservation::Tracking { source, status } => {
                    writeln!(out, "追跡の状態（{source}）: {}", tracking_text(*status))?;
                }
            }
        }
        for (kind, count) in &self.sensitive_counts {
            writeln!(out, "  機密の文字列: {kind} {count} 件")?;
        }
        Ok(())
    }
}

enum SetupObservation {
    Pose {
        bytes: [u8; POSE_SIZE],
        changed: u64,
    },
    Text(&'static str),
    Tracking {
        source: &'static str,
        status: i64,
    },
}

enum TextKind {
    Timed(&'static str),
    Counted(&'static str),
}

fn text_kind(message: &TrackerMessage) -> Option<TextKind> {
    use DeviceInfoField::*;
    use TextKind::{Counted, Timed};
    use TrackerMessage::*;

    // Only constant labels leave replay. Device-supplied text and unknown kinds stay private.
    Some(match message {
        DeviceInfo { field, .. } => match field {
            Nads => Counted("NADS"),
            Nass => Counted("NASS"),
            Nasi => Counted("NASI"),
            Napi => Counted("NAPI"),
            Nav1 => Timed("NAV1"),
            Nari => Timed("NARI"),
            Nagn => Timed("NAGN"),
            Nana => Timed("NANA"),
            Nadn => Counted("NADN"),
            Nadi => Counted("NADI"),
        },
        Nazz => Timed("NAZZ"),
        MapStatus { .. } => Timed("MS"),
        LambdaStatus(_) => Timed("LS"),
        SlamAttributes(_) => Timed("LP"),
        SlamStatus { .. } => Timed("P61"),
        SlamError { .. } => Timed("P82:0"),
        DeviceError(_) => Timed("DEC"),
        Calibration(_) => Counted("C…"),
        WifiHostInfo => Counted("WH"),
        WifiInfoRequest => Timed("WS"),
        WifiConnected { .. } => Timed("WC"),
        WifiSetting(_) => Counted("Ws/Wp/Wt"),
        PowerOff => Timed("APF"),
        Reset => Timed("APR"),
        TrackerStatus { .. } => Timed("p83"),
        MapQuality { .. } | Unknown { .. } => return None,
    })
}

struct Interval {
    from: Stamp,
    poses: u64,
    texts: u64,
}

impl Interval {
    fn write(
        &self,
        out: &mut impl Write,
        end: Stamp,
        offset: Option<UtcOffset>,
        suffix: &str,
    ) -> io::Result<()> {
        writeln!(
            out,
            "  受信中: {} 〜 {}{suffix}。姿勢 {} 件、文字列 {} 件",
            self.from.text(offset),
            end.text(offset),
            self.poses,
            self.texts,
        )
    }
}

#[derive(Default)]
struct TrackingStats {
    last: Option<i64>,
    counts: BTreeMap<i64, u64>,
    changes: Vec<(Stamp, i64)>,
    active: Option<(Stamp, i64)>,
    durations: BTreeMap<i64, u64>,
    loss: Option<Stamp>,
    losses: Vec<LongLoss>,
}

impl TrackingStats {
    fn observe(&mut self, status: i64, now: Stamp) -> bool {
        *self.counts.entry(status).or_default() += 1;
        self.durations.entry(status).or_default();
        if self.active.is_none_or(|(_, previous)| previous != status) {
            self.close_state(now);
            self.active = Some((now, status));
        }
        if status == 2 {
            self.close_loss(now, LossEnd::TrackedAgain);
        } else {
            self.loss.get_or_insert(now);
        }
        if self.last == Some(status) {
            return false;
        }
        self.changes.push((now, status));
        self.last = Some(status);
        true
    }

    fn close_state(&mut self, end: Stamp) {
        if let Some((from, status)) = self.active.take() {
            let duration = self.durations.entry(status).or_default();
            *duration = duration.saturating_add(end.mono_us.saturating_sub(from.mono_us));
        }
    }

    fn close_loss(&mut self, end: Stamp, reason: LossEnd) {
        if let Some(from) = self.loss.take() {
            let loss = LongLoss { from, end, reason };
            if loss.duration() >= LONG_LOSS_US {
                self.losses.push(loss);
            }
        }
    }

    /// Use exactly the same boundary as the receiving interval, and forget its
    /// active states until this source reports again. Global changes stay intact.
    fn close(&mut self, end: Stamp) {
        self.close_state(end);
        self.close_loss(end, LossEnd::ReceptionEnded);
    }

    fn write(
        &self,
        out: &mut impl Write,
        source: &str,
        offset: Option<UtcOffset>,
        recording_end: Stamp,
        detailed: bool,
    ) -> io::Result<()> {
        if self.counts.is_empty() {
            return Ok(());
        }
        let counts: Vec<_> = self
            .counts
            .iter()
            .map(|(&status, count)| format!("{} {count} 件", tracking_text(status)))
            .collect();
        writeln!(out, "  追跡の状態（{source}）: {}", counts.join("、"))?;
        let mut durations = self.durations.clone();
        if let Some((from, status)) = self.active {
            let duration = durations.entry(status).or_default();
            *duration = duration.saturating_add(recording_end.mono_us.saturating_sub(from.mono_us));
        }
        let durations: Vec<_> = durations
            .iter()
            .map(|(&status, &micros)| {
                format!("{} {} 秒", tracking_text(status), elapsed_text(micros))
            })
            .collect();
        writeln!(
            out,
            "  状態の合計時間（{source}）: {}",
            durations.join("、")
        )?;
        writeln!(
            out,
            "  状態の切り替わり（{source}）: {} 回。詳細: --tracking-timeline",
            self.changes.len().saturating_sub(1),
        )?;
        let mut losses = self.losses.clone();
        if let Some(from) = self.loss {
            let loss = LongLoss {
                from,
                end: recording_end,
                reason: LossEnd::RecordingEnd,
            };
            if loss.duration() >= LONG_LOSS_US {
                losses.push(loss);
            }
        }
        losses.sort_by_key(|loss| (std::cmp::Reverse(loss.duration()), loss.from.mono_us));
        let remaining = losses.len().saturating_sub(LONG_LOSS_LIMIT);
        let remaining_us = losses
            .iter()
            .skip(LONG_LOSS_LIMIT)
            .fold(0_u64, |total, loss| total.saturating_add(loss.duration()));
        losses.truncate(LONG_LOSS_LIMIT);
        losses.sort_by_key(|loss| loss.from.mono_us);
        for loss in losses {
            write_long_loss(out, source, loss, offset)?;
        }
        if remaining != 0 {
            writeln!(
                out,
                "  追跡なし（{source}、{} 秒以上）の残り: {remaining} 区間、合計 {} 秒",
                LONG_LOSS_US / 1_000_000,
                elapsed_text(remaining_us)
            )?;
        }
        if detailed {
            for (at, status) in &self.changes {
                writeln!(out, "    {} {}", at.text(offset), tracking_text(*status))?;
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
enum LossEnd {
    TrackedAgain,
    ReceptionEnded,
    RecordingEnd,
}

impl LossEnd {
    fn text(self) -> &'static str {
        match self {
            Self::TrackedAgain => "追跡中に戻った",
            Self::ReceptionEnded => "受信が終わった",
            Self::RecordingEnd => "記録の終わり",
        }
    }
}

#[derive(Clone, Copy)]
struct LongLoss {
    from: Stamp,
    end: Stamp,
    reason: LossEnd,
}

impl LongLoss {
    fn duration(self) -> u64 {
        self.end.mono_us.saturating_sub(self.from.mono_us)
    }
}

fn write_long_loss(
    out: &mut impl Write,
    source: &str,
    loss: LongLoss,
    offset: Option<UtcOffset>,
) -> io::Result<()> {
    writeln!(
        out,
        "  追跡なし（{source}、{} 秒以上）: {} 〜 {}（{} 秒、{}）",
        LONG_LOSS_US / 1_000_000,
        loss.from.text(offset),
        loss.end.text(offset),
        elapsed_text(loss.duration()),
        loss.reason.text(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_signed_hour_and_minute_offsets() {
        for (text, minutes) in [("+9", 540), ("+09:30", 570), ("-03:30", -210), ("+0", 0)] {
            assert_eq!(parse_utc_offset(text), Some(UtcOffset(minutes)));
        }
        for text in ["9", "+24", "+1.5", "+09:3", "+09:60", "+010", "+09:+9"] {
            assert_eq!(parse_utc_offset(text), None);
        }
    }

    #[test]
    fn displays_elapsed_time_and_both_clock_times_across_midnight() {
        let stamp = Stamp {
            mono_us: 0,
            wall: Some(LogTime(86_399_000)),
        }
        .at(1_500_000);
        assert_eq!(
            stamp.text(Some(UtcOffset(-30))),
            "1.500 秒 (1970-01-02 00:00:00.500 UTC / 1970-01-01 23:30:00.500 -00:30)",
        );
    }
}
