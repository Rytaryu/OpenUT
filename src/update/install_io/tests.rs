use std::collections::VecDeque;
use std::io::{self, Cursor};
use std::sync::atomic::AtomicU64;

use super::*;
use crate::update::install::BlockReason;

static NEXT: AtomicU64 = AtomicU64::new(0);
struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "openut-update-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
    fn cache(&self) -> PathBuf {
        self.0.join("updates")
    }
    fn setup(&self) -> PathBuf {
        self.cache().join("OpenUT-0.2.0-windows-x64-setup.exe")
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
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
        assert!(policy.https_only);
        assert_eq!(policy.max_redirects, 10);
        assert_eq!(policy.connect_timeout, Duration::from_secs(10));
        assert_eq!(policy.response_timeout, Duration::from_secs(30));
        assert_eq!(policy.body_timeout, Duration::from_secs(1800));
        assert_eq!(policy.per_read_timeout, Duration::from_secs(30));
        assert!(
            asset
                .url
                .starts_with("https://github.com/Rytaryu/OpenUT/releases/download/v")
        );
        Ok(Box::new(Cursor::new(self.replies.pop_front().unwrap())))
    }
}

fn inputs(bytes: Vec<u8>) -> (InstallAssets, Fake) {
    let mut hash = ArchiveHash::default();
    hash.add(&bytes);
    let digest = hash.finish();
    let hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    let name = "OpenUT-0.2.0-windows-x64-setup.exe";
    let checksum = format!("{hex}  {name}\n").into_bytes();
    let asset = |name: &str, size| DownloadAsset {
        name: name.into(),
        size,
        url: format!("https://github.com/Rytaryu/OpenUT/releases/download/v0.2.0/{name}"),
    };
    let assets = InstallAssets {
        installer: asset(name, bytes.len() as u64),
        checksum: asset(&format!("{name}.sha256"), checksum.len() as u64),
        provenance: asset(&format!("{name}.sigstore.json"), 15),
        digest,
    };
    (
        assets,
        Fake {
            replies: VecDeque::from([bytes, checksum, b"synthetic proof".to_vec()]),
            calls: 0,
        },
    )
}

// Existing IO tests use synthetic installer bytes; only the verifier result is replaced.
fn prepare_synthetic(
    version: &str,
    assets: &InstallAssets,
    directory: &Path,
    transport: &mut impl DownloadTransport,
    cancel: &AtomicBool,
    emit: impl FnMut(DownloadEvent),
) -> Result<PreparedUpdate, InstallFailure> {
    prepare_with_verifier(
        version,
        assets,
        directory,
        transport,
        cancel,
        emit,
        |_, _, _, _| Ok(()),
    )
}

fn prepared(temp: &Temp) -> PreparedUpdate {
    let (assets, mut fake) = inputs(b"synthetic installer bytes".to_vec());
    prepare_synthetic(
        "0.2.0",
        &assets,
        &temp.cache(),
        &mut fake,
        &AtomicBool::new(false),
        |_| {},
    )
    .unwrap()
}

