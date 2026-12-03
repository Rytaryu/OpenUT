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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AssemblyError {
    CommandMismatch,
    TextTooLong,
    NonPrintableAscii,
    SlotOutOfRange,
    InvalidCountry,
    InvalidWifiAuxiliary,
    Unavailable,
    WifiFieldCount,
    WifiNameLength,
    WifiPasswordLength,
    WifiFrequency,
    WifiText,
}

impl fmt::Display for AssemblyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self {
            Self::CommandMismatch => "命令の種類が一致しません",
            Self::TextTooLong => "命令の文字列は接頭辞を含めて 15 文字までです",
            Self::NonPrintableAscii => "命令の文字列には表示できる ASCII 文字を使ってください",
            Self::SlotOutOfRange => "トラッカーの枠は 0 から 4 までです",
            Self::InvalidCountry => "Wi-Fi の国は英字 2 文字で指定してください",
            Self::InvalidWifiAuxiliary => "Wi-Fi の名前の続きが不正です",
            Self::Unavailable => "組み立てに必要な情報がありません",
            Self::WifiFieldCount => "Wi-Fi 情報の欄数が不正です",
            Self::WifiNameLength => "Wi-Fi の名前の長さが範囲外です",
            Self::WifiPasswordLength => "Wi-Fi のパスワードの長さが範囲外です",
            Self::WifiFrequency => "Wi-Fi の周波数が不正です",
            Self::WifiText => "Wi-Fi 情報の文字が不正です",
        };
        f.write_str(message)
    }
}

impl std::error::Error for AssemblyError {}
