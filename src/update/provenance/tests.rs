//! The published attestations are public; no installer is stored (release.md 16.9).
//! `README.md` next to the trusted root lists where each file came from.

use serde_json::{Value, json};
use sigstore_verify::TimestampError;
use sigstore_verify::trust_root::SIGSTORE_STAGING_TRUSTED_ROOT;

use super::*;
use crate::update::parse_digest;

const V0_1_0: &str = include_str!("testdata/v0.1.0.sigstore.json");
const V0_1_0_SHA256: &str = "2c3b77c31cb49fb607b6b94e02dbf8205c1cc04948720f51ef94769956489ea2";
const V0_1_6: &str = include_str!("testdata/v0.1.6.sigstore.json");
const V0_1_6_SHA256: &str = "9ee5a901d173cd36307832a16833f05cd6651c944f0e0283dd40e670253e2cf1";
const GITHUB_RELEASE: &str = include_str!("testdata/v0.1.6-github-release.sigstore.json");
const REKOR_V2: &str = include_str!("testdata/rekor-v2-staging.sigstore.json");
const REKOR_V2_SHA256: &str = "a0cfc71271d6e278e57cd332ff957c3f7043fdda354c4cbb190a30d56efa01bf";
const SIGNATURES: &str = include_str!("testdata/signatures.json");

const ENTRY: &str = "/verificationMaterial/tlogEntries/0";
const CERTIFICATE: &str = "/verificationMaterial/certificate/rawBytes";
const SIGNATURE: &str = "/dsseEnvelope/signatures/0/sig";

type Check = Result<(), ProvenanceFailure>;

fn digest_of(text: &str) -> [u8; 32] {
    parse_digest(text).unwrap()
}

fn check(root: &str, bundle: &[u8]) -> Check {
    verify(root, bundle, digest_of(V0_1_6_SHA256), "0.1.6")
}

fn at<'a>(value: &'a mut Value, pointer: &str) -> &'a mut Value {
    value
        .pointer_mut(pointer)
        .unwrap_or_else(|| panic!("no {pointer}"))
}

/// The v0.1.6 bundle after `edit`, checked against the embedded root.
fn edited(edit: impl FnOnce(&mut Value)) -> Check {
    let mut bundle: Value = serde_json::from_str(V0_1_6).unwrap();
    edit(&mut bundle);
    check(TRUSTED_ROOT, bundle.to_string().as_bytes())
}

/// The unchanged v0.1.6 bundle, checked against the embedded root after `edit`.
fn with_root(edit: impl FnOnce(&mut Value)) -> Check {
    let mut root: Value = serde_json::from_str(TRUSTED_ROOT).unwrap();
    edit(&mut root);
    check(&root.to_string(), V0_1_6.as_bytes())
}

/// Drop the entries of `list` that match, and require that something was dropped.
fn remove(root: &mut Value, list: &str, matches: impl Fn(&Value) -> bool) {
    let entries = root[list].as_array_mut().unwrap();
    let before = entries.len();
    entries.retain(|entry| !matches(entry));
    assert!(entries.len() < before, "nothing removed from {list}");
}

/// Replace the middle character, keeping the kind of character (and so the encoding).
fn change_middle(value: &mut Value) {
    let text = value.as_str().unwrap();
    let middle = text.len() / 2;
    let replacement = match text.as_bytes()[middle] {
        b'0'..=b'8' => (text.as_bytes()[middle] + 1) as char,
        b'9' => '0',
        b'A' => 'B',
        _ => 'A',
    };
    let changed = format!("{}{replacement}{}", &text[..middle], &text[middle + 1..]);
    assert_ne!(changed, text);
    *value = Value::String(changed);
}

#[test]
fn published_installers_are_confirmed_with_the_embedded_root() {
    for (bundle, sha256, version) in [
        (V0_1_6, V0_1_6_SHA256, "0.1.6"),
        (V0_1_0, V0_1_0_SHA256, "0.1.0"),
    ] {
        assert_eq!(
            verify(TRUSTED_ROOT, bundle.as_bytes(), digest_of(sha256), version),
            Ok(()),
            "{version}"
        );
    }
}

#[test]
fn another_file_or_another_version_is_rejected() {
    assert_eq!(
        verify(
            TRUSTED_ROOT,
            V0_1_6.as_bytes(),
            digest_of(V0_1_0_SHA256),
            "0.1.6"
        ),
        Err(ProvenanceFailure::DifferentFile)
    );
    // An old installer with its own valid attestation, offered as the new version.
    for version in ["0.1.6", "0.1.0-beta.1", "0.1", "", "0.1.0\n"] {
        assert_eq!(
            verify(
                TRUSTED_ROOT,
                V0_1_0.as_bytes(),
                digest_of(V0_1_0_SHA256),
                version
            ),
            Err(ProvenanceFailure::DifferentSource),
            "{version:?}"
        );
    }
}

