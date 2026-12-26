//! Private ridge statistics: one startup read and asynchronous, atomic saves.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use openut_core::time::{LogDate, LogTime, UtcOffset};
use openut_space::Vec3;
use openut_space::estimate::{
    FitBaseline, FitSignature, Part, PartPrior, PriorSnapshot, SubsetPrior,
};
use serde::{Deserialize, Serialize};

use crate::config::{EstimateMethod, EstimateMode, EstimateSettings};

const FORMAT_VERSION: u32 = 1;
const FEATURE_VERSION: u32 = 1;
const RIDGE_REFS: u8 = 0;
const RIDGE_HIP: u8 = 1;
const SAVE_INTERVAL: Duration = Duration::from_secs(600);
const MIN_SAMPLES: u64 = 18_000;
const SUBSET_SAMPLES: u64 = 600;
const MAX_AGE_NS: i128 = 30 * 24 * 60 * 60 * 1_000_000_000;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum PriorNotice {
    Read,
    Write,
}

impl PriorNotice {
    pub(super) fn message(self) -> &'static str {
        match self {
            Self::Read => "過去の推定の記録を読み込めない部位は、記録なしで推定します。",
            Self::Write => "過去の推定の記録を書き込めませんでした。推定は続けます。",
        }
    }
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct SavedPrior {
    version: u32,
    feature_version: u32,
    ridge_refs: u8,
    ridge_hip: u8,
    parts: Vec<SavedPart>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct SavedPart {
    part: PartName,
    written_at: String,
    samples: u64,
    subsets: Vec<SavedSubset>,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum PartName {
    Torso,
    Left,
    Right,
}

impl From<PartName> for Part {
    fn from(part: PartName) -> Self {
        match part {
            PartName::Torso => Self::Torso,
            PartName::Left => Self::Left,
            PartName::Right => Self::Right,
        }
    }
}

impl From<Part> for PartName {
    fn from(part: Part) -> Self {
        match part {
            Part::Torso => Self::Torso,
            Part::Left => Self::Left,
            Part::Right => Self::Right,
        }
    }
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct SavedSubset {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    fit: Option<SavedSignature>,
    references: Vec<PartName>,
    hip: bool,
    length: usize,
    samples: u64,
    gram: Vec<f64>,
    rhs: Vec<[f64; 3]>,
    min: Vec<f64>,
    max: Vec<f64>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct SavedBaseline {
    height_m: f64,
    hmd_height_m: f64,
    up: [f64; 3],
    forward: [f64; 3],
    scatter: [f64; 4],
    samples: u64,
}
#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct SavedReferenceFit {
    part: PartName,
    baseline: SavedBaseline,
}
#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct SavedSignature {
    #[serde(default)]
    context: Vec<SavedReferenceFit>,
    target: SavedBaseline,
    references: Vec<SavedReferenceFit>,
}
impl From<&FitBaseline> for SavedBaseline {
    fn from(b: &FitBaseline) -> Self {
        Self {
            height_m: b.height_m,
            hmd_height_m: b.hmd_height_m,
            up: [b.up.x, b.up.y, b.up.z],
            forward: [b.forward.x, b.forward.y, b.forward.z],
            scatter: b.scatter,
            samples: b.samples,
        }
    }
}
impl SavedBaseline {
    fn snapshot(&self) -> FitBaseline {
        FitBaseline {
            height_m: self.height_m,
            hmd_height_m: self.hmd_height_m,
            up: Vec3::new(self.up[0], self.up[1], self.up[2]),
            forward: Vec3::new(self.forward[0], self.forward[1], self.forward[2]),
            scatter: self.scatter,
            samples: self.samples,
        }
    }
}
impl From<&FitSignature> for SavedSignature {
    fn from(f: &FitSignature) -> Self {
        Self {
            target: (&f.target).into(),
            context: f
                .context
                .iter()
                .map(|(part, b)| SavedReferenceFit {
                    part: (*part).into(),
                    baseline: b.into(),
                })
                .collect(),
            references: f
                .references
                .iter()
                .map(|(part, b)| SavedReferenceFit {
                    part: (*part).into(),
                    baseline: b.into(),
                })
                .collect(),
        }
    }
}
impl SavedSignature {
    fn snapshot(&self) -> FitSignature {
        FitSignature {
            target: self.target.snapshot(),
            context: self
                .context
                .iter()
                .map(|r| (r.part.into(), r.baseline.snapshot()))
                .collect(),
            references: self
                .references
                .iter()
                .map(|r| (r.part.into(), r.baseline.snapshot()))
                .collect(),
        }
    }
}

impl SavedPart {
    fn snapshot(&self) -> PartPrior {
        PartPrior {
            part: self.part.into(),
            samples: self.samples,
            subsets: self
                .subsets
                .iter()
                .map(|subset| SubsetPrior {
                    fit: subset.fit.as_ref().map(SavedSignature::snapshot),
                    references: subset.references.iter().copied().map(Into::into).collect(),
                    hip: subset.hip,
                    samples: subset.samples,
                    gram: subset.gram.clone(),
                    rhs: subset.rhs.clone(),
                    min: subset.min.clone(),
                    max: subset.max.clone(),
                })
                .collect(),
        }
    }
}

impl Default for SavedPrior {
    fn default() -> Self {
        Self {
            version: FORMAT_VERSION,
            feature_version: FEATURE_VERSION,
            ridge_refs: RIDGE_REFS,
            ridge_hip: RIDGE_HIP,
            parts: Vec::new(),
        }
    }
}

impl SavedPrior {
    fn decode(bytes: &[u8]) -> io::Result<Self> {
        Self::decode_with_fit(bytes, false)
    }

    fn decode_with_fit(bytes: &[u8], fit_watch: bool) -> io::Result<Self> {
        let saved: Self = serde_json::from_slice(bytes).map_err(|_| invalid())?;
        // Version 1 had an exact field whitelist. Even a null fit field was
        // unknown to 5485, so accepting it would change the default loader.
        if saved.version == 1 {
            let value: serde_json::Value = serde_json::from_slice(bytes).map_err(|_| invalid())?;
            if value["parts"]
                .as_array()
                .into_iter()
                .flatten()
                .flat_map(|p| p["subsets"].as_array().into_iter().flatten())
                .any(|s| s.as_object().is_some_and(|s| s.contains_key("fit")))
            {
                return Err(invalid());
            }
        }
        if (saved.version != FORMAT_VERSION && !(fit_watch && saved.version == 2))
            || (saved.version == 1
                && saved
                    .parts
                    .iter()
                    .flat_map(|p| &p.subsets)
                    .any(|s| s.fit.is_some()))
            || saved.feature_version != FEATURE_VERSION
            || saved.ridge_refs != RIDGE_REFS
            || saved.ridge_hip != RIDGE_HIP
            || saved.parts.iter().any(|part| {
                timestamp_ns(&part.written_at).is_none()
                    || part.samples < MIN_SAMPLES
                    || part.subsets.is_empty()
                    || part.subsets.iter().any(|subset| {
                        subset.length != subset.min.len() || subset.samples < SUBSET_SAMPLES
                    })
            })
        {
            return Err(invalid());
        }
        PriorSnapshot {
            parts: saved.parts.iter().map(SavedPart::snapshot).collect(),
        }
        .validate()
        .map_err(|_| invalid())?;
        Ok(saved)
    }

    fn startup_snapshot(&self, now_unix_s: u64) -> (Option<PriorSnapshot>, bool) {
        let now = i128::from(now_unix_s) * 1_000_000_000;
        let mut expired = false;
        let parts = self
            .parts
            .iter()
            .filter(|part| {
                let fresh = timestamp_ns(&part.written_at)
                    .is_some_and(|at| now.saturating_sub(at).max(0) <= MAX_AGE_NS);
                expired |= !fresh;
                fresh
            })
            .map(SavedPart::snapshot)
            .collect::<Vec<_>>();
        (
            (!parts.is_empty()).then_some(PriorSnapshot { parts }),
            expired,
        )
    }

    fn replace_parts(&mut self, snapshot: PriorSnapshot, now_unix_s: u64) -> io::Result<bool> {
        snapshot.validate().map_err(|_| invalid())?;
        if self.version == 1
            && snapshot
                .parts
                .iter()
                .flat_map(|p| &p.subsets)
                .any(|s| s.fit.is_some())
        {
            return Err(invalid());
        }
        let mut replaced = false;
        for mut part in snapshot.parts {
            if part.samples < MIN_SAMPLES {
                continue;
            }
            part.subsets.retain(|subset| {
                subset.samples >= SUBSET_SAMPLES && (self.version != 2 || subset.fit.is_some())
            });
            if part.subsets.is_empty() {
                continue;
            }
            let part_name = part.part;
            let replacement = SavedPart {
                part: part_name.into(),
                written_at: timestamp(now_unix_s),
                samples: part.samples,
                subsets: part
                    .subsets
                    .into_iter()
                    .map(|subset| SavedSubset {
                        fit: subset.fit.as_ref().map(Into::into),
                        references: subset.references.into_iter().map(Into::into).collect(),
                        hip: subset.hip,
                        length: subset.min.len(),
                        samples: subset.samples,
                        gram: subset.gram,
                        rhs: subset.rhs,
                        min: subset.min,
                        max: subset.max,
                    })
                    .collect(),
            };
            if let Some(previous) = self
                .parts
                .iter_mut()
                .find(|previous| Part::from(previous.part) == part_name)
            {
                *previous = replacement;
            } else {
                self.parts.push(replacement);
            }
            replaced = true;
        }
        self.parts.sort_by_key(|part| Part::from(part.part));
        Ok(replaced)
    }
}

fn invalid() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

fn timestamp(unix_s: u64) -> String {
    let milliseconds = i64::try_from(unix_s.saturating_mul(1_000)).unwrap_or(i64::MAX);
    let (date, clock) = LogTime(milliseconds).to_local(UtcOffset(0));
    format!(
        "{date}T{:02}:{:02}:{:02}Z",
        clock.hour, clock.minute, clock.second
    )
}

fn timestamp_ns(text: &str) -> Option<i128> {
    let utc = text
        .strip_suffix('Z')
        .or_else(|| text.strip_suffix("+00:00"))?;
    let bytes = utc.as_bytes();
    if bytes.len() < 19
        || [4, 7, 10, 13, 16]
            .into_iter()
            .zip(*b"--T::")
            .any(|(index, separator)| bytes[index] != separator)
        || bytes[..19]
            .iter()
            .enumerate()
            .any(|(index, byte)| ![4, 7, 10, 13, 16].contains(&index) && !byte.is_ascii_digit())
    {
        return None;
    }
    let number = |start, end| utc.get(start..end)?.parse::<u16>().ok();
    let at = LogTime::from_local(
        LogDate {
            year: i32::from(number(0, 4)?),
            month: u8::try_from(number(5, 7)?).ok()?,
            day: u8::try_from(number(8, 10)?).ok()?,
        },
        u8::try_from(number(11, 13)?).ok()?,
        u8::try_from(number(14, 16)?).ok()?,
        u8::try_from(number(17, 19)?).ok()?,
        0,
        UtcOffset(0),
    )?;
    let fraction = &utc[19..];
    let ns = if fraction.is_empty() {
        0
    } else {
        let digits = fraction.strip_prefix('.')?;
        if digits.is_empty()
            || digits.len() > 9
            || !digits.bytes().all(|byte| byte.is_ascii_digit())
        {
            return None;
        }
        digits.parse::<i128>().ok()? * 10_i128.pow(9 - digits.len() as u32)
    };
    Some(i128::from(at.0) * 1_000_000 + ns)
}

trait PriorIo: Send + Sync + 'static {
    fn read(&self, path: &Path) -> io::Result<Vec<u8>>;
    fn write(&self, path: &Path, bytes: &[u8]) -> io::Result<()>;
}

struct FileIo;

impl PriorIo for FileIo {
    fn read(&self, path: &Path) -> io::Result<Vec<u8>> {
        fs::read(path)
    }

    fn write(&self, path: &Path, bytes: &[u8]) -> io::Result<()> {
        crate::paths::replace_file(path, bytes)
    }
}

struct Worker {
    requests: mpsc::Sender<PriorSnapshot>,
    notices: mpsc::Receiver<PriorNotice>,
    handle: JoinHandle<()>,
}

pub(super) struct EstimatePrior {
    worker: Option<Worker>,
    next_save: Duration,
    notices: Vec<PriorNotice>,
}

impl EstimatePrior {
    pub(super) fn start(
        settings: EstimateSettings,
        path: Option<PathBuf>,
        now_unix_s: u64,
    ) -> (Self, Option<PriorSnapshot>, Option<PriorNotice>) {
        Self::start_with_fit(settings, path, now_unix_s, false)
    }

    fn start_with_fit(
        settings: EstimateSettings,
        path: Option<PathBuf>,
        now_unix_s: u64,
        fit_watch: bool,
    ) -> (Self, Option<PriorSnapshot>, Option<PriorNotice>) {
        Self::start_with_io_fit(
            settings,
            path,
            now_unix_s,
            Arc::new(FileIo),
            Arc::new(unix_now),
            fit_watch,
        )
    }

    #[cfg(test)]
    fn start_with_io(
        settings: EstimateSettings,
        path: Option<PathBuf>,
        now_unix_s: u64,
        io: Arc<dyn PriorIo>,
        clock: Arc<dyn Fn() -> u64 + Send + Sync>,
    ) -> (Self, Option<PriorSnapshot>, Option<PriorNotice>) {
        Self::start_with_io_fit(settings, path, now_unix_s, io, clock, false)
    }

    fn start_with_io_fit(
        settings: EstimateSettings,
        path: Option<PathBuf>,
        now_unix_s: u64,
        io: Arc<dyn PriorIo>,
        clock: Arc<dyn Fn() -> u64 + Send + Sync>,
        fit_watch: bool,
    ) -> (Self, Option<PriorSnapshot>, Option<PriorNotice>) {
        let mut store = Self {
            worker: None,
            next_save: SAVE_INTERVAL,
            notices: Vec::new(),
        };
        if !settings.history
            || settings.method != EstimateMethod::Ridge
            || settings.mode != EstimateMode::Estimate
        {
            return (store, None, None);
        }
        let Some(path) = path else {
            return (store, None, Some(PriorNotice::Read));
        };
        let (saved, mut notice) = match io.read(&path).and_then(|bytes| {
            if fit_watch {
                SavedPrior::decode_with_fit(&bytes, true)
            } else {
                SavedPrior::decode(&bytes)
            }
        }) {
            Ok(saved) => (saved, None),
            Err(_) => (SavedPrior::default(), Some(PriorNotice::Read)),
        };
        let mut saved = saved;
        let (snapshot, expired) = saved.startup_snapshot(now_unix_s);
        if expired {
            notice = Some(PriorNotice::Read);
        }
        if fit_watch {
            saved.version = 2;
        }
        let (requests, receiver) = mpsc::channel();
        let (sender, notices) = mpsc::channel();
        match thread::Builder::new()
            .name("estimate-prior".to_owned())
            .spawn(move || save_worker(path, saved, receiver, sender, io, clock))
        {
            Ok(handle) => {
                store.worker = Some(Worker {
                    requests,
                    notices,
                    handle,
                })
            }
            Err(_) => store.notices.push(PriorNotice::Write),
        }
        (store, snapshot, notice)
    }

    pub(super) fn due(&self, at: Duration) -> bool {
        self.worker.is_some() && at >= self.next_save
    }

    /// Called after learning: the caller copies statistics only when due.
    pub(super) fn snapshot(&mut self, at: Duration, snapshot: PriorSnapshot) {
        if !self.due(at) {
            return;
        }
        self.next_save = at.saturating_add(SAVE_INTERVAL);
        self.send(snapshot);
    }

    fn send(&mut self, snapshot: PriorSnapshot) {
        if snapshot.parts.is_empty() {
            return;
        }
        if let Some(worker) = &self.worker
            && worker.requests.send(snapshot).is_err()
        {
            self.notices.push(PriorNotice::Write);
        }
    }

    pub(super) fn take_notices(&mut self) -> Vec<PriorNotice> {
        if let Some(worker) = &self.worker {
            self.notices.extend(worker.notices.try_iter());
        }
        std::mem::take(&mut self.notices)
    }

    /// Only orderly shutdown requests the final snapshot and waits for file I/O.
    pub(super) fn finish(&mut self, snapshot: PriorSnapshot) -> Vec<PriorNotice> {
        self.send(snapshot);
        if let Some(Worker {
            requests,
            notices,
            handle,
        }) = self.worker.take()
        {
            drop(requests);
            if handle.join().is_err() {
                self.notices.push(PriorNotice::Write);
            }
            self.notices.extend(notices.try_iter());
        }
        self.take_notices()
    }
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |at| at.as_secs())
}

