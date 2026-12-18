use serde::{Deserialize, Serialize};

use crate::error::SubrenderError;

/// Configurable resource limits enforced while parsing SRT, ASS, and `.subrecipe` documents.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct ParseLimits {
    /// Maximum allowed raw input document size in bytes (default: 4 MiB).
    pub max_input_bytes: usize,
    /// Maximum allowed number of lines in a text subtitle document (default: 100,000).
    pub max_lines: usize,
    /// Maximum allowed byte length of any single line (default: 16 KiB).
    pub max_line_bytes: usize,
    /// Maximum allowed number of cues in a document (default: 20,000).
    pub max_cues: usize,
    /// Maximum allowed UTF-8 byte length of a single cue's text (default: 4 KiB).
    pub max_cue_text_bytes: usize,
    /// Maximum allowed aggregate UTF-8 byte length of all cue texts combined (default: 2 MiB).
    pub max_total_text_bytes: usize,
    /// Maximum allowed number of comma-separated columns in an ASS `[Events]` `Format:` header (default: 32).
    pub max_ass_fields: usize,
}

impl Default for ParseLimits {
    fn default() -> Self {
        Self {
            max_input_bytes: 4 * 1024 * 1024,
            max_lines: 100_000,
            max_line_bytes: 16_384,
            max_cues: 20_000,
            max_cue_text_bytes: 4_096,
            max_total_text_bytes: 2 * 1024 * 1024,
            max_ass_fields: 32,
        }
    }
}

impl ParseLimits {
    /// Creates a [`ParseLimits`] initialized with the default safe bounds.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

/// Numpad-style subtitle alignment matching ASS `\an1`..`\an9`.
///
/// ```text
/// 7 (TopLeft)     8 (TopCenter)     9 (TopRight)
/// 4 (MiddleLeft)  5 (Center)        6 (MiddleRight)
/// 1 (BottomLeft)  2 (BottomCenter)  3 (BottomRight)
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Alignment {
    /// Bottom-left (`\an1`).
    BottomLeft,
    /// Bottom-center (`\an2`, default).
    #[default]
    BottomCenter,
    /// Bottom-right (`\an3`).
    BottomRight,
    /// Middle-left (`\an4`).
    MiddleLeft,
    /// Dead center (`\an5`).
    Center,
    /// Middle-right (`\an6`).
    MiddleRight,
    /// Top-left (`\an7`).
    TopLeft,
    /// Top-center (`\an8`).
    TopCenter,
    /// Top-right (`\an9`).
    TopRight,
}

/// Horizontal component of an [`Alignment`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HorizontalAlign {
    /// Flush left against `margin_x_px`.
    Left,
    /// Horizontally centered in the frame.
    Center,
    /// Flush right against `margin_x_px`.
    Right,
}

/// Vertical component of an [`Alignment`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VerticalAlign {
    /// Flush top against `margin_y_px`.
    Top,
    /// Vertically centered in the frame.
    Middle,
    /// Flush bottom against `margin_y_px`.
    Bottom,
}

impl Alignment {
    /// Converts an ASS/SRT `\anN` integer (`1..=9`) into an [`Alignment`].
    #[must_use]
    pub const fn from_an(code: u8) -> Option<Self> {
        match code {
            1 => Some(Self::BottomLeft),
            2 => Some(Self::BottomCenter),
            3 => Some(Self::BottomRight),
            4 => Some(Self::MiddleLeft),
            5 => Some(Self::Center),
            6 => Some(Self::MiddleRight),
            7 => Some(Self::TopLeft),
            8 => Some(Self::TopCenter),
            9 => Some(Self::TopRight),
            _ => None,
        }
    }

    /// Converts this [`Alignment`] back into its `\anN` integer (`1..=9`).
    #[must_use]
    pub const fn to_an(self) -> u8 {
        match self {
            Self::BottomLeft => 1,
            Self::BottomCenter => 2,
            Self::BottomRight => 3,
            Self::MiddleLeft => 4,
            Self::Center => 5,
            Self::MiddleRight => 6,
            Self::TopLeft => 7,
            Self::TopCenter => 8,
            Self::TopRight => 9,
        }
    }