#[test]
fn one_changed_character_in_signed_evidence_is_a_signature_failure() {
    for pointer in [
        SIGNATURE.to_owned(),
        CERTIFICATE.to_owned(),
        format!("{ENTRY}/inclusionPromise/signedEntryTimestamp"),
        format!("{ENTRY}/inclusionProof/hashes/8"),
        format!("{ENTRY}/integratedTime"),
    ] {
        assert_eq!(
            edited(|bundle| change_middle(at(bundle, &pointer))),
            Err(ProvenanceFailure::Signature),
            "{pointer}"
        );
    }
}

#[test]
fn evidence_from_another_release_is_a_signature_failure() {
    let mut other: Value = serde_json::from_str(V0_1_0).unwrap();
    for pointer in [ENTRY, CERTIFICATE, "/dsseEnvelope/payload"] {
        let replacement = at(&mut other, pointer).clone();
        assert_eq!(
            edited(|bundle| *at(bundle, pointer) = replacement),
            Err(ProvenanceFailure::Signature),
            "{pointer}"
        );
    }
}

#[test]
fn incomplete_or_foreign_bundles_are_unreadable() {
    assert_eq!(
        edited(|bundle| *at(bundle, "/verificationMaterial/tlogEntries") = json!([])),
        Err(ProvenanceFailure::UnreadableBundle)
    );
    let oversized = format!("{V0_1_6}{}", " ".repeat(BUNDLE_LIMIT as usize));
    for (name, bytes) in [
        ("empty object", b"{}".as_slice()),
        ("null", b"null"),
        ("empty", b""),
        ("not UTF-8", b"\xff\xfe{}"),
        ("truncated", &V0_1_6.as_bytes()[..V0_1_6.len() / 2]),
        ("GitHub's release attestation", GITHUB_RELEASE.as_bytes()),
        ("over the size limit", oversized.as_bytes()),
    ] {
        assert_eq!(
            check(TRUSTED_ROOT, bytes),
            Err(ProvenanceFailure::UnreadableBundle),
            "{name}"
        );
    }
}

#[test]
fn authorities_missing_from_the_root_are_reported_as_such() {
    assert_eq!(
        with_root(|root| remove(root, "tlogs", |log| {
            log["baseUrl"] == "https://rekor.sigstore.dev"
        })),
        Err(ProvenanceFailure::NotInTrustedRoot)
    );
    assert_eq!(
        with_root(|root| remove(root, "certificateAuthorities", |authority| {
            authority["validFor"].get("end").is_none()
        })),
        Err(ProvenanceFailure::NotInTrustedRoot)
    );
    assert_eq!(
        check(SIGSTORE_STAGING_TRUSTED_ROOT, V0_1_6.as_bytes()),
        Err(ProvenanceFailure::NotInTrustedRoot)
    );
}

#[test]
fn some_outdated_roots_look_like_a_signature_failure() {
    // Not proof of tampering: release.md 16.7 tells the reader of the log so.
    assert_eq!(
        with_root(|root| remove(root, "ctlogs", |log| {
            log["baseUrl"] == "https://ctfe.sigstore.dev/2022"
        })),
        Err(ProvenanceFailure::Signature)
    );
    let staging: Value = serde_json::from_str(SIGSTORE_STAGING_TRUSTED_ROOT).unwrap();
    assert_eq!(
        with_root(|root| {
            root["certificateAuthorities"] = staging["certificateAuthorities"].clone();
        }),
        Err(ProvenanceFailure::Signature)
    );
}

#[test]
fn unused_entries_of_the_root_do_not_matter() {
    assert_eq!(
        with_root(|root| {
            remove(root, "tlogs", |log| {
                log["baseUrl"] != "https://rekor.sigstore.dev"
            });
            for list in ["certificateAuthorities", "ctlogs"] {
                remove(root, list, |entry| {
                    let window = entry
                        .get("validFor")
                        .unwrap_or(&entry["publicKey"]["validFor"]);
                    window.get("end").is_some()
                });
            }
        }),
        Ok(())
    );
}

