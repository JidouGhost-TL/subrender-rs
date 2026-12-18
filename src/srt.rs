use crate::cue::{strip_override_tags_and_extract_align, Alignment, Cue};
use crate::error::SubrenderError;

/// Parses a SubRip (`.srt`) subtitle document into a list of validated [`Cue`]s.
///
/// Handles:
/// - Optional leading UTF-8 BOM (`\u{FEFF}`).
/// - `\r\n`, `\n`, and `\r` line endings.
/// - Comma (`,`) or dot (`.`) millisecond separators.
/// - Multi-line cue bodies.
/// - Basic inline HTML formatting tags (`<i>`, `<b>`, `<u>`, `<s>`, `<font ...>`).
/// - Override blocks (`{...}`), extracting `{\an1}`..`{\an9}` into [`Cue::align`].
pub fn parse_srt(input: &str) -> Result<Vec<Cue>, SubrenderError> {
    let stripped = input.strip_prefix('\u{FEFF}').unwrap_or(input);
    let normalized = stripped.replace("\r\n", "\n").replace('\r', "\n");

    let mut cues = Vec::new();
    let lines: Vec<&str> = normalized.split('\n').collect();
    let mut idx = 0;

    while idx < lines.len() {
        // Skip blank lines between cues.
        while idx < lines.len() && lines[idx].trim().is_empty() {
            idx += 1;
        }
        if idx >= lines.len() {
            break;
        }

        // Collect all lines belonging to this cue block.
        let block_start_line = idx + 1; // 1-based
        let mut block_lines = Vec::new();
        while idx < lines.len() && !lines[idx].trim().is_empty() {
            block_lines.push((idx + 1, lines[idx]));
            idx += 1;
        }

        if block_lines.is_empty() {
            continue;
        }

        // First line may be a numeric cue index, or directly the timing line.
        let timing_pos = if block_lines[0].1.contains("-->") {
            0
        } else if block_lines.len() >= 2 && block_lines[1].1.contains("-->") {
            // Optional sequence index line; verify it is digits.
            let seq = block_lines[0].1.trim();
            if seq.is_empty() || !seq.bytes().all(|b| b.is_ascii_digit()) {
                return Err(SubrenderError::ParseError {
                    line: block_lines[0].0,
                    message: format!("invalid SRT cue index: '{seq}'"),
                });
            }
            1
        } else {
            return Err(SubrenderError::ParseError {
                line: block_start_line,
                message: "expected SRT timing line containing '-->'".to_string(),
            });
        };

        let (timing_line_no, timing_line) = block_lines[timing_pos];
        let (start_ms, end_ms) = parse_srt_timing_line(timing_line, timing_line_no)?;
        if start_ms > end_ms {
            return Err(SubrenderError::InvalidCueRange { start_ms, end_ms });
        }

        let mut cleaned_lines = Vec::new();
        let mut align: Option<Alignment> = None;

        for &(_, raw_line) in &block_lines[timing_pos + 1..] {
            let (no_overrides, line_align) = strip_override_tags_and_extract_align(raw_line);
            if align.is_none() {
                align = line_align;
            }
            let cleaned = strip_basic_html_tags(&no_overrides);
            cleaned_lines.push(cleaned);
        }

        let text = cleaned_lines.join("\n");
        let mut cue = Cue::new(start_ms, end_ms, text)?;
        cue.align = align;
        cues.push(cue);
    }

    Ok(cues)
}

fn parse_srt_timing_line(line: &str, line_no: usize) -> Result<(u64, u64), SubrenderError> {
    let (lhs, rhs) = line
        .split_once("-->")
        .ok_or_else(|| SubrenderError::ParseError {
            line: line_no,
            message: "missing '-->' separator in SRT timing line".to_string(),
        })?;

    let start_str = lhs.trim();
    // End timestamp may be followed by optional positioning coordinates (e.g. X1:0 X2:100).
    let end_str = rhs
        .split_whitespace()
        .next()
        .ok_or_else(|| SubrenderError::ParseError {
            line: line_no,
            message: "missing end timestamp in SRT timing line".to_string(),
        })?;

    let start_ms = parse_srt_timestamp(start_str, line_no)?;
    let end_ms = parse_srt_timestamp(end_str, line_no)?;
    Ok((start_ms, end_ms))
}

