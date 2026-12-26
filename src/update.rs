//! Release selection and polling rules. HTTP and installation stay at separate boundaries.

use std::cmp::Ordering;
use std::time::Duration;

use semver::Version;
use serde_json::Value;

pub mod install;
pub mod install_io;
pub mod provenance;

pub const RELEASES_URL: &str = "https://api.github.com/repos/Rytaryu/OpenUT/releases?per_page=20";
pub const RELEASES_PAGE: &str = "https://github.com/Rytaryu/OpenUT/releases";
pub const STABLE_RELEASE_PAGE: &str = "https://github.com/Rytaryu/OpenUT/releases/latest";
pub const RESPONSE_LIMIT: usize = 1_048_576;
pub const CHECK_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);
pub const INSTALLER_LIMIT: u64 = 256 * 1024 * 1024;
pub const CHECKSUM_LIMIT: u64 = 1024;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DownloadAsset {
    pub name: String,
    pub url: String,
    pub size: u64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InstallAssets {
    pub installer: DownloadAsset,
    pub checksum: DownloadAsset,
    pub provenance: DownloadAsset,
    pub digest: [u8; 32],
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReleaseNotice {
    pub version: String,
    pub tag: String,
    pub page_url: String,
    pub notes: Option<String>,
    pub assets: Option<InstallAssets>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CheckFailure {
    Connection,
    Timeout,
    Http(u16),
    Unreadable,
}

impl CheckFailure {
    /// These bounded categories deliberately exclude responses, URLs and OS messages.
    pub fn log_line(self) -> String {
        let reason = match self {
            Self::Connection => "つながらない".to_owned(),
            Self::Timeout => "時間切れ".to_owned(),
            Self::Http(status) => format!("HTTP {status}"),
            Self::Unreadable => "読めない".to_owned(),
        };
        format!("更新の確かめ　できませんでした　{reason}")
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RequestSpec {
    pub url: &'static str,
    pub headers: [(&'static str, &'static str); 3],
    pub connect_timeout: Duration,
    pub total_timeout: Duration,
    pub response_limit: usize,
}

pub const fn check_request() -> RequestSpec {
    RequestSpec {
        url: RELEASES_URL,
        headers: [
            ("Accept", "application/vnd.github+json"),
            ("X-GitHub-Api-Version", "2022-11-28"),
            ("User-Agent", "OpenUT"),
        ],
        connect_timeout: Duration::from_secs(10),
        total_timeout: Duration::from_secs(30),
        response_limit: RESPONSE_LIMIT,
    }
}

pub struct Response {
    pub status: u16,
    pub bytes: Vec<u8>,
}

pub trait ReleaseTransport {
    fn get(&mut self, request: RequestSpec) -> Result<Response, CheckFailure>;
}

/// A disabled check never even calls the transport boundary.
pub fn check_with(
    enabled: bool,
    current: &str,
    beta: bool,
    transport: &mut impl ReleaseTransport,
) -> Result<Option<ReleaseNotice>, CheckFailure> {
    if !enabled {
        return Ok(None);
    }
    let response = transport.get(check_request())?;
    if response.status != 200 {
        return Err(CheckFailure::Http(response.status));
    }
    select_release(current, beta, &response.bytes)
}

/// Reads only the documented public release fields. Bad individual entries are ignored.
pub fn select_release(
    current: &str,
    beta: bool,
    response: &[u8],
) -> Result<Option<ReleaseNotice>, CheckFailure> {
    if response.len() > RESPONSE_LIMIT {
        return Err(CheckFailure::Unreadable);
    }
    let current = Version::parse(current).map_err(|_| CheckFailure::Unreadable)?;
    let response: Value = serde_json::from_slice(response).map_err(|_| CheckFailure::Unreadable)?;
    let entries = response.as_array().ok_or(CheckFailure::Unreadable)?;
    let selected = entries
        .iter()
        .filter_map(|entry| {
            if entry.get("draft")?.as_bool()? {
                return None;
            }
            let tag = entry.get("tag_name")?.as_str()?;
            let version = parse_tag(tag)?;
            let prerelease = entry.get("prerelease")?.as_bool()?;
            let stable = !prerelease && version.major >= 1 && version.pre.is_empty();
            if !stable && !beta && !(current.major == 0 && version.major == 0) {
                return None;
            }
            Some((entry, version, tag))
        })
        .max_by(|(_, left, _), (_, right, _)| left.cmp_precedence(right));
    let Some((entry, version, tag)) = selected else {
        return Ok(None);
    };
    if version.cmp_precedence(&current) != Ordering::Greater {
        return Ok(None);
    }
    let page_url = entry
        .get("html_url")
        .and_then(Value::as_str)
        .filter(|url| {
            url.starts_with("https://github.com/Rytaryu/OpenUT/releases/")
                && !url.chars().any(char::is_control)
        })
        .unwrap_or(RELEASES_PAGE)
        .to_owned();
    let notes = entry.get("body").and_then(Value::as_str).map(release_notes);
    Ok(Some(ReleaseNotice {
        version: version.to_string(),
        tag: tag.to_owned(),
        page_url,
        notes,
        assets: install_assets(&version.to_string(), tag, entry.get("assets")),
    }))
}

pub fn parse_tag(tag: &str) -> Option<Version> {
    let version = Version::parse(tag.strip_prefix('v')?).ok()?;
    version.build.is_empty().then_some(version)
}

pub fn parse_digest(text: &str) -> Option<[u8; 32]> {
    if text.len() != 64 || !text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let mut bytes = [0; 32];
    for (index, target) in bytes.iter_mut().enumerate() {
        *target = u8::from_str_radix(&text[index * 2..index * 2 + 2], 16).ok()?;
    }
    Some(bytes)
}

fn install_assets(version: &str, tag: &str, assets: Option<&Value>) -> Option<InstallAssets> {
    let assets = assets?.as_array()?;
    let name = format!("OpenUT-{version}-windows-x64-setup.exe");
    let checksum_name = format!("{name}.sha256");
    let provenance_name = format!("{name}.sigstore.json");
    let asset = |name: &str, limit: u64| -> Option<(&Value, DownloadAsset)> {
        let mut matches = assets
            .iter()
            .filter(|asset| asset.get("name").and_then(Value::as_str) == Some(name));
        let entry = matches.next()?;
        if matches.next().is_some() || entry.get("state")?.as_str()? != "uploaded" {
            return None;
        }
        let size = entry.get("size")?.as_u64()?;
        if size == 0 || size > limit {
            return None;
        }
        let url = format!("https://github.com/Rytaryu/OpenUT/releases/download/{tag}/{name}");
        if entry.get("browser_download_url")?.as_str()? != url {
            return None;
        }
        Some((
            entry,
            DownloadAsset {
                name: name.to_owned(),
                url,
                size,
            },
        ))
    };
    let (entry, installer) = asset(&name, INSTALLER_LIMIT)?;
    let digest = parse_digest(entry.get("digest")?.as_str()?.strip_prefix("sha256:")?)?;
    let (_, checksum) = asset(&checksum_name, CHECKSUM_LIMIT)?;
    let (_, provenance) = asset(&provenance_name, provenance::BUNDLE_LIMIT)?;
    Some(InstallAssets {
        installer,
        checksum,
        provenance,
        digest,
    })
}

fn release_notes(body: &str) -> String {
    let cleaned: String = body
        .chars()
        .filter(|character| *character == '\n' || !character.is_control())
        .collect();
    let mut lines = cleaned.lines();
    let text = lines.by_ref().take(10).collect::<Vec<_>>().join("\n");
    let mut characters = text.chars();
    let mut visible: String = characters.by_ref().take(500).collect();
    if lines.next().is_some() || characters.next().is_some() {
        visible.push('…');
    }
    visible
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CheckTicket(u64);

/// Monotonic polling policy, independent of threads, clocks and the UI toolkit.
pub struct CheckSchedule {
    enabled: bool,
    due: Duration,
    generation: u64,
    in_flight: Option<CheckTicket>,
    notice: Option<ReleaseNotice>,
}

impl CheckSchedule {
    pub fn new(enabled: bool, now: Duration) -> Self {
        Self {
            enabled,
            due: now,
            generation: 0,
            in_flight: None,
            notice: None,
        }
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    pub fn notice(&self) -> Option<&ReleaseNotice> {
        self.notice.as_ref()
    }

    pub fn set_enabled(&mut self, enabled: bool, now: Duration) {
        if self.enabled == enabled {
            return;
        }
        self.enabled = enabled;
        self.generation = self.generation.wrapping_add(1);
        self.in_flight = None;
        self.due = now;
        if !enabled {
            self.notice = None;
        }
    }

    /// A changed candidate preference invalidates every result selected before it.
    pub fn reselect(&mut self, now: Duration) {
        self.generation = self.generation.wrapping_add(1);
        self.in_flight = None;
        self.notice = None;
        self.due = now;
    }

    pub fn tick(&mut self, now: Duration) -> Option<CheckTicket> {
        if !self.enabled || self.in_flight.is_some() || now < self.due {
            return None;
        }
        self.generation = self.generation.wrapping_add(1);
        let ticket = CheckTicket(self.generation);
        self.in_flight = Some(ticket);
        self.due = now.saturating_add(CHECK_INTERVAL);
        Some(ticket)
    }

    /// Returns true only for a still-enabled, current request. Failures retain the prior notice.
    pub fn complete(
        &mut self,
        ticket: CheckTicket,
        result: Result<Option<ReleaseNotice>, CheckFailure>,
    ) -> bool {
        if !self.enabled || self.in_flight != Some(ticket) {
            return false;
        }
        self.in_flight = None;
        if let Ok(notice) = result {
            self.notice = notice;
        }
        true
    }
}

#[cfg(test)]
mod tests;