#[test]
fn verifies_exact_downloaded_bytes_and_commits_the_setup_in_updates() {
    let temp = Temp::new();
    let old = temp.0.join("old/OpenUT.exe");
    fs::create_dir_all(old.parent().unwrap()).unwrap();
    fs::write(&old, b"unchanged").unwrap();
    let bytes: Vec<_> = (0..=255).cycle().take(150_000).collect();
    let (assets, mut fake) = inputs(bytes.clone());
    let mut progress = Vec::new();
    let update = prepare_synthetic(
        "0.2.0",
        &assets,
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
    assert_eq!(fake.calls, 3);
    assert_eq!(
        progress.last(),
        Some(&(assets.installer.size, assets.installer.size))
    );
    assert_eq!(update.installer(), temp.setup());
    assert_eq!(update.version(), "0.2.0");
    assert_eq!(fs::read(temp.setup()).unwrap(), bytes);
    assert!(!temp.0.join("OpenUT-0.2.0").exists());
    assert!(!temp.0.join("OpenUT-0.2.0.partial").exists());
    assert_eq!(fs::read_dir(temp.cache()).unwrap().count(), 2);
    let ready = update.commit(InstallContext::default()).unwrap();
    assert_eq!(ready.installer, temp.setup());
    assert_eq!(ready.version, "0.2.0");
    assert_eq!(fs::read(old).unwrap(), b"unchanged");
}

#[test]
fn a_fresh_block_at_commit_and_an_abandoned_result_delete_the_verified_setup() {
    for commit in [false, true] {
        let temp = Temp::new();
        let update = prepared(&temp);
        assert!(temp.setup().is_file());
        if commit {
            assert!(matches!(
                update.commit(InstallContext {
                    steamvr_running: true,
                    ..InstallContext::default()
                }),
                Err(InstallFailure::Blocked(BlockReason::SteamVr))
            ));
        } else {
            drop(update);
        }
        assert!(fs::read_dir(temp.cache()).unwrap().next().is_none());
    }
}

#[test]
fn declared_lengths_and_both_hash_sources_are_required_and_failures_remove_downloads() {
    for kind in 0..8 {
        let temp = Temp::new();
        let (mut assets, mut fake) = inputs(vec![42; 100]);
        match kind {
            0 => assets.installer.size += 1,
            1 => assets.installer.size -= 1,
            2 => assets.digest = [0; 32],
            3 => fake.replies[1][0] = b'x',
            4 => assets.checksum.size += 1,
            5 => assets.checksum.size -= 1,
            6 => {
                fake.replies[1][0] = if fake.replies[1][0] == b'a' {
                    b'b'
                } else {
                    b'a'
                }
            }
            7 => fake.replies[0][0] ^= 1,
            _ => unreachable!(),
        }
        assert!(
            prepare_synthetic(
                "0.2.0",
                &assets,
                &temp.cache(),
                &mut fake,
                &AtomicBool::new(false),
                |_| {}
            )
            .is_err(),
            "case {kind}"
        );
        assert!(fs::read_dir(temp.cache()).unwrap().next().is_none());
    }
}

#[test]
fn invalid_asset_metadata_and_version_are_rejected_before_io() {
    for kind in 0..12 {
        let temp = Temp::new();
        let (mut assets, mut fake) = inputs(vec![1]);
        let version = match kind {
            10 => "../0.2.0",
            11 => "0.2.0+meta",
            _ => "0.2.0",
        };
        match kind {
            0 => assets.installer.name = "wrong.exe".into(),
            1 => assets.installer.name = "../outside".into(),
            2 => assets.installer.url = "https://example.invalid/setup.exe".into(),
            3 => assets.checksum.name = "wrong.sha256".into(),
            4 => assets.checksum.url = "http://github.com/other".into(),
            5 => assets.installer.size = 0,
            6 => assets.installer.size = INSTALLER_LIMIT + 1,
            7 => assets.checksum.size = 0,
            8 => assets.checksum.size = CHECKSUM_LIMIT + 1,
            9 => assets.installer.url.push_str("?extra=1"),
            _ => {}
        }
        assert!(
            matches!(
                prepare_synthetic(
                    version,
                    &assets,
                    &temp.cache(),
                    &mut fake,
                    &AtomicBool::new(false),
                    |_| {}
                ),
                Err(InstallFailure::InvalidFile)
            ),
            "case {kind}"
        );
        assert_eq!(fake.calls, 0);
        assert!(!temp.cache().exists());
    }
}

#[test]
fn cancellation_is_checked_before_reads_verification_and_finalization() {
    for when in 0..3 {
        let temp = Temp::new();
        let (assets, mut fake) = inputs(vec![2; 150_000]);
        let cancel = AtomicBool::new(when == 0);
        let result = prepare_synthetic(
            "0.2.0",
            &assets,
            &temp.cache(),
            &mut fake,
            &cancel,
            |event| {
                if (when == 1 && matches!(event, DownloadEvent::Progress { .. }))
                    || (when == 2 && matches!(event, DownloadEvent::Preparing))
                {
                    cancel.store(true, Ordering::Release);
                }
            },
        );
        assert!(matches!(result, Err(InstallFailure::Cancelled)));
        assert_eq!(fake.calls, [0, 1, 3][when]);
        if temp.cache().exists() {
            assert!(fs::read_dir(temp.cache()).unwrap().next().is_none());
        }
    }
}

#[test]
fn a_read_timeout_keeps_private_errors_out_of_the_failure_and_removes_partial_files() {
    struct Broken;
    impl Read for Broken {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "synthetic private path",
            ))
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
    let (assets, _) = inputs(vec![1]);
    let failure = prepare_synthetic(
        "0.2.0",
        &assets,
        &temp.cache(),
        &mut BrokenTransport,
        &AtomicBool::new(false),
        |_| {},
    )
    .err()
    .unwrap();
    assert_eq!(failure, InstallFailure::Download);
    assert!(!failure.log_category().contains("private"));
    assert!(fs::read_dir(temp.cache()).unwrap().next().is_none());
}

