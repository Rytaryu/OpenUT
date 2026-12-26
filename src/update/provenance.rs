//! Build provenance checks for a downloaded installer (docs/design/release.md, section 16).
//!
//! This module has no IO: callers pass the attestation bytes and the SHA-256
//! they computed from the installer themselves.

use std::panic::{AssertUnwindSafe, catch_unwind};

use ring::{digest, signature};
use sigstore_verify::crypto::{
    self, CryptoProvider, FulcioCiClaims, HashContext, SigningScheme, install_default_provider,
};
use sigstore_verify::trust_root::TrustedRoot;
use sigstore_verify::types::{Bundle, HashAlgorithm, Sha256Hash};
use sigstore_verify::{
    CertificateError, Error, IdentityMatcher, TransparencyLogError, VerificationPolicy,
    VerificationResult, Verifier,
};

/// Sigstore's `trusted_root.json` as distributed. `release.yml` reads this path
/// from the tags of earlier releases, so the file must not move (16.5).
pub const TRUSTED_ROOT: &str = include_str!("provenance/trusted_root.json");
/// Accepted size of an attestation file. The published ones are about 10 KB.
pub const BUNDLE_LIMIT: u64 = 256 * 1024;

const ISSUER: &str = "https://token.actions.githubusercontent.com";
const WORKFLOW: &str = "https://github.com/Rytaryu/OpenUT/.github/workflows/release.yml";
// Public GitHub IDs. Unlike names, they cannot be taken over by another account.
const REPOSITORY_ID: &str = "1474563811";
const OWNER_ID: &str = "53173674";
const RUNNER: &str = "github-hosted";

/// Why the provenance could not be confirmed. No failure may start an installer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProvenanceFailure {
    DifferentFile,
    DifferentSource,
    Signature,
    UnreadableBundle,
    NotInTrustedRoot,
    Component,
    Clock,
}

impl ProvenanceFailure {
    /// Fixed log categories keep attestation contents, URLs and crate messages out of logs.
    pub fn log_category(self) -> &'static str {
        match self {
            Self::DifferentFile => "ファイルが違う",
            Self::DifferentSource => "作成元が違う",
            Self::Signature => "署名が合わない",
            Self::UnreadableBundle => "証明を読めない",
            Self::NotInTrustedRoot => "信頼の根にない",
            Self::Component => "検証の部品",
            Self::Clock => "PC の時計",
        }
    }
}

/// Confirm that `release.yml` built the installer from the tag of `version`.
///
/// `installer_sha256` must be computed from the installer bytes, never copied
/// from the release's own `digest` or `.sha256` (16.6).
pub fn verify(
    trusted_root: &str,
    bundle: &[u8],
    installer_sha256: [u8; 32],
    version: &str,
) -> Result<(), ProvenanceFailure> {
    guarded(|| {
        let policy = policy(version);
        let result = verify_bundle(trusted_root, bundle, installer_sha256, &policy)?;
        let claims = result
            .certificate()
            .map(|certificate| &certificate.ci_claims)
            .ok_or(ProvenanceFailure::DifferentSource)?;
        check_claims(claims)
    })
}

/// A panic in the verification crates must end as a failed check, not as a
/// download thread that never reports its result (16.6).
fn guarded(check: impl FnOnce() -> Result<(), ProvenanceFailure>) -> Result<(), ProvenanceFailure> {
    catch_unwind(AssertUnwindSafe(check)).unwrap_or(Err(ProvenanceFailure::Component))
}

/// The exact workflow file and tag. The crate's relaxing options are never used.
fn policy(version: &str) -> VerificationPolicy {
    VerificationPolicy::new(
        IdentityMatcher::Uri(format!("{WORKFLOW}@refs/tags/v{version}")),
        ISSUER,
    )
}

fn verify_bundle(
    trusted_root: &str,
    bundle: &[u8],
    sha256: [u8; 32],
    policy: &VerificationPolicy,
) -> Result<VerificationResult, ProvenanceFailure> {
    // Only this provider is ever installed, so a repeated call changes nothing.
    let _ = install_default_provider(&RingProvider);
    // Root errors are ours, whatever their type: classify them before the bundle.
    let root = TrustedRoot::from_json(trusted_root).map_err(|_| ProvenanceFailure::Component)?;
    let verifier = Verifier::new(&root).map_err(|_| ProvenanceFailure::Component)?;
    let bundle = std::str::from_utf8(bundle)
        .ok()
        .filter(|text| text.len() as u64 <= BUNDLE_LIMIT)
        .and_then(|text| Bundle::from_json(text).ok())
        .ok_or(ProvenanceFailure::UnreadableBundle)?;
    let result = verifier
        .verify(Sha256Hash::new(sha256), &bundle, policy)
        .map_err(|error| classify(&error))?;
    let complete = result.certificate_verified()
        && result.sct_verified()
        && result.tlog_verified()
        && result.identity_policy_checked();
    complete
        .then_some(result)
        .ok_or(ProvenanceFailure::Component)
}