#[test]
fn an_unusable_root_is_a_component_failure_even_for_a_bad_bundle() {
    for root in ["", "not JSON", "[]"] {
        for bundle in [V0_1_6.as_bytes(), b"{}"] {
            assert_eq!(
                check(root, bundle),
                Err(ProvenanceFailure::Component),
                "{root:?}"
            );
        }
    }
}

#[test]
fn the_embedded_root_builds_a_verifier_and_has_the_log_that_releases_use() {
    let root = TrustedRoot::from_json(TRUSTED_ROOT).unwrap();
    let _ = install_default_provider(&RingProvider);
    assert!(Verifier::new(&root).is_ok());
    let root: Value = serde_json::from_str(TRUSTED_ROOT).unwrap();
    assert!(
        root["tlogs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|log| log["baseUrl"] == "https://rekor.sigstore.dev")
    );
}

#[test]
fn repository_owner_and_runner_are_each_required() {
    let claims = |edit: fn(&mut FulcioCiClaims)| {
        let mut claims = FulcioCiClaims::default();
        claims.source_repository_identifier = Some("1474563811".to_owned());
        claims.source_repository_owner_identifier = Some("53173674".to_owned());
        claims.runner_environment = Some("github-hosted".to_owned());
        edit(&mut claims);
        check_claims(&claims)
    };
    assert_eq!(claims(|_| {}), Ok(()));
    let edits: [fn(&mut FulcioCiClaims); 6] = [
        |claims| claims.source_repository_identifier = Some("1474563812".to_owned()),
        |claims| claims.source_repository_identifier = None,
        |claims| claims.source_repository_owner_identifier = Some("5317367".to_owned()),
        |claims| claims.source_repository_owner_identifier = None,
        |claims| claims.runner_environment = Some("self-hosted".to_owned()),
        |claims| claims.runner_environment = None,
    ];
    for edit in edits {
        assert_eq!(claims(edit), Err(ProvenanceFailure::DifferentSource));
    }
}

#[test]
fn error_kinds_map_to_the_documented_categories() {
    // Any timestamp will do; its type is not a direct dependency of ours.
    let time = verify_bundle(
        TRUSTED_ROOT,
        V0_1_6.as_bytes(),
        digest_of(V0_1_6_SHA256),
        &policy("0.1.6"),
    )
    .unwrap()
    .integrated_time()
    .unwrap();
    let log_id = Bundle::from_json(V0_1_6)
        .unwrap()
        .verification_material
        .tlog_entries[0]
        .log_id
        .key_id
        .clone();
    for (error, expected) in [
        (
            TransparencyLogError::IntegratedTimeInFuture { time, now: time }.into(),
            ProvenanceFailure::Clock,
        ),
        (
            TransparencyLogError::LogKeyNotValidAt {
                log_id: log_id.clone(),
                time,
            }
            .into(),
            ProvenanceFailure::NotInTrustedRoot,
        ),
        (
            TransparencyLogError::UnknownLog { log_id }.into(),
            ProvenanceFailure::NotInTrustedRoot,
        ),
        (
            CertificateError::NoValidAuthority { time }.into(),
            ProvenanceFailure::NotInTrustedRoot,
        ),
        (
            CertificateError::SctMissing.into(),
            ProvenanceFailure::Signature,
        ),
        (
            TransparencyLogError::MissingCheckpoint.into(),
            ProvenanceFailure::Signature,
        ),
        (
            TimestampError::OutsideAuthorityValidity { time }.into(),
            ProvenanceFailure::Signature,
        ),
        (
            Error::InvalidBundle(String::new()),
            ProvenanceFailure::UnreadableBundle,
        ),
        (
            Error::UnsupportedBundle(String::new()),
            ProvenanceFailure::UnreadableBundle,
        ),
        (
            Error::InvalidTrustRoot(String::new()),
            ProvenanceFailure::Component,
        ),
        (
            Error::UnsupportedArtifact(String::new()),
            ProvenanceFailure::Component,
        ),
    ] {
        assert_eq!(classify(&error), expected, "{error}");
    }
}

#[test]
fn a_panicking_check_is_a_component_failure() {
    assert_eq!(
        guarded(|| panic!("synthetic verifier panic")),
        Err(ProvenanceFailure::Component)
    );
    assert_eq!(guarded(|| Ok(())), Ok(()));
    assert_eq!(
        guarded(|| Err(ProvenanceFailure::Clock)),
        Err(ProvenanceFailure::Clock)
    );
}

#[test]
fn ring_verifies_exactly_the_five_supported_signature_schemes() {
    let vectors: Value = serde_json::from_str(SIGNATURES).unwrap();
    let message = vectors["message"].as_str().unwrap().as_bytes();
    let bytes = |value: &Value| -> Vec<u8> {
        let text = value.as_str().unwrap();
        (0..text.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&text[index..index + 2], 16).unwrap())
            .collect()
    };
    let supported = [
        SigningScheme::EcdsaP256Sha256,
        SigningScheme::EcdsaP256Sha384,
        SigningScheme::EcdsaP384Sha256,
        SigningScheme::EcdsaP384Sha384,
        SigningScheme::Ed25519,
    ];
    let vectors = vectors["signatures"].as_array().unwrap();
    assert_eq!(vectors.len(), supported.len());
    for (scheme, vector) in supported.into_iter().zip(vectors) {
        assert_eq!(vector["scheme"], format!("{scheme:?}"));
        let key = bytes(&vector["public_key"]);
        let mut signature = bytes(&vector["signature"]);
        let verify =
            |data: &[u8], signature: &[u8]| RingProvider.verify_raw(scheme, &key, data, signature);
        assert!(verify(message, &signature).is_ok(), "{scheme:?}");
        assert!(matches!(
            verify(b"another message", &signature),
            Err(crypto::Error::SignatureInvalid { .. })
        ));
        *signature.last_mut().unwrap() ^= 1;
        assert!(matches!(
            verify(message, &signature),
            Err(crypto::Error::SignatureInvalid { .. })
        ));
        assert!(matches!(
            RingProvider.verify_prehashed(scheme, &key, &[0; 32], &signature),
            Err(crypto::Error::UnsupportedAlgorithm(_))
        ));
    }
    for scheme in [
        SigningScheme::EcdsaP521Sha512,
        SigningScheme::Ed25519Ph,
        SigningScheme::RsaPkcs1Sha256,
    ] {
        assert!(matches!(
            RingProvider.verify_raw(scheme, &[], message, &[]),
            Err(crypto::Error::UnsupportedAlgorithm(_))
        ));
    }
}

