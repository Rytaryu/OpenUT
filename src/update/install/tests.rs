use super::*;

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
    let checksum = format!("{}  test-setup.exe\n", "AB".repeat(32));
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

#[test]
fn provenance_failures_have_only_the_designated_fixed_log_line() {
    for (reason, category) in [
        (ProvenanceFailure::DifferentFile, "ファイルが違う"),
        (ProvenanceFailure::DifferentSource, "作成元が違う"),
        (ProvenanceFailure::Signature, "署名が合わない"),
        (ProvenanceFailure::UnreadableBundle, "証明を読めない"),
        (ProvenanceFailure::NotInTrustedRoot, "信頼の根にない"),
        (ProvenanceFailure::Component, "検証の部品"),
        (ProvenanceFailure::Clock, "PC の時計"),
    ] {
        let failure = InstallFailure::Provenance(reason);
        assert_eq!(failure.log_category(), category);
        assert_eq!(
            failure.log_line(),
            format!("更新　来歴の証明を確認できませんでした　{category}")
        );
        assert_eq!(failure.log_line().lines().count(), 1);
    }
    assert_eq!(
        InstallFailure::InvalidFile.log_line(),
        "更新　失敗　ファイルが正しくない"
    );
}