/// The IDs of this repository and its owner, and a runner operated by GitHub.
fn check_claims(claims: &FulcioCiClaims) -> Result<(), ProvenanceFailure> {
    let expected = [
        (&claims.source_repository_identifier, REPOSITORY_ID),
        (&claims.source_repository_owner_identifier, OWNER_ID),
        (&claims.runner_environment, RUNNER),
    ];
    expected
        .iter()
        .all(|(claim, value)| claim.as_deref() == Some(*value))
        .then_some(())
        .ok_or(ProvenanceFailure::DifferentSource)
}

/// Variants only: the crate documents its messages as text for people.
fn classify(error: &Error) -> ProvenanceFailure {
    match error {
        Error::ArtifactMismatch { .. } => ProvenanceFailure::DifferentFile,
        Error::IdentityMismatch { .. } | Error::IssuerMismatch { .. } => {
            ProvenanceFailure::DifferentSource
        }
        Error::TransparencyLog(TransparencyLogError::IntegratedTimeInFuture { .. }) => {
            ProvenanceFailure::Clock
        }
        Error::Certificate(CertificateError::NoValidAuthority { .. })
        | Error::TransparencyLog(
            TransparencyLogError::UnknownLog { .. } | TransparencyLogError::LogKeyNotValidAt { .. },
        ) => ProvenanceFailure::NotInTrustedRoot,
        Error::SignatureInvalid { .. }
        | Error::Certificate(_)
        | Error::TransparencyLog(_)
        | Error::Timestamp(_) => ProvenanceFailure::Signature,
        Error::Bundle(_)
        | Error::InvalidBundle(_)
        | Error::UnsupportedBundle(_)
        | Error::Types(_) => ProvenanceFailure::UnreadableBundle,
        // Trusted-root and crypto errors, and kinds added by later crate versions.
        _ => ProvenanceFailure::Component,
    }
}

/// `sigstore-verify`'s crypto operations on the `ring` that `ureq` already links (16.3).
/// It names algorithms only; every computation is `ring`'s.
#[derive(Debug)]
struct RingProvider;

struct RingHash(digest::Context);

impl HashContext for RingHash {
    fn update(&mut self, data: &[u8]) {
        self.0.update(data);
    }

    fn finalize(self: Box<Self>) -> Vec<u8> {
        self.0.finish().as_ref().to_vec()
    }
}

impl CryptoProvider for RingProvider {
    fn hash(&self, algorithm: HashAlgorithm) -> crypto::Result<Box<dyn HashContext>> {
        let algorithm = match algorithm {
            HashAlgorithm::Sha2256 => &digest::SHA256,
            HashAlgorithm::Sha2384 => &digest::SHA384,
            HashAlgorithm::Sha2512 => &digest::SHA512,
            other => return Err(crypto::Error::UnsupportedAlgorithm(format!("{other:?}"))),
        };
        Ok(Box::new(RingHash(digest::Context::new(algorithm))))
    }

    fn verify_raw(
        &self,
        scheme: SigningScheme,
        public_key: &[u8],
        data: &[u8],
        signature: &[u8],
    ) -> crypto::Result<()> {
        // All five are needed: timestamp authorities, for example, use P-384 with SHA-256.
        let algorithm: &dyn signature::VerificationAlgorithm = match scheme {
            SigningScheme::EcdsaP256Sha256 => &signature::ECDSA_P256_SHA256_ASN1,
            SigningScheme::EcdsaP256Sha384 => &signature::ECDSA_P256_SHA384_ASN1,
            SigningScheme::EcdsaP384Sha256 => &signature::ECDSA_P384_SHA256_ASN1,
            SigningScheme::EcdsaP384Sha384 => &signature::ECDSA_P384_SHA384_ASN1,
            SigningScheme::Ed25519 => &signature::ED25519,
            other => return Err(crypto::Error::UnsupportedAlgorithm(format!("{other:?}"))),
        };
        signature::UnparsedPublicKey::new(algorithm, public_key)
            .verify(data, signature)
            .map_err(|_| crypto::Error::SignatureInvalid { scheme })
    }

    /// `ring` cannot verify a caller-supplied digest, and OpenUT's attestations
    /// (DSSE envelopes) do not need it.
    fn verify_prehashed(
        &self,
        scheme: SigningScheme,
        _public_key: &[u8],
        _digest: &[u8],
        _signature: &[u8],
    ) -> crypto::Result<()> {
        Err(crypto::Error::UnsupportedAlgorithm(format!("{scheme:?}")))
    }
}

#[cfg(test)]
mod tests;