    /// Returns the horizontal alignment component.
    #[must_use]
    pub const fn horizontal(self) -> HorizontalAlign {
        match self {
            Self::BottomLeft | Self::MiddleLeft | Self::TopLeft => HorizontalAlign::Left,
            Self::BottomCenter | Self::Center | Self::TopCenter => HorizontalAlign::Center,
            Self::BottomRight | Self::MiddleRight | Self::TopRight => HorizontalAlign::Right,
        }
    }

    /// Returns the vertical alignment component.
    #[must_use]
    pub const fn vertical(self) -> VerticalAlign {
        match self {
            Self::TopLeft | Self::TopCenter | Self::TopRight => VerticalAlign::Top,
            Self::MiddleLeft | Self::Center | Self::MiddleRight => VerticalAlign::Middle,
            Self::BottomLeft | Self::BottomCenter | Self::BottomRight => VerticalAlign::Bottom,
        }
    }
}

/// A single timed subtitle cue.
///
/// Zero-duration cues (`start_ms == end_ms`) are valid and are never active because
/// cue timing uses half-open `[start_ms, end_ms)` intervals.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cue {
    /// Inclusive start timestamp in milliseconds.
    pub start_ms: u64,
    /// Exclusive end timestamp in milliseconds (`start_ms <= end_ms`).
    pub end_ms: u64,
    /// Plain subtitle text (multi-line cues separated by `\n`).
    pub text: String,
    /// Optional style name (for example from an ASS `Dialogue` line).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style: Option<String>,
    /// Optional per-cue alignment override (e.g. from `{\an8}`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub align: Option<Alignment>,
}

impl Cue {
    /// Creates a new validated [`Cue`].
    ///
    /// Returns [`SubrenderError::InvalidCueRange`] if `start_ms > end_ms`.
    pub fn new(
        start_ms: u64,
        end_ms: u64,
        text: impl Into<String>,
    ) -> Result<Self, SubrenderError> {
        if start_ms > end_ms {
            return Err(SubrenderError::InvalidCueRange { start_ms, end_ms });
        }
        Ok(Self {
            start_ms,
            end_ms,
            text: text.into(),
            style: None,
            align: None,
        })
    }

    /// Validates that `self.start_ms <= self.end_ms`.
    pub fn validate(&self) -> Result<(), SubrenderError> {
        if self.start_ms > self.end_ms {
            return Err(SubrenderError::InvalidCueRange {
                start_ms: self.start_ms,
                end_ms: self.end_ms,
            });
        }
        Ok(())
    }

    /// Returns `true` if the cue is active at timestamp `t_ms` using half-open
    /// interval semantics (`start_ms <= t_ms < end_ms`).
    #[must_use]
    pub const fn active_at_ms(&self, t_ms: u64) -> bool {
        t_ms >= self.start_ms && t_ms < self.end_ms
    }

    /// Returns `true` if the cue is active at `frame_idx` for a constant frame rate
    /// of `fps_num / fps_den` frames per second.
    ///
    /// Uses exact 128-bit integer rational comparison with zero floating-point drift:
    /// `start_ms * fps_num <= frame_idx * fps_den * 1000 < end_ms * fps_num`.
    pub fn active_at_frame(
        &self,
        frame_idx: usize,
        fps_num: u32,
        fps_den: u32,
    ) -> Result<bool, SubrenderError> {
        if fps_num == 0 || fps_den == 0 {
            return Err(SubrenderError::InvalidFrameRate { fps_num, fps_den });
        }
        let frame_ms_scaled = (frame_idx as u128) * (fps_den as u128) * 1000u128;
        let start_scaled = (self.start_ms as u128) * (fps_num as u128);
        let end_scaled = (self.end_ms as u128) * (fps_num as u128);
        Ok(frame_ms_scaled >= start_scaled && frame_ms_scaled < end_scaled)
    }
}