#[test]
fn cleanup_matches_complete_versioned_names_and_startup_retains_setup_logs() {
    let temp = Temp::new();
    fs::create_dir(temp.cache()).unwrap();
    let setup = "OpenUT-0.2.0-windows-x64-setup.exe";
    for name in [
        setup.to_owned(),
        format!("{setup}.sha256"),
        format!("{setup}.partial"),
        format!("{setup}.sha256.partial"),
        format!("{setup}.sigstore.json"),
        format!("{setup}.sigstore.json.partial"),
    ] {
        fs::write(temp.cache().join(&name), b"discard").unwrap();
    }
    let retained = [
        "setup-0.2.0.log",
        "setup-not-a-version.log",
        "OpenUT-garbage-windows-x64-setup.exe",
        "OpenUT-0.2.0+meta-windows-x64-setup.exe",
        "OpenUT-0.2.0-windows-x64-setup.exe.bak",
        "notes.partial",
        "unrelated.sigstore.json",
        "OpenUT-0.2.0-windows-x64-setup.exe.sigstore.json.bak",
        "OpenUT-0.2.0-windows-x64-setup.exe.sigstore.json.sha256",
        "keep.txt",
    ];
    for name in retained {
        fs::write(temp.cache().join(name), b"keep").unwrap();
    }
    let nested = temp.cache().join("nested");
    fs::create_dir(&nested).unwrap();
    fs::write(nested.join(setup), b"nested keep").unwrap();
    cleanup_after_update(&temp.cache());
    for suffix in [
        "",
        ".sha256",
        ".partial",
        ".sha256.partial",
        ".sigstore.json",
        ".sigstore.json.partial",
    ] {
        assert!(!temp.cache().join(format!("{setup}{suffix}")).exists());
    }
    for name in retained {
        assert_eq!(fs::read(temp.cache().join(name)).unwrap(), b"keep");
    }
    assert_eq!(fs::read(nested.join(setup)).unwrap(), b"nested keep");
    clean_download_cache(&temp.cache(), true);
    assert!(!temp.cache().join("setup-0.2.0.log").exists());
    for name in &retained[1..] {
        assert!(temp.cache().join(name).is_file());
    }
}

#[test]
fn failed_cleanup_of_a_directory_does_not_stop_later_cleanup_or_fresh_download() {
    let temp = Temp::new();
    fs::create_dir_all(
        temp.cache()
            .join("OpenUT-0.1.0-windows-x64-setup.exe.partial"),
    )
    .unwrap();
    fs::write(
        temp.cache()
            .join("OpenUT-0.1.0-windows-x64-setup.exe.partial/keep"),
        b"keep",
    )
    .unwrap();
    fs::write(temp.cache().join("setup-0.1.0.log"), b"discard").unwrap();
    let update = prepared(&temp);
    assert!(!temp.cache().join("setup-0.1.0.log").exists());
    assert_eq!(
        fs::read(
            temp.cache()
                .join("OpenUT-0.1.0-windows-x64-setup.exe.partial/keep")
        )
        .unwrap(),
        b"keep"
    );
    drop(update);
    cleanup_after_update(&temp.0.join("missing"));
    cleanup_after_update(&temp.cache().join("setup-0.1.0.log"));
}

