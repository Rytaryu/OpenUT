//! Streaming, coordinate-free statistics for an ordered motion recording.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Write};
use std::path::Path;

use serde::Serialize;

use super::{
    DeviceClass, GapReason, GapSource, Hand, Header, Pose, ReadError, ReadStats, Reader, Record,
    Row, SpaceCause, SteamVrEvent,
};

const SECOND: u64 = 1_000_000;

#[derive(Debug, Serialize)]
pub struct Report {
    pub session: Option<String>,
    pub tool: Option<String>,
    pub started_utc: Option<String>,
    pub started_wall_ms: u64,
    pub dongle_session: Option<String>,
    pub first_t_us: Option<u64>,
    pub last_t_us: Option<u64>,
    pub duration_seconds: f64,
    pub segments: u64,
    pub compressed_segments: u64,
    pub active_segments: u64,
    pub rows: BTreeMap<&'static str, u64>,
    pub skipped: Skipped,
    pub gaps: Gaps,
    pub trackers: Vec<Tracker>,
    pub steamvr: SteamVrSummary,
    pub spaces: BTreeMap<&'static str, u64>,
    pub last_space_has_calibration: Option<bool>,
}

#[derive(Debug, Default, Serialize)]
pub struct Skipped {
    pub malformed_lines: u64,
    pub unknown_types: u64,
    pub unknown_fields: u64,
    pub order_late: u64,
    pub unjoined_segments: u64,
    pub unknown_transform_poses: u64,
}

#[derive(Debug, Default, Serialize)]
pub struct Gaps {
    pub items_by_reason: BTreeMap<&'static str, u64>,
    pub items_by_source: BTreeMap<&'static str, u64>,
    pub by_reason_and_source: BTreeMap<String, GapCount>,
    pub space_lost: u64,
}

#[derive(Debug, Default, Serialize)]
pub struct GapCount {
    pub rows: u64,
    pub items: u64,
}

#[derive(Debug, Serialize)]
pub struct Tracker {
    pub slot: char,
    pub dev: Option<u8>,
    pub pose_count: u64,
    pub median_per_second: f64,
    pub observed_us: u64,
    pub unobserved_gap_us: u64,
    pub state_time_fraction: StateFractions,
    pub losses: Losses,
    pub output_states: BTreeMap<u8, u64>,
    pub output_null: u64,
}

#[derive(Debug, Default, Serialize)]
pub struct StateFractions {
    pub state_2: Option<f64>,
    pub state_3: Option<f64>,
    pub state_4: Option<f64>,
    pub other: Option<f64>,
}

#[derive(Debug, Default, Serialize)]
pub struct Losses {
    pub completed: u64,
    pub less_than_1s: u64,
    pub from_1_to_5s: u64,
    pub from_5_to_20s: u64,
    pub from_20_to_60s: u64,
    pub at_least_60s: u64,
    pub maximum_seconds: Option<f64>,
    pub incomplete: u64,
    pub started_not_tracking: u64,
    pub right_censored: u64,
}

#[derive(Debug, Default, Serialize)]
pub struct SteamVrSummary {
    pub vr_rows: u64,
    pub median_per_second: f64,
    pub hmd_ok_fraction: Option<f64>,
    pub left_ok_fraction: Option<f64>,
    pub right_ok_fraction: Option<f64>,
    pub other_tracker_indices: u64,
    pub events: BTreeMap<&'static str, u64>,
}

/// A histogram of populated second bins, including zero bins between observations.
/// Long gaps cost one histogram entry, never one allocation per elapsed second.
#[derive(Default)]
struct Rate {
    current: Option<(u64, u64)>,
    histogram: BTreeMap<u64, u64>,
}

impl Rate {
    fn add(&mut self, t: u64) {
        let second = t / SECOND;
        if let Some((previous, count)) = self.current {
            if previous == second {
                self.current = Some((previous, count + 1));
                return;
            }
            *self.histogram.entry(count).or_default() += 1;
            *self.histogram.entry(0).or_default() += second.saturating_sub(previous + 1);
        }
        self.current = Some((second, 1));
    }

