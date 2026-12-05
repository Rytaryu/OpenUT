use super::*;
pub(super) fn inventory() -> Vec<ArchiveEntry> {
    [
        "OpenUT-0.2.0/OpenUT.exe",
        "OpenUT-0.2.0/VERSION.txt",
        "OpenUT-0.2.0/openut/driver.vrdrivermanifest",
    ]
    .into_iter()
    .map(|name| ArchiveEntry {
        name: name.into(),
        size: 10,
        kind: EntryKind::File,
        enclosed: true,
    })
    .collect()
}

#[test]
fn every_busy_operation_blocks_before_download_and_cancelling_has_its_own_reason() {
    for (context, reason) in [
        (
            InstallContext {
                steamvr_running: true,
                ..InstallContext::default()
            },
            BlockReason::SteamVr,
        ),
        (
            InstallContext {
                pairing_open: true,
                ..InstallContext::default()
            },
            BlockReason::Pairing,
        ),
        (
            InstallContext {
                setup_active: true,
                ..InstallContext::default()
            },
            BlockReason::Setup,
        ),
        (
            InstallContext {
                power_active: true,
                ..InstallContext::default()
            },
            BlockReason::Power,
        ),
        (
            InstallContext {
                updating: true,
                ..InstallContext::default()
            },
            BlockReason::Updating,
        ),
        (
            InstallContext {
                updating: true,
                cancelling: true,
                ..InstallContext::default()
            },
            BlockReason::Cancelling,
        ),
    ] {
        assert_eq!(may_install(context), Err(reason));
    }
    assert_eq!(may_install(InstallContext::default()), Ok(()));
}

#[test]
fn both_sha256_sources_must_match_and_hexadecimal_case_is_ignored() {
    let actual = [0xab; 32];
    let checksum = format!("{}  test.zip\n", "AB".repeat(32));
    assert_eq!(verify_checksum(actual, actual, checksum.as_bytes()), Ok(()));
    assert_eq!(
        verify_checksum([0; 32], actual, checksum.as_bytes()),
        Err(InstallFailure::InvalidFile)
    );
    assert_eq!(
        verify_checksum(actual, [0; 32], checksum.as_bytes()),
        Err(InstallFailure::InvalidFile)
    );
    for malformed in [
        b"short".as_slice(),
        b"xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx",
    ] {
        assert_eq!(
            verify_checksum(actual, actual, malformed),
            Err(InstallFailure::InvalidFile)
        );
    }
}

#[test]
fn archive_inventory_rejects_each_escape_alias_type_and_size_violation_before_extraction() {
    assert_eq!(validate_inventory("0.2.0", &inventory()).unwrap().len(), 3);
    for name in [
        "../outside",
        "/OpenUT-0.2.0/OpenUT.exe",
        "OpenUT-0.2.0/../outside",
        "OpenUT-0.2.0/C:stream",
        "Other/OpenUT.exe",
        "OpenUT-0.2.0/CON",
        "OpenUT-0.2.0/file.",
        "OpenUT-0.2.0\\outside",
    ] {
        let mut entries = inventory();
        entries.push(ArchiveEntry {
            name: name.into(),
            size: 1,
            kind: EntryKind::File,
            enclosed: true,
        });
        assert!(validate_inventory("0.2.0", &entries).is_err(), "{name}");
    }
    let mut duplicate = inventory();
    duplicate.push(ArchiveEntry {
        name: "OpenUT-0.2.0/openut.EXE".into(),
        size: 1,
        kind: EntryKind::File,
        enclosed: true,
    });
    assert!(validate_inventory("0.2.0", &duplicate).is_err());
    let mut nested = inventory();
    nested.push(ArchiveEntry {
        name: "OpenUT-0.2.0/OpenUT.exe/child".into(),
        size: 1,
        kind: EntryKind::File,
        enclosed: true,
    });
    assert!(validate_inventory("0.2.0", &nested).is_err());
    let mut symbolic = inventory();
    symbolic[0].kind = EntryKind::Symlink;
    assert!(validate_inventory("0.2.0", &symbolic).is_err());
    let mut not_enclosed = inventory();
    not_enclosed[0].enclosed = false;
    assert!(validate_inventory("0.2.0", &not_enclosed).is_err());
    let mut too_large = inventory();
    too_large[0].size = EXPANDED_LIMIT;
    assert!(validate_inventory("0.2.0", &too_large).is_err());
    let too_many = vec![inventory()[0].clone(); ENTRY_LIMIT + 1];
    assert!(validate_inventory("0.2.0", &too_many).is_err());
    for missing in 0..3 {
        let mut entries = inventory();
        entries.remove(missing);
        assert!(validate_inventory("0.2.0", &entries).is_err());
    }
}

#[test]
fn extracted_version_and_manifest_are_checked_without_running_the_executable() {
    assert_eq!(
        verify_version_file(
            "0.2.0",
            "OpenUT 0.2.0\ncommit xyz\n種類 リリース\nfeatures\n".as_bytes()
        ),
        Ok(())
    );
    assert!(
        verify_version_file(
            "0.2.0",
            "OpenUT 0.1.0\ncommit xyz\n種類 リリース\n".as_bytes()
        )
        .is_err()
    );
    assert!(
        verify_version_file(
            "0.2.0",
            "OpenUT 0.2.0\ncommit xyz\n種類 開発版\n".as_bytes()
        )
        .is_err()
    );
    assert!(verify_version_file("0.2.0", b"\xff").is_err());
    assert_eq!(verify_manifest(br#"{"name":"openut"}"#), Ok(()));
    assert!(verify_manifest(br#"{"name":"other"}"#).is_err());
}

#[test]
fn side_by_side_paths_refuse_reuse_and_keep_the_current_directory() {
    let paths = install_paths(Path::new("/apps/old/OpenUT.exe"), "0.2.0").unwrap();
    assert_eq!(paths.destination, Path::new("/apps/OpenUT-0.2.0"));
    assert_eq!(paths.partial, Path::new("/apps/OpenUT-0.2.0.partial"));
    assert_eq!(
        paths.extracted_root,
        Path::new("/apps/OpenUT-0.2.0.partial/OpenUT-0.2.0")
    );
    let direct = install_paths(Path::new("/OpenUT.exe"), "0.2.0").unwrap();
    assert_eq!(direct.destination, Path::new("/OpenUT-0.2.0"));
    assert!(refuse_existing(true).is_err());
}

#[test]
fn sha256_matches_nist_examples_and_the_empty_message() {
    for (bytes, expected) in [
        (
            b"".as_slice(),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
        ),
        (
            b"abc".as_slice(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
        ),
        (
            b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq".as_slice(),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1",
        ),
    ] {
        let mut hash = ArchiveHash::default();
        hash.add(bytes);
        assert_eq!(hash.finish(), parse_digest(expected).unwrap());
    }
}

#[test]
fn streaming_sha256_is_identical_for_every_chunk_size_including_block_boundaries() {
    let bytes: Vec<_> = (0..=255).cycle().take(10_000).collect();
    let mut complete = ArchiveHash::default();
    complete.add(&bytes);
    let expected = complete.finish();
    for size in [1, 2, 3, 55, 56, 63, 64, 65, 127, 128, 511, 4096, 10_000] {
        let mut hash = ArchiveHash::default();
        hash.add(b"");
        for chunk in bytes.chunks(size) {
            hash.add(chunk);
        }
        assert_eq!(hash.finish(), expected, "chunk size {size}");
    }
}