fn save_worker(
    path: PathBuf,
    mut saved: SavedPrior,
    receiver: mpsc::Receiver<PriorSnapshot>,
    notices: mpsc::Sender<PriorNotice>,
    io: Arc<dyn PriorIo>,
    clock: Arc<dyn Fn() -> u64 + Send + Sync>,
) {
    for snapshot in receiver {
        let mut updated = saved.clone();
        let result = updated
            .replace_parts(snapshot, clock())
            .and_then(|changed| {
                if !changed {
                    return Ok(());
                }
                let mut bytes = serde_json::to_vec_pretty(&updated).map_err(|_| invalid())?;
                bytes.push(b'\n');
                io.write(&path, &bytes)?;
                saved = updated;
                Ok(())
            });
        if result.is_err() {
            let _ = notices.send(PriorNotice::Write);
        }
    }
}

#[cfg(test)]
#[path = "estimate_prior_v1_fixture.rs"]
mod legacy_fixture;

#[cfg(test)]
mod tests {
    use std::io::{Cursor, Read};
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    use super::*;
    use crate::paths::TestDirectory;

    const NOW: u64 = 1_798_761_600;

    fn settings() -> EstimateSettings {
        EstimateSettings {
            method: EstimateMethod::Ridge,
            ..EstimateSettings::default()
        }
    }