#[test]
fn same_name_leftovers_are_replaced_but_an_unwritable_partial_is_never_reused() {
    let temp = Temp::new();
    fs::create_dir(temp.cache()).unwrap();
    fs::write(temp.setup(), b"stale setup").unwrap();
    let update = prepared(&temp);
    assert_eq!(
        fs::read(temp.setup()).unwrap(),
        b"synthetic installer bytes"
    );
    drop(update);
    let partial = temp
        .cache()
        .join("OpenUT-0.2.0-windows-x64-setup.exe.partial");
    fs::create_dir(&partial).unwrap();
    fs::write(partial.join("keep"), b"keep").unwrap();
    let (assets, mut fake) = inputs(vec![3]);
    assert!(matches!(
        prepare_synthetic(
            "0.2.0",
            &assets,
            &temp.cache(),
            &mut fake,
            &AtomicBool::new(false),
            |_| {}
        ),
        Err(InstallFailure::CannotPlace)
    ));
    assert_eq!(fs::read(partial.join("keep")).unwrap(), b"keep");
    assert!(!temp.setup().exists());
}

#[cfg(unix)]
#[test]
fn cleanup_unlinks_known_file_and_directory_symlinks_without_touching_targets() {
    let temp = Temp::new();
    let outside = temp.0.join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("keep"), b"keep").unwrap();
    fs::create_dir(temp.cache()).unwrap();
    std::os::unix::fs::symlink(outside.join("keep"), temp.setup()).unwrap();
    std::os::unix::fs::symlink(
        &outside,
        temp.cache()
            .join("OpenUT-0.1.0-windows-x64-setup.exe.partial"),
    )
    .unwrap();
    cleanup_after_update(&temp.cache());
    assert!(!temp.setup().exists());
    assert!(fs::read_dir(temp.cache()).unwrap().next().is_none());
    assert_eq!(fs::read(outside.join("keep")).unwrap(), b"keep");
    fs::remove_dir(temp.cache()).unwrap();
    std::os::unix::fs::symlink(&outside, temp.cache()).unwrap();
    cleanup_after_update(&temp.cache());
    let (assets, mut fake) = inputs(vec![1]);
    assert!(matches!(
        prepare_synthetic(
            "0.2.0",
            &assets,
            &temp.cache(),
            &mut fake,
            &AtomicBool::new(false),
            |_| {}
        ),
        Err(InstallFailure::CannotPlace)
    ));
    assert_eq!(fake.calls, 0);
    assert_eq!(fs::read(outside.join("keep")).unwrap(), b"keep");
}

#[test]
fn verifier_receives_embedded_root_exact_proof_computed_digest_and_target_version() {
    let temp = Temp::new();
    let bytes = b"synthetic installer bytes".to_vec();
    let (assets, mut fake) = inputs(bytes.clone());
    let mut hash = ArchiveHash::default();
    hash.add(&bytes);
    let expected = hash.finish();
    let mut events = Vec::new();
    let prepared = prepare_with_verifier(
        "0.2.0",
        &assets,
        &temp.cache(),
        &mut fake,
        &AtomicBool::new(false),
        |event| events.push(event),
        |root, proof, actual, version| {
            assert_eq!(root, TRUSTED_ROOT);
            assert_eq!(proof, b"synthetic proof");
            assert_eq!(actual, expected);
            assert_eq!(version, "0.2.0");
            assert!(!temp.setup().exists());
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(fake.calls, 3);
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event, DownloadEvent::ProvenanceVerified))
            .count(),
        1
    );
    assert!(matches!(events.last(), Some(DownloadEvent::Preparing)));
    assert_eq!(fs::read_dir(temp.cache()).unwrap().count(), 2);
    assert!(!temp.cache().join(&assets.provenance.name).exists());
    assert!(
        !temp
            .cache()
            .join(format!("{}.partial", assets.provenance.name))
            .exists()
    );
    drop(prepared);
    assert!(fs::read_dir(temp.cache()).unwrap().next().is_none());
}

