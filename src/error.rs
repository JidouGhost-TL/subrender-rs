use std::fmt;

/// Error type returned by all fallible operations in `subrender`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum SubrenderError {
    /// A cue had `start_ms > end_ms`.
    InvalidCueRange {
        /// Start timestamp in milliseconds.
        start_ms: u64,
        /// End timestamp in milliseconds.
        end_ms: u64,
    },
    /// Frame rate numerator or denominator was zero.
    InvalidFrameRate {
        /// Frame rate numerator.
        fps_num: u32,
        /// Frame rate denominator.
        fps_den: u32,
    },
    /// A frame timestamp calculation overflowed `u64` milliseconds.
    TimestampOverflow {
        /// Frame index that overflowed.
        frame_idx: usize,
        /// Frame rate numerator.
        fps_num: u32,
        /// Frame rate denominator.
        fps_den: u32,
    },
    /// Failed to parse a subtitle file (SRT or ASS).
    ParseError {
        /// 1-based line number where the error occurred (0 if unknown).
        line: usize,
        /// Human-readable error message.
        message: String,
    },
    /// A `.subrecipe` document failed validation.
    InvalidRecipe(String),
    /// A burn call did not match the geometry or frame rate locked by a recipe.
    RecipeMismatch(String),
    /// JSON serialization or deserialization failed.
    JsonError(String),
    /// Font bytes could not be parsed as a valid TrueType/OpenType font.
    FontLoadError(String),
    /// A [`SubtitleStyle`](crate::SubtitleStyle) contained out-of-range parameters.
    InvalidStyle(String),
    /// Frame or overlay dimensions were invalid.
    InvalidDimensions {
        /// Width in pixels.
        width: u32,
        /// Height in pixels.
        height: u32,
        /// Explanation of why the dimensions were rejected.
        reason: String,
    },
    /// A configured resource limit was exceeded.
    ResourceLimitExceeded {
        /// Name of the limit that was exceeded.
        what: &'static str,
        /// Requested value.
        actual: usize,
        /// Maximum permitted value.
        limit: usize,
    },
    /// Memory allocation failed while reserving an overlay buffer.
    AllocationFailed {
        /// Requested allocation size in bytes.
        bytes: usize,
    },
    /// YUV420p plane dimensions, strides, or slice lengths were invalid.
    InvalidYuvPlanes(String),
    /// A [`RenderedOverlay`](crate::RenderedOverlay) buffer did not match its dimensions.
    InvalidOverlay(String),
}

impl fmt::Display for SubrenderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidCueRange { start_ms, end_ms } => {
                write!(
                    f,
                    "invalid cue time range: start_ms ({start_ms}) > end_ms ({end_ms})"
                )
            }
            Self::InvalidFrameRate { fps_num, fps_den } => {
                write!(
                    f,
                    "invalid frame rate: {fps_num}/{fps_den} (both numerator and denominator must be > 0)"
                )
            }
            Self::TimestampOverflow {
                frame_idx,
                fps_num,
                fps_den,
            } => {
                write!(
                    f,
                    "timestamp overflow for frame {frame_idx} at {fps_num}/{fps_den} fps"
                )
            }
            Self::ParseError { line, message } => {
                if *line == 0 {
                    write!(f, "subtitle parse error: {message}")
                } else {
                    write!(f, "subtitle parse error at line {line}: {message}")
                }
            }
            Self::InvalidRecipe(msg) => write!(f, "invalid subtitle recipe: {msg}"),
            Self::RecipeMismatch(msg) => write!(f, "recipe mismatch: {msg}"),
            Self::JsonError(msg) => write!(f, "JSON error: {msg}"),
            Self::FontLoadError(msg) => write!(f, "failed to load font: {msg}"),
            Self::InvalidStyle(msg) => write!(f, "invalid subtitle style: {msg}"),
            Self::InvalidDimensions {
                width,
                height,
                reason,
            } => {
                write!(f, "invalid dimensions {width}x{height}: {reason}")
            }
            Self::ResourceLimitExceeded {
                what,
                actual,
                limit,
            } => {
                write!(f, "resource limit exceeded for {what}: {actual} > {limit}")
            }
            Self::AllocationFailed { bytes } => {
                write!(f, "failed to allocate {bytes} bytes")
            }
            Self::InvalidYuvPlanes(msg) => write!(f, "invalid YUV420p planes: {msg}"),
            Self::InvalidOverlay(msg) => write!(f, "invalid overlay: {msg}"),
        }
    }
}

impl std::error::Error for SubrenderError {}

impl From<serde_json::Error> for SubrenderError {
    fn from(err: serde_json::Error) -> Self {
        Self::JsonError(err.to_string())
    }
}
