use core::fmt;

/// Errors returned by optical disc parsers and readers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpticalError {
    /// Input buffer ended before the required field could be read.
    UnexpectedEof {
        context: &'static str,
        offset: usize,
        needed: usize,
        available: usize,
    },
    /// Magic signature did not match the expected format identifier.
    InvalidMagic {
        context: &'static str,
        expected: &'static str,
        found: [u8; 4],
    },
    /// Format version is unsupported.
    UnsupportedVersion {
        context: &'static str,
        version: [u8; 4],
    },
    /// Offset or length exceeded the containing buffer or section.
    OutOfBounds {
        context: &'static str,
        offset: usize,
        len: usize,
        total: usize,
    },
    /// Packet sync byte did not match expected value.
    InvalidSync {
        context: &'static str,
        offset: usize,
        expected: u8,
        found: u8,
    },
    /// Structural field contained an invalid or inconsistent value.
    InvalidData {
        context: &'static str,
        detail: &'static str,
    },
    /// I/O error from filesystem operations.
    Io(String),
}

impl fmt::Display for OpticalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            OpticalError::UnexpectedEof {
                context,
                offset,
                needed,
                available,
            } => write!(
                f,
                "{context}: unexpected EOF at offset {offset} (needed {needed}, available {available})"
            ),
            OpticalError::InvalidMagic {
                context,
                expected,
                found,
            } => write!(
                f,
                "{context}: invalid magic (expected {expected}, found {:02x} {:02x} {:02x} {:02x})",
                found[0], found[1], found[2], found[3]
            ),
            OpticalError::UnsupportedVersion { context, version } => write!(
                f,
                "{context}: unsupported version {:?}",
                core::str::from_utf8(version).unwrap_or("????")
            ),
            OpticalError::OutOfBounds {
                context,
                offset,
                len,
                total,
            } => write!(
                f,
                "{context}: range {offset}..+({len}) exceeds buffer length {total}"
            ),
            OpticalError::InvalidSync {
                context,
                offset,
                expected,
                found,
            } => write!(
                f,
                "{context}: invalid sync byte at offset {offset} (expected 0x{expected:02x}, found 0x{found:02x})"
            ),
            OpticalError::InvalidData { context, detail } => write!(f, "{context}: {detail}"),
            OpticalError::Io(msg) => write!(f, "io: {msg}"),
        }
    }
}

impl std::error::Error for OpticalError {}

impl From<std::io::Error> for OpticalError {
    fn from(err: std::io::Error) -> Self {
        OpticalError::Io(err.to_string())
    }
}

/// Convenience result alias for `opticalrs-core`.
pub type Result<T> = core::result::Result<T, OpticalError>;