    fn part(part: Part, samples: u64) -> PartPrior {
        let length = 20;
        let mut gram = vec![0.0; length * (length + 1) / 2];
        for row in 0..length {
            gram[row * (row + 1) / 2 + row] = 1.0;
        }
        let mut rhs = vec![[0.0; 3]; length];
        rhs[1] = [
            -0.0,
            f64::from_bits(0x0010_0000_0000_0001),
            std::f64::consts::PI,
        ];
        let mut min = vec![-2.0; length];
        let mut max = vec![2.0; length];
        min[0] = 1.0;
        max[0] = 1.0;
        PartPrior {
            part,
            samples,
            subsets: vec![SubsetPrior {
                fit: None,
                references: Vec::new(),
                hip: false,
                samples: SUBSET_SAMPLES,
                gram,
                rhs,
                min,
                max,
            }],
        }
    }

    fn snapshot() -> PriorSnapshot {
        PriorSnapshot {
            parts: vec![part(Part::Torso, MIN_SAMPLES)],
        }
    }

    fn saved(snapshot: PriorSnapshot, at: u64) -> SavedPrior {
        let mut saved = SavedPrior::default();
        assert!(saved.replace_parts(snapshot, at).unwrap());
        saved
    }

    fn json(saved: &SavedPrior) -> Vec<u8> {
        serde_json::to_vec(saved).unwrap()
    }