fn parse_srt_timestamp(ts: &str, line_no: usize) -> Result<u64, SubrenderError> {
    // Format: HH:MM:SS,mmm or HH:MM:SS.mmm
    let (hms, frac) = ts
        .split_once(',')
        .or_else(|| ts.split_once('.'))
        .ok_or_else(|| SubrenderError::ParseError {
            line: line_no,
            message: format!("invalid SRT timestamp '{ts}': missing millisecond separator"),
        })?;

    let mut parts = hms.split(':');
    let h_str = parts.next();
    let m_str = parts.next();
    let s_str = parts.next();
    if parts.next().is_some() {
        return Err(SubrenderError::ParseError {
            line: line_no,
            message: format!("invalid SRT timestamp '{ts}': too many ':' segments"),
        });
    }

    let (Some(h_str), Some(m_str), Some(s_str)) = (h_str, m_str, s_str) else {
        return Err(SubrenderError::ParseError {
            line: line_no,
            message: format!("invalid SRT timestamp '{ts}': expected HH:MM:SS,mmm"),
        });
    };

    let hours: u64 = parse_u64_digits(h_str, line_no, "hours")?;
    let minutes: u64 = parse_u64_digits(m_str, line_no, "minutes")?;
    let seconds: u64 = parse_u64_digits(s_str, line_no, "seconds")?;

    if minutes >= 60 || seconds >= 60 {
        return Err(SubrenderError::ParseError {
            line: line_no,
            message: format!("out-of-range minutes or seconds in SRT timestamp '{ts}'"),
        });
    }

    let millis = parse_fractional_ms(frac, line_no)?;

    hours
        .checked_mul(3_600_000)
        .and_then(|v| v.checked_add(minutes * 60_000))
        .and_then(|v| v.checked_add(seconds * 1_000))
        .and_then(|v| v.checked_add(millis))
        .ok_or_else(|| SubrenderError::ParseError {
            line: line_no,
            message: format!("SRT timestamp overflow: '{ts}'"),
        })
}

fn parse_u64_digits(s: &str, line_no: usize, field: &str) -> Result<u64, SubrenderError> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return Err(SubrenderError::ParseError {
            line: line_no,
            message: format!("invalid {field} component '{s}'"),
        });
    }
    s.parse::<u64>().map_err(|_| SubrenderError::ParseError {
        line: line_no,
        message: format!("{field} component overflow: '{s}'"),
    })
}

fn parse_fractional_ms(frac: &str, line_no: usize) -> Result<u64, SubrenderError> {
    if frac.is_empty() || frac.len() > 3 || !frac.bytes().all(|b| b.is_ascii_digit()) {
        return Err(SubrenderError::ParseError {
            line: line_no,
            message: format!("invalid millisecond component '{frac}'"),
        });
    }
    let val: u64 = frac.parse().map_err(|_| SubrenderError::ParseError {
        line: line_no,
        message: format!("invalid millisecond component '{frac}'"),
    })?;
    Ok(match frac.len() {
        1 => val * 100,
        2 => val * 10,
        3 => val,
        _ => unreachable!(),
    })
}

/// Strips basic inline SRT HTML tags (`<i>`, `<b>`, `<u>`, `<s>`, `<font ...>` and
/// their closing tags) case-insensitively while preserving literal `<` characters
/// that are not part of a recognized tag.
fn strip_basic_html_tags(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        if bytes[i] == b'<' {
            if let Some(rel_end) = input[i + 1..].find('>') {
                let inner = input[i + 1..i + 1 + rel_end].trim();
                if is_basic_srt_tag(inner) {
                    i += rel_end + 2;
                    continue;
                }
            }
        }
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }

    out
}

fn is_basic_srt_tag(inner: &str) -> bool {
    let trimmed = inner.strip_prefix('/').unwrap_or(inner).trim_start();
    let tag_name = trimmed
        .split(|c: char| c.is_ascii_whitespace() || c == '/')
        .next()
        .unwrap_or("");
    matches!(
        tag_name.to_ascii_lowercase().as_str(),
        "i" | "b" | "u" | "s" | "font"
    )
}
