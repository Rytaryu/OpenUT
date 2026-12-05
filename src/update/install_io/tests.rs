use std::collections::VecDeque;
use std::io::{self, Cursor};
use std::sync::atomic::AtomicU64;

use super::*;
use crate::update::install::{ArchiveHash, BlockReason};

static NEXT: AtomicU64 = AtomicU64::new(0);
struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "openut-update-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(path.join("old")).unwrap();
        Self(path)
    }
    fn executable(&self) -> PathBuf {
        self.0.join("old/OpenUT.exe")
    }
    fn cache(&self) -> PathBuf {
        self.0.join("cache")
    }
    fn target(&self) -> PathBuf {
        self.0.join("OpenUT-0.2.0")
    }
    fn partial(&self) -> PathBuf {
        self.0.join("OpenUT-0.2.0.partial")
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn archive(version_file: &str, manifest: &str) -> Vec<u8> {
    let cursor = Cursor::new(Vec::new());
    let mut writer = zip::ZipWriter::new(cursor);
    for (name, content) in [
        ("OpenUT-0.2.0/OpenUT.exe", b"not an executable".as_slice()),
        ("OpenUT-0.2.0/VERSION.txt", version_file.as_bytes()),
        (
            "OpenUT-0.2.0/openut/driver.vrdrivermanifest",
            manifest.as_bytes(),
        ),
    ] {
        writer
            .start_file(
                name,
                zip::write::SimpleFileOptions::default()
                    .compression_method(zip::CompressionMethod::Stored),
            )
            .unwrap();
        writer.write_all(content).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

fn valid_archive() -> Vec<u8> {
    archive(
        "OpenUT 0.2.0\nコミット 不明\n種類 リリース\n確かめた機能 なし（読むだけ）\n",
        r#"{"name":"openut"}"#,
    )
}

struct Fake {
    replies: VecDeque<Vec<u8>>,
    calls: usize,
}
impl DownloadTransport for Fake {
    fn open(
        &mut self,
        asset: &DownloadAsset,
        policy: DownloadPolicy,
    ) -> Result<Box<dyn Read + Send>, InstallFailure> {
        self.calls += 1;
        assert_eq!(policy, download_policy());
        assert_eq!(policy.per_read_timeout, Duration::from_secs(30));
        assert!(policy.https_only);
        assert_eq!(policy.max_redirects, 10);
        assert!(
            asset
                .url
                .starts_with("https://github.com/Rytaryu/OpenUT/releases/download/v0.2.0/")
        );
        Ok(Box::new(Cursor::new(self.replies.pop_front().unwrap())))
    }
}
fn inputs(zip: Vec<u8>) -> (InstallAssets, Fake) {
    let mut hash = ArchiveHash::default();
    hash.add(&zip);
    let digest = hash.finish();
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    let name = "OpenUT-0.2.0-windows-x64.zip";
    let checksum = format!("{hex}  {name}\n").into_bytes();
    let assets = InstallAssets {
        zip: DownloadAsset {
            name: name.into(),
            url: format!("https://github.com/Rytaryu/OpenUT/releases/download/v0.2.0/{name}"),
            size: zip.len() as u64,
        },
        checksum: DownloadAsset {
            name: format!("{name}.sha256"),
            url: format!(
                "https://github.com/Rytaryu/OpenUT/releases/download/v0.2.0/{name}.sha256"
            ),
            size: checksum.len() as u64,
        },
        digest,
    };
    (
        assets,
        Fake {
            replies: VecDeque::from([zip, checksum]),
            calls: 0,
        },
    )
}

#[test]
fn existing_file_directory_or_partial_release_is_never_reused_or_written() {
    for kind in 0..3 {
        let temp = Temp::new();
        if kind == 0 {
            fs::write(temp.target(), b"keep").unwrap();
        } else {
            fs::create_dir(temp.target()).unwrap();
            if kind == 2 {
                fs::write(temp.target().join("OpenUT.exe"), b"existing").unwrap();
                fs::write(
                    temp.target().join("VERSION.txt"),
                    "OpenUT 0.2.0\ncommit\n種類 リリース".as_bytes(),
                )
                .unwrap();
            }
        }
        let (assets, mut fake) = inputs(valid_archive());
        let result = prepare_with(
            "0.2.0",
            &assets,
            &temp.executable(),
            &temp.cache(),
            &mut fake,
            &AtomicBool::new(false),
            |_| {},
        );
        assert!(matches!(result, Err(InstallFailure::AlreadyExists)));
        assert_eq!(fake.calls, 0);
        assert!(!temp.cache().exists());
        assert!(!temp.partial().exists());
        if kind == 0 {
            assert_eq!(fs::read(temp.target()).unwrap(), b"keep");
        }
    }
}

#[test]
fn side_by_side_prepare_checks_then_commits_without_touching_old_release() {
    let temp = Temp::new();
    fs::write(temp.executable(), b"old").unwrap();
    let (assets, mut fake) = inputs(valid_archive());
    let mut progress = Vec::new();
    let prepared = prepare_with(
        "0.2.0",
        &assets,
        &temp.executable(),
        &temp.cache(),
        &mut fake,
        &AtomicBool::new(false),
        |event| {
            if let DownloadEvent::Progress { read, total } = event {
                progress.push((read, total));
            }
        },
    )
    .unwrap();
    assert_eq!(fake.calls, 2);
    assert!(temp.partial().exists());
    assert!(!temp.target().exists());
    assert_eq!(progress.last(), Some(&(assets.zip.size, assets.zip.size)));
    assert!(fs::read_dir(temp.cache()).unwrap().next().is_none());
    let ready = prepared.commit(InstallContext::default()).unwrap();
    assert_eq!(ready.directory, temp.target());
    assert_eq!(ready.version, "0.2.0");
    assert!(!temp.partial().exists());
    assert_eq!(fs::read(temp.executable()).unwrap(), b"old");
    assert!(
        temp.target()
            .join("openut/driver.vrdrivermanifest")
            .is_file()
    );
}

#[test]
fn fresh_operation_or_existing_target_at_commit_discards_staging_and_preserves_destination() {
    for existing in [false, true] {
        let temp = Temp::new();
        let (assets, mut fake) = inputs(valid_archive());
        let prepared = prepare_with(
            "0.2.0",
            &assets,
            &temp.executable(),
            &temp.cache(),
            &mut fake,
            &AtomicBool::new(false),
            |_| {},
        )
        .unwrap();
        let context = if existing {
            fs::create_dir(temp.target()).unwrap();
            fs::write(temp.target().join("keep"), b"keep").unwrap();
            InstallContext::default()
        } else {
            InstallContext {
                steamvr_running: true,
                ..InstallContext::default()
            }
        };
        let result = prepared.commit(context);
        if existing {
            assert!(matches!(result, Err(InstallFailure::AlreadyExists)));
            assert!(temp.target().join("keep").is_file());
        } else {
            assert!(matches!(
                result,
                Err(InstallFailure::Blocked(BlockReason::SteamVr))
            ));
            assert!(!temp.target().exists());
        }
        assert!(!temp.partial().exists());
    }
}

#[test]
fn malformed_download_checksum_version_and_manifest_remove_only_staging() {
    for kind in 0..7 {
        let temp = Temp::new();
        fs::write(temp.executable(), b"old").unwrap();
        let zip = match kind {
            4 => archive(
                "OpenUT 9.0.0\ncommit\n種類 リリース",
                r#"{"name":"openut"}"#,
            ),
            5 => archive("OpenUT 0.2.0\ncommit\n種類 リリース", r#"{"name":"other"}"#),
            6 => b"not a ZIP archive".to_vec(),
            _ => valid_archive(),
        };
        let (mut assets, mut fake) = inputs(zip);
        match kind {
            0 => assets.zip.size += 1,
            1 => assets.zip.size -= 1,
            2 => assets.digest = [0; 32],
            3 => fake.replies[1][0] = b'x',
            _ => {}
        }
        let result = prepare_with(
            "0.2.0",
            &assets,
            &temp.executable(),
            &temp.cache(),
            &mut fake,
            &AtomicBool::new(false),
            |_| {},
        );
        assert!(result.is_err(), "case {kind}");
        assert!(!temp.target().exists());
        assert!(!temp.partial().exists());
        assert_eq!(fs::read(temp.executable()).unwrap(), b"old");
        assert!(fs::read_dir(temp.cache()).unwrap().next().is_none());
    }
}

#[test]
fn cancellation_is_checked_between_reads_and_before_extraction_and_cleans_staging() {
    let temp = Temp::new();
    let (assets, mut fake) = inputs(valid_archive());
    let cancel = AtomicBool::new(false);
    let result = prepare_with(
        "0.2.0",
        &assets,
        &temp.executable(),
        &temp.cache(),
        &mut fake,
        &cancel,
        |event| {
            if matches!(event, DownloadEvent::Progress { .. }) {
                cancel.store(true, Ordering::Release);
            }
        },
    );
    assert!(matches!(result, Err(InstallFailure::Cancelled)));
    assert!(!temp.partial().exists());
    assert!(!temp.target().exists());
    assert_eq!(fake.calls, 1);
    assert!(fs::read_dir(temp.cache()).unwrap().next().is_none());
}

#[test]
fn read_failure_and_abandoned_prepared_result_leave_old_version_usable() {
    struct Broken;
    impl Read for Broken {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::Error::new(io::ErrorKind::TimedOut, "private text"))
        }
    }
    struct BrokenTransport;
    impl DownloadTransport for BrokenTransport {
        fn open(
            &mut self,
            _: &DownloadAsset,
            _: DownloadPolicy,
        ) -> Result<Box<dyn Read + Send>, InstallFailure> {
            Ok(Box::new(Broken))
        }
    }
    let temp = Temp::new();
    let (assets, _) = inputs(valid_archive());
    assert!(matches!(
        prepare_with(
            "0.2.0",
            &assets,
            &temp.executable(),
            &temp.cache(),
            &mut BrokenTransport,
            &AtomicBool::new(false),
            |_| {}
        ),
        Err(InstallFailure::Download)
    ));
    assert!(!temp.partial().exists());
    let (assets, mut fake) = inputs(valid_archive());
    let prepared = prepare_with(
        "0.2.0",
        &assets,
        &temp.executable(),
        &temp.cache(),
        &mut fake,
        &AtomicBool::new(false),
        |_| {},
    )
    .unwrap();
    assert!(temp.partial().exists());
    drop(prepared);
    assert!(!temp.partial().exists());
}