#[test]
fn ring_hashes_match_known_digests() {
    // FIPS 180-2 test vectors for "abc", fed in two parts.
    for (algorithm, prefix, length) in [
        (HashAlgorithm::Sha2256, [0xba, 0x78, 0x16, 0xbf], 32),
        (HashAlgorithm::Sha2384, [0xcb, 0x00, 0x75, 0x3f], 48),
        (HashAlgorithm::Sha2512, [0xdd, 0xaf, 0x35, 0xa1], 64),
    ] {
        let mut context = RingProvider.hash(algorithm).unwrap();
        context.update(b"a");
        context.update(b"bc");
        let digest = context.finalize();
        assert_eq!((&digest[..4], digest.len()), (prefix.as_slice(), length));
    }
}

#[test]
fn rekor_v2_attestations_verify_with_a_timestamp_authority() {
    // Signed by a GitHub Actions workflow on Sigstore's staging instance.
    let policy = VerificationPolicy::new(
        IdentityMatcher::Uri(
            "https://github.com/sigstore-conformance/extremely-dangerous-public-oidc-beacon/\
             .github/workflows/extremely-dangerous-oidc-beacon.yml@refs/heads/main"
                .to_owned(),
        ),
        ISSUER,
    );
    let check = |root: &str| {
        verify_bundle(
            root,
            REKOR_V2.as_bytes(),
            digest_of(REKOR_V2_SHA256),
            &policy,
        )
        .map(|_| ())
    };
    assert_eq!(check(SIGSTORE_STAGING_TRUSTED_ROOT), Ok(()));
    let mut root: Value = serde_json::from_str(SIGSTORE_STAGING_TRUSTED_ROOT).unwrap();
    remove(&mut root, "timestampAuthorities", |_| true);
    assert_eq!(check(&root.to_string()), Err(ProvenanceFailure::Signature));
}

#[test]
fn log_categories_are_distinct_and_name_no_contents() {
    let categories = [
        ProvenanceFailure::DifferentFile,
        ProvenanceFailure::DifferentSource,
        ProvenanceFailure::Signature,
        ProvenanceFailure::UnreadableBundle,
        ProvenanceFailure::NotInTrustedRoot,
        ProvenanceFailure::Component,
        ProvenanceFailure::Clock,
    ]
    .map(ProvenanceFailure::log_category);
    assert_eq!(
        categories,
        [
            "ファイルが違う",
            "作成元が違う",
            "署名が合わない",
            "証明を読めない",
            "信頼の根にない",
            "検証の部品",
            "PC の時計",
        ]
    );
}