/// Computes the floored millisecond timestamp of `frame_idx` at `fps_num / fps_den` FPS
/// using exact integer arithmetic.
pub fn frame_timestamp_ms(
    frame_idx: usize,
    fps_num: u32,
    fps_den: u32,
) -> Result<u64, SubrenderError> {
    if fps_num == 0 || fps_den == 0 {
        return Err(SubrenderError::InvalidFrameRate { fps_num, fps_den });
    }
    let ms = ((frame_idx as u128) * (fps_den as u128) * 1000u128) / (fps_num as u128);
    u64::try_from(ms).map_err(|_| SubrenderError::TimestampOverflow {
        frame_idx,
        fps_num,
        fps_den,
    })
}

/// Streaming line iterator over `&str` that handles `\r\n`, `\n`, and standalone `\r`
/// without allocating a normalized copy of the entire document.
pub(crate) struct LineIter<'a> {
    rest: &'a str,
    done: bool,
}

impl<'a> LineIter<'a> {
    pub(crate) fn new(input: &'a str) -> Self {
        Self {
            rest: input,
            done: input.is_empty(),
        }
    }
}

impl<'a> Iterator for LineIter<'a> {
    type Item = &'a str;

    fn next(&mut self) -> Option<Self::Item> {
        if self.done {
            return None;
        }
        let bytes = self.rest.as_bytes();
        for (idx, &b) in bytes.iter().enumerate() {
            if b == b'\n' {
                let line = &self.rest[..idx];
                self.rest = &self.rest[idx + 1..];
                if self.rest.is_empty() {
                    self.done = true;
                }
                return Some(line);
            }
            if b == b'\r' {
                let line = &self.rest[..idx];
                let skip = if bytes.get(idx + 1) == Some(&b'\n') {
                    2
                } else {
                    1
                };
                self.rest = &self.rest[idx + skip..];
                if self.rest.is_empty() {
                    self.done = true;
                }
                return Some(line);
            }
        }
        self.done = true;
        Some(self.rest)
    }
}

/// Strips `{...}` override blocks from subtitle text in strict `O(n)` time while
/// extracting the first valid `\an1`..`\an9` alignment directive encountered.
pub(crate) fn strip_override_tags_and_extract_align(input: &str) -> (String, Option<Alignment>) {
    let mut out = String::with_capacity(input.len());
    let mut align: Option<Alignment> = None;
    let bytes = input.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        if bytes[i] == b'{' {
            match input[i + 1..].find('}') {
                Some(rel_end) => {
                    let tag_body = &input[i + 1..i + 1 + rel_end];
                    if align.is_none() {
                        align = extract_an_tag(tag_body);
                    }
                    i += rel_end + 2;
                    continue;
                }
                None => {
                    // No closing '}' exists anywhere in the remaining suffix:
                    // copy verbatim in O(n) and stop scanning.
                    out.push_str(&input[i..]);
                    break;
                }
            }
        }
        // Copy the contiguous non-'{' span in one slice copy.
        let next_open = input[i..].find('{').unwrap_or(bytes.len() - i);
        out.push_str(&input[i..i + next_open]);
        i += next_open;
    }

    (out, align)
}

fn extract_an_tag(tag_body: &str) -> Option<Alignment> {
    let bytes = tag_body.as_bytes();
    let mut i = 0;
    while i + 3 < bytes.len() {
        if bytes[i] == b'\\'
            && (bytes[i + 1] == b'a' || bytes[i + 1] == b'A')
            && (bytes[i + 2] == b'n' || bytes[i + 2] == b'N')
        {
            let digit = bytes[i + 3];
            if (b'1'..=b'9').contains(&digit) {
                let next_is_digit = bytes
                    .get(i + 4)
                    .map(|b| b.is_ascii_digit())
                    .unwrap_or(false);
                if !next_is_digit {
                    return Alignment::from_an(digit - b'0');
                }
            }
        }
        i += 1;
    }
    None
}