    fn bits(snapshot: &PriorSnapshot) -> Vec<u64> {
        snapshot
            .parts
            .iter()
            .flat_map(|part| &part.subsets)
            .flat_map(|subset| {
                subset
                    .gram
                    .iter()
                    .chain(subset.rhs.iter().flatten())
                    .chain(&subset.min)
                    .chain(&subset.max)
            })
            .map(|value| value.to_bits())
            .collect()
    }

    #[derive(Default)]
    struct MemoryIo {
        bytes: Mutex<Option<Vec<u8>>>,
        reads: AtomicUsize,
        writes: AtomicUsize,
        fail_next: AtomicBool,
    }

    impl PriorIo for MemoryIo {
        fn read(&self, _: &Path) -> io::Result<Vec<u8>> {
            self.reads.fetch_add(1, Ordering::Relaxed);
            self.bytes
                .lock()
                .unwrap()
                .clone()
                .ok_or(io::ErrorKind::NotFound.into())
        }

        fn write(&self, _: &Path, bytes: &[u8]) -> io::Result<()> {
            self.writes.fetch_add(1, Ordering::Relaxed);
            if self.fail_next.swap(false, Ordering::Relaxed) {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            *self.bytes.lock().unwrap() = Some(bytes.to_vec());
            Ok(())
        }
    }

    fn start(io: Arc<dyn PriorIo>) -> (EstimatePrior, Option<PriorSnapshot>, Option<PriorNotice>) {
        EstimatePrior::start_with_io(
            settings(),
            Some(PathBuf::from("synthetic-private-prior.json")),
            NOW,
            io,
            Arc::new(|| NOW),
        )
    }