    fn median(mut self) -> f64 {
        if let Some((_, count)) = self.current {
            *self.histogram.entry(count).or_default() += 1;
        }
        let total: u64 = self.histogram.values().sum();
        if total == 0 {
            return 0.0;
        }
        let mut at = 0;
        let mut middle = [None, None];
        for (count, bins) in self.histogram {
            for (index, target) in [(0, (total - 1) / 2), (1, total / 2)] {
                if middle[index].is_none() && target < at + bins {
                    middle[index] = Some(count);
                }
            }
            at += bins;
        }
        (middle[0].unwrap_or(0) as f64 + middle[1].unwrap_or(0) as f64) / 2.0
    }
}

struct Loss {
    first: u64,
    preceded_by_tracking: bool,
}

#[derive(Default)]
struct TrackerState {
    count: u64,
    rate: Rate,
    previous: Option<(u64, i8)>,
    state_us: [u64; 4],
    unobserved_gap_us: u64,
    loss: Option<Loss>,
    losses: Losses,
    output_states: BTreeMap<u8, u64>,
    output_null: u64,
}

impl TrackerState {
    fn finish_loss(&mut self, returned_at: Option<u64>) {
        let Some(loss) = self.loss.take() else {
            return;
        };
        if !loss.preceded_by_tracking {
            self.losses.started_not_tracking += 1;
        }
        if returned_at.is_none() {
            self.losses.right_censored += 1;
        }
        if let Some(returned_at) = returned_at.filter(|_| loss.preceded_by_tracking) {
            let duration = returned_at - loss.first;
            self.losses.completed += 1;
            *match duration {
                0..SECOND => &mut self.losses.less_than_1s,
                SECOND..5_000_000 => &mut self.losses.from_1_to_5s,
                5_000_000..20_000_000 => &mut self.losses.from_5_to_20s,
                20_000_000..60_000_000 => &mut self.losses.from_20_to_60s,
                _ => &mut self.losses.at_least_60s,
            } += 1;
            let seconds = duration as f64 / SECOND as f64;
            self.losses.maximum_seconds = Some(
                self.losses
                    .maximum_seconds
                    .map_or(seconds, |old| old.max(seconds)),
            );
        } else {
            self.losses.incomplete += 1;
        }
    }

    fn observe(&mut self, pose: &Pose) {
        self.count += 1;
        self.rate.add(pose.t);
        let previous_tracking = if let Some((t, state)) = self.previous {
            let delta = pose.t - t;
            if delta >= SECOND {
                self.unobserved_gap_us = self.unobserved_gap_us.saturating_add(delta);
                self.finish_loss(None);
                false
            } else {
                let index = match state {
                    2 => 0,
                    3 => 1,
                    4 => 2,
                    _ => 3,
                };
                self.state_us[index] = self.state_us[index].saturating_add(delta);
                state == 2
            }
        } else {
            false
        };
        if pose.st == 2 {
            self.finish_loss(Some(pose.t));
        } else if self.loss.is_none() {
            self.loss = Some(Loss {
                first: pose.t,
                preceded_by_tracking: previous_tracking,
            });
        }
        match &pose.out {
            Some(output) => *self.output_states.entry(output.s).or_default() += 1,
            None => self.output_null += 1,
        }
        self.previous = Some((pose.t, pose.st));
    }

    fn finish(mut self, slot: char, dev: Option<u8>) -> Tracker {
        self.finish_loss(None);
        let observed_us = self.state_us.iter().sum();
        let fraction = |index| fraction(self.state_us[index], observed_us);
        Tracker {
            slot,
            dev,
            pose_count: self.count,
            median_per_second: self.rate.median(),
            observed_us,
            unobserved_gap_us: self.unobserved_gap_us,
            state_time_fraction: StateFractions {
                state_2: fraction(0),
                state_3: fraction(1),
                state_4: fraction(2),
                other: fraction(3),
            },
            losses: self.losses,
            output_states: self.output_states,
            output_null: self.output_null,
        }
    }
}

fn fraction(count: u64, total: u64) -> Option<f64> {
    (total != 0).then(|| count as f64 / total as f64)
}