const REASONS: [ProvenanceFailure; 7] = [
    ProvenanceFailure::DifferentFile,
    ProvenanceFailure::DifferentSource,
    ProvenanceFailure::Signature,
    ProvenanceFailure::UnreadableBundle,
    ProvenanceFailure::NotInTrustedRoot,
    ProvenanceFailure::Component,
    ProvenanceFailure::Clock,
];

#[test]
fn every_provenance_failure_cleans_all_files_without_preparing_or_handoff() {
    for reason in REASONS {
        let temp = Temp::new();
        let (assets, mut fake) = inputs(vec![1]);
        let mut events = Vec::new();
        let result = prepare_with_verifier(
            "0.2.0",
            &assets,
            &temp.cache(),
            &mut fake,
            &AtomicBool::new(false),
            |event| events.push(event),
            |_, _, _, _| Err(reason),
        );
        assert!(matches!(result, Err(InstallFailure::Provenance(found)) if found == reason));
        assert!(!events.iter().any(|event| matches!(
            event,
            DownloadEvent::Preparing | DownloadEvent::ProvenanceVerified | DownloadEvent::Ready(_)
        )));
        assert!(fs::read_dir(temp.cache()).unwrap().next().is_none());
    }
}

fn terminal(handle: &DownloadHandle) -> DownloadEvent {
    loop {
        let event = handle.events.recv_timeout(Duration::from_secs(10)).unwrap();
        if matches!(event, DownloadEvent::Ready(_) | DownloadEvent::Failed(_)) {
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            while !handle.is_finished() {
                assert!(std::time::Instant::now() < deadline);
                std::thread::yield_now();
            }
            return event;
        }
    }
}

#[test]
fn verifier_panic_finishes_the_worker_cleans_downloads_and_allows_retry() {
    let temp = Temp::new();
    let (assets, fake) = inputs(vec![3]);
    let failed =
        start_download_with_verifier("0.2.0".into(), assets, temp.cache(), fake, |_, _, _, _| {
            panic!("synthetic verifier panic")
        });
    assert!(matches!(
        terminal(&failed),
        DownloadEvent::Failed(InstallFailure::Provenance(ProvenanceFailure::Component))
    ));
    assert!(fs::read_dir(temp.cache()).unwrap().next().is_none());
    let (assets, fake) = inputs(vec![3]);
    let retry =
        start_download_with_verifier("0.2.0".into(), assets, temp.cache(), fake, |_, _, _, _| {
            Ok(())
        });
    let DownloadEvent::Ready(prepared) = terminal(&retry) else {
        panic!("retry did not finish")
    };
    drop(prepared);
    assert!(fs::read_dir(temp.cache()).unwrap().next().is_none());
}

#[test]
fn cancellation_during_verification_removes_downloads_and_never_prepares() {
    let temp = Temp::new();
    let (assets, mut fake) = inputs(vec![2]);
    let cancel = AtomicBool::new(false);
    let mut events = Vec::new();
    let result = prepare_with_verifier(
        "0.2.0",
        &assets,
        &temp.cache(),
        &mut fake,
        &cancel,
        |event| events.push(event),
        |_, _, _, _| {
            cancel.store(true, Ordering::Release);
            Ok(())
        },
    );
    assert!(matches!(result, Err(InstallFailure::Cancelled)));
    assert!(
        events
            .iter()
            .all(|event| matches!(event, DownloadEvent::Progress { .. }))
    );
    assert!(fs::read_dir(temp.cache()).unwrap().next().is_none());
}