    #[test]
    fn schema_is_an_exact_whitelist_and_float_bits_survive_json() {
        let expected = snapshot();
        let bytes = json(&saved(expected.clone(), NOW));
        let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        let keys = |value: &serde_json::Value| {
            value
                .as_object()
                .unwrap()
                .keys()
                .cloned()
                .collect::<Vec<_>>()
        };
        assert_eq!(
            keys(&value),
            [
                "feature_version",
                "parts",
                "ridge_hip",
                "ridge_refs",
                "version"
            ]
        );
        assert_eq!(
            keys(&value["parts"][0]),
            ["part", "samples", "subsets", "written_at"]
        );
        assert_eq!(
            keys(&value["parts"][0]["subsets"][0]),
            [
                "gram",
                "hip",
                "length",
                "max",
                "min",
                "references",
                "rhs",
                "samples"
            ]
        );
        assert_eq!(value["parts"][0]["part"], "torso");
        assert_eq!(value["parts"][0]["written_at"], timestamp(NOW));
        let (actual, expired) = SavedPrior::decode(&bytes).unwrap().startup_snapshot(NOW);
        assert!(!expired);
        let actual = actual.unwrap();
        assert_eq!(actual, expected);
        assert_eq!(bits(&actual), bits(&expected));
        for private in [
            "serial",
            "tracker_id",
            "position",
            "sequence",
            "timestamps",
            "path",
        ] {
            assert!(!String::from_utf8_lossy(&bytes).contains(private));
        }
    }

    #[test]
    fn invalid_fields_versions_order_lengths_and_numbers_are_ignored_with_one_generic_notice() {
        let valid: serde_json::Value =
            serde_json::from_slice(&json(&saved(snapshot(), NOW))).unwrap();
        let mut invalid = Vec::new();
        for (field, value) in [
            ("version", serde_json::json!(2)),
            ("feature_version", serde_json::json!(2)),
            ("ridge_refs", serde_json::json!(1)),
            ("ridge_hip", serde_json::json!(0)),
            ("private_unknown", serde_json::json!("private-not-logged")),
        ] {
            let mut edited = valid.clone();
            edited[field] = value;
            invalid.push(serde_json::to_vec(&edited).unwrap());
        }
        for edit in 0..7 {
            let mut edited = valid.clone();
            match edit {
                0 => edited["parts"][0]["subsets"][0]["length"] = serde_json::json!(19),
                1 => {
                    edited["parts"][0]["subsets"][0]["gram"]
                        .as_array_mut()
                        .unwrap()
                        .pop()
                        .unwrap();
                }
                2 => edited["parts"][0]["written_at"] = serde_json::json!("private-invalid-time"),
                3 => edited["parts"][0]["samples"] = serde_json::json!(MIN_SAMPLES - 1),
                4 => {
                    edited["parts"][0]["subsets"][0]["samples"] =
                        serde_json::json!(SUBSET_SAMPLES - 1)
                }
                5 => {
                    let duplicate = edited["parts"][0].clone();
                    edited["parts"].as_array_mut().unwrap().push(duplicate);
                }
                _ => {
                    edited["parts"][0]["subsets"][0]["references"] =
                        serde_json::json!(["right", "left"])
                }
            }
            invalid.push(serde_json::to_vec(&edited).unwrap());
        }
        invalid.extend([b"{".to_vec(), b"null".to_vec(), Vec::new()]);
        let nonfinite = String::from_utf8(json(&saved(snapshot(), NOW)))
            .unwrap()
            .replace("3.141592653589793", "1e400");
        invalid.push(nonfinite.into_bytes());
        for bytes in invalid {
            let io = Arc::new(MemoryIo {
                bytes: Mutex::new(Some(bytes)),
                ..MemoryIo::default()
            });
            let (mut store, loaded, notice) = start(io.clone());
            assert!(loaded.is_none());
            assert_eq!(notice, Some(PriorNotice::Read));
            assert!(store.finish(PriorSnapshot::default()).is_empty());
            assert_eq!(io.reads.load(Ordering::Relaxed), 1);
            assert_eq!(io.writes.load(Ordering::Relaxed), 0);
            assert!(!notice.unwrap().message().contains("private"));
            assert_eq!(notice.unwrap().message().lines().count(), 1);
        }
    }

    #[test]
    fn age_boundary_is_inclusive_and_future_timestamps_have_zero_age() {
        let age = 30 * 24 * 60 * 60;
        for (at, expected) in [(NOW - age, true), (NOW - age - 1, false), (NOW + age, true)] {
            let saved = saved(snapshot(), at);
            let (loaded, expired) = saved.startup_snapshot(NOW);
            assert_eq!(loaded.is_some(), expected);
            assert_eq!(expired, !expected);
        }
        let mut saved = saved(snapshot(), NOW - age);
        saved.parts[0].written_at = format!(
            "{}.000000001Z",
            timestamp(NOW - age - 1).trim_end_matches('Z')
        );
        assert!(saved.startup_snapshot(NOW).0.is_none());
        saved.parts[0].written_at = format!(
            "{}.000000001+00:00",
            timestamp(NOW - age).trim_end_matches('Z')
        );
        assert!(SavedPrior::decode(&json(&saved)).is_ok());
        assert!(saved.startup_snapshot(NOW).0.is_some());
        for invalid in [
            "2026-02-29T00:00:00Z",
            "2026-01-01T24:00:00Z",
            "2026-01-01T00:00:00+09:00",
            "2026-01-01T00:00:00.Z",
        ] {
            assert!(timestamp_ns(invalid).is_none());
        }
    }

    #[test]
    fn disabled_modes_do_not_read_write_or_start_a_worker() {
        struct NeverIo;
        impl PriorIo for NeverIo {
            fn read(&self, _: &Path) -> io::Result<Vec<u8>> {
                panic!("disabled read")
            }
            fn write(&self, _: &Path, _: &[u8]) -> io::Result<()> {
                panic!("disabled write")
            }
        }
        for settings in [
            crate::config::RunConfig::parse("[estimate]\nmethod='joint'\ngate='score'")
                .unwrap()
                .estimate,
            EstimateSettings {
                history: false,
                ..settings()
            },
            EstimateSettings {
                method: EstimateMethod::Joint,
                ..settings()
            },
            EstimateSettings {
                mode: EstimateMode::Hold,
                ..settings()
            },
        ] {
            let (mut store, loaded, notice) = EstimatePrior::start_with_io(
                settings,
                Some("unavailable/private".into()),
                NOW,
                Arc::new(NeverIo),
                Arc::new(|| panic!("disabled clock")),
            );
            assert!(loaded.is_none());
            assert_eq!(notice, None);
            assert!(!store.due(Duration::MAX));
            store.snapshot(Duration::MAX, snapshot());
            assert!(store.finish(snapshot()).is_empty());
        }
    }