/// Header strings are untrusted. Only the documented timestamp session syntax is displayed.
fn session(value: &str) -> Option<String> {
    let (stamp, suffix) = value.split_once('-')?;
    if stamp.len() != 8 || !stamp.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let mut parts = suffix.split('-');
    let clock = parts.next()?;
    if clock.len() != 6 || !clock.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if let Some(number) = parts.next()
        && (number.is_empty() || !number.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    parts.next().is_none().then(|| value.to_owned())
}

fn tool(value: &str) -> Option<String> {
    let version = semver::Version::parse(value.strip_prefix("openut ")?).ok()?;
    let pre = version.pre.as_str();
    if !pre.is_empty()
        && !pre.split('.').all(|part| {
            ["alpha", "beta", "rc"].contains(&part)
                || (!part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
        })
    {
        return None;
    }
    // Build metadata may contain arbitrary user text and is unnecessary for the version.
    Some(format!(
        "openut {}.{}.{}{}{}",
        version.major,
        version.minor,
        version.patch,
        if pre.is_empty() { "" } else { "-" },
        pre
    ))
}

pub fn read(path: &Path) -> Result<Report, ReadError> {
    let mut reader = Reader::open(path)?;
    let mut summary = Summary::default();
    for record in reader.by_ref() {
        match record {
            Ok(record) => summary.observe(&record),
            Err(ReadError::HeaderMismatch) => break,
            Err(error) => return Err(error),
        }
    }
    Ok(summary.finish(reader.stats()))
}

#[derive(Default)]
pub struct Summary {
    header: Option<Header>,
    first: Option<u64>,
    last: Option<u64>,
    rows: BTreeMap<&'static str, u64>,
    gaps: Gaps,
    trackers: BTreeMap<(char, Option<u8>), TrackerState>,
    vr_rate: Rate,
    vr_rows: u64,
    vr_ok: [u64; 3],
    other_trackers: BTreeSet<u32>,
    events: BTreeMap<&'static str, u64>,
    spaces: BTreeMap<&'static str, u64>,
    last_calibration: Option<bool>,
}

impl Summary {
    pub fn observe(&mut self, record: &Record) {
        if let Some(t) = record.row.t() {
            self.first.get_or_insert(t);
            self.last = Some(t);
        }
        let kind = match &record.row {
            Row::Header(header) => {
                self.header = Some(header.clone());
                "header"
            }
            Row::Pose(pose) => {
                self.trackers
                    .entry((pose.slot, pose.dev))
                    .or_default()
                    .observe(pose);
                "pose"
            }
            Row::Vr(vr) => {
                self.vr_rows += 1;
                self.vr_rate.add(vr.t);
                let mut ok = [false; 3];
                for device in &vr.dev {
                    match device.c {
                        DeviceClass::Hmd => ok[0] |= device.ok,
                        DeviceClass::Controller => match device.hand {
                            Some(Hand::Left) => ok[1] |= device.ok,
                            Some(Hand::Right) => ok[2] |= device.ok,
                            None => {}
                        },
                        DeviceClass::Tracker => {
                            self.other_trackers.insert(device.i);
                        }
                    }
                }
                for (count, ok) in self.vr_ok.iter_mut().zip(ok) {
                    *count += u64::from(ok);
                }
                "vr"
            }
            Row::Space(space) => {
                let cause = match space.cause {
                    SpaceCause::Start => "start",
                    SpaceCause::Calibration => "calibration",
                    SpaceCause::File => "file",
                    SpaceCause::SpaceChange => "space_change",
                    SpaceCause::Other => "other",
                };
                *self.spaces.entry(cause).or_default() += 1;
                self.last_calibration = Some(space.calibration.is_some());
                "space"
            }
            Row::SteamVr(event) => {
                let event = match event.event {
                    SteamVrEvent::Connected => "connected",
                    SteamVrEvent::Disconnected => "disconnected",
                    SteamVrEvent::SpaceChanged => "space_changed",
                };
                *self.events.entry(event).or_default() += 1;
                "steamvr"
            }
            Row::Gap(gap) => {
                let reason = match gap.reason {
                    GapReason::Queue => "queue",
                    GapReason::Limit => "limit",
                };
                let source = match gap.src {
                    Some(GapSource::Main) => "main",
                    Some(GapSource::Client) => "client",
                    None => "none",
                };
                let count = self.gaps.items_by_reason.entry(reason).or_default();
                *count = count.saturating_add(gap.items);
                let count = self.gaps.items_by_source.entry(source).or_default();
                *count = count.saturating_add(gap.items);
                let group = self
                    .gaps
                    .by_reason_and_source
                    .entry(format!("{reason}/{source}"))
                    .or_default();
                group.rows += 1;
                group.items = group.items.saturating_add(gap.items);
                self.gaps.space_lost += u64::from(gap.space_lost == Some(true));
                "gap"
            }
            Row::Est(_) => "est",
            Row::Setting(_) => "setting",
            Row::Host(_) => "host",
            Row::Restart(_) => "restart",
            Row::Clock(_) => "clock",
            Row::Footer(_) => "footer",
        };
        *self.rows.entry(kind).or_default() += 1;
    }

    pub fn finish(self, stats: &ReadStats) -> Report {
        let header = self.header.as_ref();
        let started_wall_ms = header.map_or(0, |h| h.started_wall_ms);
        Report {
            session: header.and_then(|h| session(&h.session)),
            tool: header.and_then(|h| tool(&h.tool)),
            started_utc: (started_wall_ms <= 253_402_300_799_999).then(|| {
                format!(
                    "{} UTC",
                    crate::report::utc_stamp(started_wall_ms as i64, true)
                )
            }),
            started_wall_ms,
            dongle_session: header
                .and_then(|h| h.dongle_session.as_deref())
                .and_then(session),
            first_t_us: self.first,
            last_t_us: self.last,
            duration_seconds: self
                .last
                .zip(self.first)
                .map_or(0.0, |(last, first)| (last - first) as f64 / SECOND as f64),
            segments: stats.segments,
            compressed_segments: stats.compressed_segments,
            active_segments: stats.active_segments,
            rows: self.rows,
            skipped: Skipped {
                malformed_lines: stats.malformed_lines,
                unknown_types: stats.unknown_types,
                unknown_fields: stats.unknown_fields,
                order_late: stats.order_late,
                unjoined_segments: stats.unjoined_segments,
                unknown_transform_poses: stats.unknown_transform_poses,
            },
            gaps: self.gaps,
            trackers: self
                .trackers
                .into_iter()
                .map(|((slot, dev), state)| state.finish(slot, dev))
                .collect(),
            steamvr: SteamVrSummary {
                vr_rows: self.vr_rows,
                median_per_second: self.vr_rate.median(),
                hmd_ok_fraction: fraction(self.vr_ok[0], self.vr_rows),
                left_ok_fraction: fraction(self.vr_ok[1], self.vr_rows),
                right_ok_fraction: fraction(self.vr_ok[2], self.vr_rows),
                other_tracker_indices: self.other_trackers.len() as u64,
                events: self.events,
            },
            spaces: self.spaces,
            last_space_has_calibration: self.last_calibration,
        }
    }
}

pub fn write_json(report: &Report, out: &mut impl Write) -> io::Result<()> {
    serde_json::to_writer_pretty(&mut *out, report)?;
    writeln!(out)
}

fn percent(value: Option<f64>) -> String {
    value.map_or_else(|| "不明".to_owned(), |v| format!("{:.2}%", v * 100.0))
}

fn text(value: &Option<String>) -> &str {
    value.as_deref().unwrap_or("不明")
}

fn number(value: Option<impl std::fmt::Display>) -> String {
    value.map_or_else(|| "不明".to_owned(), |value| value.to_string())
}

pub fn write_text(report: &Report, out: &mut impl Write) -> io::Result<()> {
    writeln!(out, "セッション: {}", text(&report.session))?;
    writeln!(out, "OpenUTのバージョン: {}", text(&report.tool))?;
    writeln!(out, "開始日時（UTC）: {}", text(&report.started_utc))?;
    writeln!(
        out,
        "開始時刻（Unix時刻、ミリ秒）: {}",
        report.started_wall_ms
    )?;
    writeln!(
        out,
        "ドングルのセッション: {}",
        text(&report.dongle_session)
    )?;
    writeln!(
        out,
        "記録時間: {:.6}秒（最初 {} / 最後 {}マイクロ秒）",
        report.duration_seconds,
        number(report.first_t_us),
        number(report.last_t_us)
    )?;
    writeln!(
        out,
        "セグメント: {}（圧縮 {} / 記録中 {}）",
        report.segments, report.compressed_segments, report.active_segments
    )?;
    for (kind, count) in &report.rows {
        writeln!(out, "行 {kind}: {count}")?;
    }
    let s = &report.skipped;
    writeln!(
        out,
        "読み取り時の集計: 壊れた行 {} / 未知の種類 {} / 未知の項目 {} / 順序が遅れた行 {} / 結合しなかったセグメント {} / 変換が不明な姿勢 {}",
        s.malformed_lines,
        s.unknown_types,
        s.unknown_fields,
        s.order_late,
        s.unjoined_segments,
        s.unknown_transform_poses
    )?;
    for (reason, count) in &report.gaps.items_by_reason {
        writeln!(out, "未記録の項目（理由 {reason}）: {count}")?;
    }
    for (source, count) in &report.gaps.items_by_source {
        writeln!(out, "未記録の項目（送信元 {source}）: {count}")?;
    }
    for (group, count) in &report.gaps.by_reason_and_source {
        writeln!(
            out,
            "未記録の項目（理由/送信元 {group}）: gap {}行 / {}項目",
            count.rows, count.items
        )?;
    }
    writeln!(
        out,
        "変換が不明になった未記録区間: {}",
        report.gaps.space_lost
    )?;
    for tracker in &report.trackers {
        writeln!(
            out,
            "トラッカー {} / dev {}: 姿勢 {} / 毎秒の件数の中央値 {:.3}",
            tracker.slot,
            number(tracker.dev),
            tracker.pose_count,
            tracker.median_per_second
        )?;
        let f = &tracker.state_time_fraction;
        writeln!(
            out,
            "  状態ごとの時間の割合: 2 {} / 3 {} / 4 {} / その他 {}",
            percent(f.state_2),
            percent(f.state_3),
            percent(f.state_4),
            percent(f.other)
        )?;
        writeln!(
            out,
            "  観測時間 {} / 未観測時間 {}マイクロ秒",
            tracker.observed_us, tracker.unobserved_gap_us
        )?;
        let l = &tracker.losses;
        writeln!(
            out,
            "  追跡中から復帰まで確認できた喪失 {}: 1秒未満 {} / 1〜5秒未満 {} / 5〜20秒未満 {} / 20〜60秒未満 {} / 60秒以上 {} / 最長 {}秒",
            l.completed,
            l.less_than_1s,
            l.from_1_to_5s,
            l.from_5_to_20s,
            l.from_20_to_60s,
            l.at_least_60s,
            number(l.maximum_seconds)
        )?;
        writeln!(
            out,
            "  開始前の追跡か復帰を確認できない喪失 {} / 開始前の追跡が不明 {} / 復帰が不明 {}",
            l.incomplete, l.started_not_tracking, l.right_censored
        )?;
        for (state, count) in &tracker.output_states {
            writeln!(out, "  送信状態 {state}: {count}")?;
        }
        writeln!(out, "  送信なし: {}", tracker.output_null)?;
    }
    let vr = &report.steamvr;
    writeln!(
        out,
        "SteamVR: 姿勢の行 {} / 毎秒の件数の中央値 {:.3}",
        vr.vr_rows, vr.median_per_second
    )?;
    writeln!(
        out,
        "姿勢が正しい割合: HMD {} / 左 {} / 右 {}",
        percent(vr.hmd_ok_fraction),
        percent(vr.left_ok_fraction),
        percent(vr.right_ok_fraction)
    )?;
    writeln!(out, "ほかのトラッカーの数: {}", vr.other_tracker_indices)?;
    for (event, count) in &vr.events {
        writeln!(out, "SteamVRのイベント {event}: {count}")?;
    }
    for (cause, count) in &report.spaces {
        writeln!(out, "変換の理由 {cause}: {count}")?;
    }
    writeln!(
        out,
        "最後の変換のキャリブレーション: {}",
        match report.last_space_has_calibration {
            Some(true) => "あり",
            Some(false) => "なし",
            None => "変換なし",
        }
    )
}