#[test]
fn missing_or_invalid_proof_asset_is_rejected_before_network_and_filesystem_io() {
    for kind in 0..5 {
        let temp = Temp::new();
        let (mut assets, mut fake) = inputs(vec![1]);
        match kind {
            0 => assets.provenance.name = "../proof.sigstore.json".into(),
            1 => assets.provenance.url = "https://example.invalid/proof".into(),
            2 => assets.provenance.size = 0,
            3 => assets.provenance.size = BUNDLE_LIMIT + 1,
            4 => assets.provenance.url.push_str("?extra=1"),
            _ => unreachable!(),
        }
        assert!(matches!(
            prepare_with(
                "0.2.0",
                &assets,
                &temp.cache(),
                &mut fake,
                &AtomicBool::new(false),
                |_| {}
            ),
            Err(InstallFailure::InvalidFile)
        ));
        assert_eq!(fake.calls, 0);
        assert!(!temp.cache().exists());
    }
}

#[test]
fn proof_read_lengths_are_bounded_and_failed_reads_clean_the_installer_too() {
    for difference in [-1_i64, 1] {
        let temp = Temp::new();
        let (mut assets, mut fake) = inputs(vec![1]);
        assets.provenance.size = (assets.provenance.size as i64 + difference) as u64;
        assert!(matches!(
            prepare_with(
                "0.2.0",
                &assets,
                &temp.cache(),
                &mut fake,
                &AtomicBool::new(false),
                |_| {}
            ),
            Err(InstallFailure::Download)
        ));
        assert_eq!(fake.calls, 3);
        assert!(fs::read_dir(temp.cache()).unwrap().next().is_none());
    }
}

#[test]
fn published_proof_does_not_accept_a_different_installer_with_matching_metadata_and_checksum() {
    let temp = Temp::new();
    let (mut assets, mut fake) = inputs(b"synthetic installer bytes".to_vec());
    let bundle = include_bytes!("../provenance/testdata/v0.1.6.sigstore.json");
    for asset in [
        &mut assets.installer,
        &mut assets.checksum,
        &mut assets.provenance,
    ] {
        asset.name = asset.name.replace("0.2.0", "0.1.6");
        asset.url = asset.url.replace("0.2.0", "0.1.6");
    }
    assets.provenance.size = bundle.len() as u64;
    fake.replies[2] = bundle.to_vec();
    let mut events = Vec::new();
    let result = prepare_with(
        "0.1.6",
        &assets,
        &temp.cache(),
        &mut fake,
        &AtomicBool::new(false),
        |event| events.push(event),
    );
    assert!(matches!(
        result,
        Err(InstallFailure::Provenance(ProvenanceFailure::DifferentFile))
    ));
    assert!(
        events
            .iter()
            .all(|event| matches!(event, DownloadEvent::Progress { .. }))
    );
    assert!(fs::read_dir(temp.cache()).unwrap().next().is_none());
}

#[test]
fn cancelling_while_reading_the_proof_never_calls_the_verifier() {
    struct CancelReader(Arc<AtomicBool>);
    impl Read for CancelReader {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            self.0.store(true, Ordering::Release);
            buffer[0] = b'x';
            Ok(1)
        }
    }
    struct CancelProof {
        fake: Fake,
        cancel: Arc<AtomicBool>,
    }
    impl DownloadTransport for CancelProof {
        fn open(
            &mut self,
            asset: &DownloadAsset,
            policy: DownloadPolicy,
        ) -> Result<Box<dyn Read + Send>, InstallFailure> {
            if asset.name.ends_with(".sigstore.json") {
                return Ok(Box::new(CancelReader(Arc::clone(&self.cancel))));
            }
            self.fake.open(asset, policy)
        }
    }
    let temp = Temp::new();
    let (assets, fake) = inputs(vec![1]);
    let cancel = Arc::new(AtomicBool::new(false));
    let mut transport = CancelProof {
        fake,
        cancel: Arc::clone(&cancel),
    };
    let result = prepare_with_verifier(
        "0.2.0",
        &assets,
        &temp.cache(),
        &mut transport,
        &cancel,
        |_| {},
        |_, _, _, _| panic!("verifier must not run after cancellation"),
    );
    assert!(matches!(result, Err(InstallFailure::Cancelled)));
    assert!(fs::read_dir(temp.cache()).unwrap().next().is_none());
}