    #[test]
    fn runtime_defaults_read_and_write_the_actual_prior_file() {
        let directory = TestDirectory::new().unwrap();
        let path = directory.0.join("estimate-prior.json");
        let expected = snapshot();
        fs::write(&path, json(&saved(expected.clone(), NOW))).unwrap();
        let estimate = crate::config::RunConfig::read(None).0.estimate;
        assert_eq!(estimate.method, EstimateMethod::Ridge);
        assert_eq!(estimate.gate, crate::config::EstimateGate::Turn);
        assert!(estimate.history);
        let (mut store, loaded, notice) = EstimatePrior::start(estimate, Some(path.clone()), NOW);
        assert_eq!(notice, None);
        assert_eq!(loaded, Some(expected.clone()));
        assert!(!store.due(Duration::from_secs(599)));
        assert!(store.due(Duration::from_secs(600)));
        fs::write(&path, b"must be replaced by the default runtime writer").unwrap();
        store.snapshot(Duration::from_secs(600), expected.clone());
        assert!(store.finish(expected.clone()).is_empty());
        let saved = SavedPrior::decode(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved.parts[0].snapshot(), expected.parts[0]);
    }

    #[test]
    fn interval_is_600_seconds_and_empty_snapshots_never_touch_disk() {
        let io = Arc::new(MemoryIo::default());
        let (mut store, loaded, notice) = start(io.clone());
        assert!(loaded.is_none());
        assert_eq!(notice, Some(PriorNotice::Read));
        assert!(!store.due(Duration::from_secs(599)));
        assert!(store.due(Duration::from_secs(600)));
        store.snapshot(Duration::from_secs(600), PriorSnapshot::default());
        assert!(!store.due(Duration::from_secs(1_199)));
        assert!(store.due(Duration::from_secs(1_200)));
        store.snapshot(Duration::from_secs(1_199), snapshot());
        store.snapshot(Duration::from_secs(1_200), snapshot());
        assert!(store.finish(PriorSnapshot::default()).is_empty());
        assert_eq!(io.reads.load(Ordering::Relaxed), 1);
        assert_eq!(io.writes.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn saves_replace_only_eligible_parts_and_preserve_old_disk_parts_without_reloading() {
        let mut original = snapshot();
        original.parts.extend([
            part(Part::Left, MIN_SAMPLES),
            part(Part::Right, MIN_SAMPLES),
        ]);
        let old = saved(original, NOW - 31 * 24 * 60 * 60);
        let bytes = json(&old);
        let io = Arc::new(MemoryIo {
            bytes: Mutex::new(Some(bytes)),
            ..MemoryIo::default()
        });
        let (mut store, loaded, notice) = start(io.clone());
        assert!(loaded.is_none());
        assert_eq!(notice, Some(PriorNotice::Read));
        let mut update = snapshot();
        update.parts[0].samples += 1;
        update.parts.push(part(Part::Left, MIN_SAMPLES - 1));
        let mut sparse = part(Part::Right, MIN_SAMPLES);
        sparse.subsets[0].samples = SUBSET_SAMPLES - 1;
        update.parts.push(sparse);
        assert!(store.finish(update).is_empty());
        let updated = SavedPrior::decode(io.bytes.lock().unwrap().as_ref().unwrap()).unwrap();
        assert_eq!(updated.parts.len(), 3);
        assert_eq!(updated.parts[0].samples, MIN_SAMPLES + 1);
        assert_eq!(updated.parts[0].written_at, timestamp(NOW));
        for index in [1, 2] {
            assert_eq!(updated.parts[index].written_at, old.parts[index].written_at);
            assert_eq!(updated.parts[index].snapshot(), old.parts[index].snapshot());
        }
        assert_eq!(io.reads.load(Ordering::Relaxed), 1);
        let (fresh, expired) = updated.startup_snapshot(NOW);
        assert!(expired);
        assert_eq!(fresh.unwrap().parts.len(), 1);
    }

    #[test]
    fn write_failure_reports_once_and_retries_at_the_next_interval() {
        let io = Arc::new(MemoryIo {
            fail_next: AtomicBool::new(true),
            ..MemoryIo::default()
        });
        let (mut store, _, _) = start(io.clone());
        store.snapshot(Duration::from_secs(600), snapshot());
        store.snapshot(Duration::from_secs(1_200), snapshot());
        assert_eq!(store.finish(PriorSnapshot::default()), [PriorNotice::Write]);
        assert_eq!(io.writes.load(Ordering::Relaxed), 2);
        assert!(SavedPrior::decode(io.bytes.lock().unwrap().as_ref().unwrap()).is_ok());
        assert_eq!(PriorNotice::Write.message().lines().count(), 1);
        assert!(!PriorNotice::Write.message().contains("synthetic-private"));
    }

    #[test]
    fn learning_thread_does_not_wait_for_json_or_a_blocked_file_writer() {
        struct BlockedIo {
            entered: mpsc::Sender<thread::ThreadId>,
            release: Mutex<mpsc::Receiver<()>>,
        }
        impl PriorIo for BlockedIo {
            fn read(&self, _: &Path) -> io::Result<Vec<u8>> {
                Err(io::ErrorKind::NotFound.into())
            }
            fn write(&self, _: &Path, _: &[u8]) -> io::Result<()> {
                self.entered.send(thread::current().id()).unwrap();
                self.release.lock().unwrap().recv().unwrap();
                Ok(())
            }
        }
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let (mut store, _, _) = start(Arc::new(BlockedIo {
            entered: entered_tx,
            release: Mutex::new(release_rx),
        }));
        store.snapshot(Duration::from_secs(600), snapshot());
        let writer = entered_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_ne!(writer, thread::current().id());
        // The first write is blocked; this second post-send hook still returns.
        store.snapshot(Duration::from_secs(1_200), snapshot());
        assert!(!store.due(Duration::from_secs(1_200)));
        release_tx.send(()).unwrap();
        assert_eq!(
            entered_rx.recv_timeout(Duration::from_secs(5)).unwrap(),
            writer
        );
        release_tx.send(()).unwrap();
        assert!(store.finish(PriorSnapshot::default()).is_empty());
    }

    #[test]
    fn orderly_exit_saves_without_waiting_for_the_interval_and_failed_atomic_replace_preserves_disk()
     {
        let directory = TestDirectory::new().unwrap();
        let path = directory.0.join("estimate-prior.json");
        let (mut store, _, _) = EstimatePrior::start(settings(), Some(path.clone()), NOW);
        assert!(store.finish(snapshot()).is_empty());
        let actual = SavedPrior::decode(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(actual.parts[0].snapshot(), snapshot().parts[0]);
        let blocked = directory.0.join("blocked.json");
        fs::create_dir(&blocked).unwrap();
        fs::write(blocked.join("private.txt"), b"preserved").unwrap();
        let (mut store, loaded, notice) =
            EstimatePrior::start(settings(), Some(blocked.clone()), NOW);
        assert!(loaded.is_none());
        assert_eq!(notice, Some(PriorNotice::Read));
        assert_eq!(store.finish(snapshot()), [PriorNotice::Write]);
        assert_eq!(fs::read(blocked.join("private.txt")).unwrap(), b"preserved");
        assert!(fs::read_dir(&directory.0).unwrap().all(|entry| {
            !entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .contains(".tmp-")
        }));
    }

    #[test]
    fn diagnostic_report_never_includes_prior_files_or_statistics() {
        let directory = TestDirectory::new().unwrap();
        let logs = directory.0.join("logs");
        fs::create_dir(&logs).unwrap();
        fs::write(logs.join("openut-20261231.log"), b"PUBLIC-LOG\n").unwrap();
        for root in [&directory.0, &logs] {
            fs::write(
                root.join("estimate-prior.json"),
                b"PRIVATE-PRIOR-STATISTICS-1.23456789",
            )
            .unwrap();
        }
        let request = crate::report_io::ReportRequest {
            reports_dir: directory.0.join("reports"),
            app_log_dir: Some(logs),
            recording_dir: None,
            calibration_attempts_dir: None,
            config_path: None,
            tracker_names_path: Some(directory.0.join("tracker-names.json")),
            environment: crate::report::Environment::default(),
            known_values: crate::report::KnownValues::default(),
            now_ms: (NOW * 1_000) as i64,
        };
        let result = crate::report_io::create_report_with(request, |_| false).unwrap();
        let mut archive =
            zip::ZipArchive::new(Cursor::new(fs::read(result.path).unwrap())).unwrap();
        assert!(archive.len() >= 3);
        for index in 0..archive.len() {
            let mut file = archive.by_index(index).unwrap();
            assert!(!file.name().unwrap().contains("estimate-prior"));
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes).unwrap();
            let text = String::from_utf8_lossy(&bytes);
            assert!(!text.contains("PRIVATE-PRIOR"));
            assert!(!text.contains("1.23456789"));
        }
    }

    #[test]
    fn default_v1_bytes_equal_the_unmodified_5485_schema_serialization() {
        let hex = legacy_fixture::V1_HEX.as_bytes();
        let expected: Vec<u8> = hex
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
            .collect();
        let mut actual = serde_json::to_vec_pretty(&saved(snapshot(), NOW)).unwrap();
        actual.push(b'\n');
        assert!(actual == expected, "legacy v1 serialization bytes changed");
    }

    fn fitted_snapshot() -> PriorSnapshot {
        let mut snapshot = snapshot();
        snapshot.parts[0].subsets[0].fit = Some(FitSignature {
            target: FitBaseline {
                height_m: 1.0,
                hmd_height_m: 1.7,
                // Valid normalized component medians need not be orthogonal.
                up: Vec3::new(
                    -0.003312268701676062,
                    0.9999930792287675,
                    0.0016942168149166495,
                ),
                forward: Vec3::new(
                    -0.0015170962041983372,
                    0.0018246396268941814,
                    -0.9999971845507062,
                ),
                scatter: [0.0; 4],
                samples: 5,
            },
            references: Vec::new(),
            context: Vec::new(),
        });
        let fit = snapshot.parts[0].subsets[0].fit.as_mut().unwrap();
        fit.context = [Part::Torso, Part::Left, Part::Right]
            .into_iter()
            .map(|p| (p, fit.target.clone()))
            .collect();
        snapshot
    }

    #[test]
    fn fit_v2_roundtrip_accepts_v1_and_default_rejects_v2_without_changing_legacy_bytes() {
        let legacy = json(&saved(snapshot(), NOW));
        let on = SavedPrior::decode_with_fit(&legacy, true).unwrap();
        assert_eq!(json(&on), legacy);
        assert!(on.parts[0].subsets[0].fit.is_none());
        let mut null_fit: serde_json::Value = serde_json::from_slice(&legacy).unwrap();
        null_fit["parts"][0]["subsets"][0]["fit"] = serde_json::Value::Null;
        let null_fit = serde_json::to_vec(&null_fit).unwrap();
        assert!(SavedPrior::decode(&null_fit).is_err());
        assert!(SavedPrior::decode_with_fit(&null_fit, true).is_err());
        let mut fitted = SavedPrior {
            version: 2,
            ..SavedPrior::default()
        };
        let expected = fitted_snapshot();
        assert!(fitted.replace_parts(expected.clone(), NOW).unwrap());
        let bytes = json(&fitted);
        assert!(SavedPrior::decode(&bytes).is_err());
        let decoded = SavedPrior::decode_with_fit(&bytes, true).unwrap();
        assert_eq!(decoded.parts[0].snapshot(), expected.parts[0]);
        for invalid in [
            "zero_vector",
            "negative_scatter",
            "nonfinite",
            "wrong_reference",
        ] {
            let mut value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            let fit = &mut value["parts"][0]["subsets"][0]["fit"];
            match invalid {
                "zero_vector" => fit["target"]["up"] = serde_json::json!([0, 0, 0]),
                "negative_scatter" => fit["target"]["scatter"] = serde_json::json!([-1, 0, 0, 0]),
                "nonfinite" => fit["target"]["height_m"] = serde_json::Value::Null,
                _ => {
                    fit["references"] =
                        serde_json::json!([{"part":"left","baseline":fit["target"].clone()}])
                }
            }
            assert!(
                SavedPrior::decode_with_fit(&serde_json::to_vec(&value).unwrap(), true).is_err(),
                "{invalid}"
            );
        }
    }

    #[test]
    fn fit_v2_preserves_both_height_scatter_values_and_rejects_incomplete_scatter() {
        let mut expected = fitted_snapshot();
        let signature = expected.parts[0].subsets[0].fit.as_mut().unwrap();
        signature.target.scatter = [0.001, 1.0, 2.0, 0.02];
        signature.target.samples = 20;
        signature
            .context
            .iter_mut()
            .find(|(part, _)| *part == Part::Torso)
            .unwrap()
            .1 = signature.target.clone();
        let mut fitted = SavedPrior {
            version: 2,
            ..SavedPrior::default()
        };
        assert!(fitted.replace_parts(expected.clone(), NOW).unwrap());
        let bytes = json(&fitted);
        let decoded = SavedPrior::decode_with_fit(&bytes, true).unwrap();
        assert_eq!(decoded.parts[0].snapshot(), expected.parts[0]);
        assert!(SavedPrior::decode(&bytes).is_err());
        for scatter in [
            serde_json::json!([0.001, 1.0, 2.0]),
            serde_json::json!([0.001, 1.0, 2.0, -0.01]),
            serde_json::json!([0.001, 1.0, 2.0, null]),
        ] {
            let mut value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            value["parts"][0]["subsets"][0]["fit"]["target"]["scatter"] = scatter;
            assert!(
                SavedPrior::decode_with_fit(&serde_json::to_vec(&value).unwrap(), true).is_err()
            );
        }
    }

    #[test]
    fn fit_v2_real_worker_saves_loads_then_default_start_keeps_unknown_version_behavior() {
        let io = Arc::new(MemoryIo::default());
        let legacy = json(&saved(snapshot(), NOW));
        *io.bytes.lock().unwrap() = Some(legacy.clone());
        let (mut store, loaded, notice) = EstimatePrior::start_with_io_fit(
            settings(),
            Some(PathBuf::from("synthetic-private-prior.json")),
            NOW,
            io.clone(),
            Arc::new(|| NOW),
            true,
        );
        assert_eq!(loaded.unwrap(), snapshot());
        assert!(notice.is_none());
        assert!(store.finish(PriorSnapshot::default()).is_empty());
        assert_eq!(*io.bytes.lock().unwrap(), Some(legacy));
        assert_eq!(io.writes.load(Ordering::Relaxed), 0);
        let expected = fitted_snapshot();
        let (mut store, _, _) = EstimatePrior::start_with_io_fit(
            settings(),
            Some(PathBuf::from("synthetic-private-prior.json")),
            NOW,
            io.clone(),
            Arc::new(|| NOW),
            true,
        );
        assert!(store.finish(expected.clone()).is_empty());
        let bytes = io.bytes.lock().unwrap().clone().unwrap();
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&bytes).unwrap()["version"],
            2
        );
        let (mut on, loaded, notice) = EstimatePrior::start_with_io_fit(
            settings(),
            Some(PathBuf::from("synthetic-private-prior.json")),
            NOW,
            io.clone(),
            Arc::new(|| NOW),
            true,
        );
        assert_eq!(loaded, Some(expected));
        assert!(notice.is_none());
        on.finish(PriorSnapshot::default());
        let (mut off, loaded, notice) = start(io.clone());
        assert!(loaded.is_none());
        assert_eq!(notice, Some(PriorNotice::Read));
        off.finish(PriorSnapshot::default());
        assert_eq!(*io.bytes.lock().unwrap(), Some(bytes));
        assert_eq!(io.writes.load(Ordering::Relaxed), 1);
    }
}
