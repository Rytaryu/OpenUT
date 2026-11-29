use std::fmt;

/// The five address bytes read from a tracker input report.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct TrackerAddress([u8; 5]);

impl TrackerAddress {
    pub const fn from_bytes(bytes: [u8; 5]) -> Self {
        Self(bytes)
    }

    #[cfg(feature = "unverified-commands")]
    pub(crate) const fn wire_bytes(self) -> [u8; 5] {
        self.0
    }
}

impl fmt::Debug for TrackerAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TrackerAddress(<redacted>)")
    }
}

/// A feature report produced by a command builder.
///
/// ```compile_fail
/// let _ = openut_command::Report([0; 64]);
/// ```
pub struct Report([u8; 64]);

impl Report {
    #[cfg(feature = "unverified-commands")]
    pub(crate) const fn from_encoded(bytes: [u8; 64]) -> Self {
        Self(bytes)
    }

    /// Provides the encoded report to the device transport. These bytes can contain secrets.
    pub const fn as_bytes_for_transport(&self) -> &[u8; 64] {
        &self.0
    }
}

impl fmt::Debug for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Report(<redacted>)")
    }
}
