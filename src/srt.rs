use crate::cue::{strip_override_tags_and_extract_align, Alignment, Cue, LineIter, ParseLimits};
use crate::error::SubrenderError;

/// Parses a SubRip (`.srt`) subtitle document using default [`ParseLimits`].
///
/// See [`parse_srt_with_limits`] for the full parsing and strictness rules.
pub fn parse_srt(input: &str) -> Result<Vec<Cue>, SubrenderError> {
    parse_srt_with_limits(input, &ParseLimits::default())
}

/// Parses a SubRip (`.srt`) subtitle document into a list of validated [`Cue`]s
/// while enforcing `limits`.
///
/// # Format & Strictness Policy
/// - Strips an optional leading UTF-8 BOM (`\u{FEFF}`).
/// - Accepts `\r\n`, `\n`, and standalone `\r` line endings without copying the document.
/// - Accepts comma (`,`) or dot (`.`) millisecond separators with 1 to 3 fractional digits
///   (`"5"` = 500 ms, `"50"` = 500 ms, `"050"` = 50 ms).
/// - Rejects duplicate `-->` arrows and malformed trailing tokens after the end timestamp;
///   only standard SRT coordinate attributes (`X1:<u32>`, `X2:<u32>`, `Y1:<u32>`, `Y2:<u32>`,
///   case-insensitive) are accepted as trailing timing-line tokens.
/// - Strips basic inline HTML formatting tags (`<i>`, `<b>`, `<u>`, `<s>`, `<font ...>`)
///   and `{...}` override blocks in strict `O(n)` time, mapping `{\an1}`..`{\an9}` to
///   [`Cue::align`].
pub fn parse_srt_with_limits(
    input: &str,
    limits: &ParseLimits,
) -> Result<Vec<Cue>, SubrenderError> {
    if input.len() > limits.max_input_bytes {
        return Err(SubrenderError::ResourceLimitExceeded {
            what: "input_bytes",
            actual: input.len(),
            limit: limits.max_input_bytes,
        });
    }

    let stripped = input.strip_prefix('\u{FEFF}').unwrap_or(input);
    let mut lines = LineIter::new(stripped).peekable();
    let mut line_count: usize = 0;
    let mut total_text_bytes: usize = 0;
    let mut cues = Vec::new();
    let mut block: Vec<(usize, &str)> = Vec::new();

    loop {
        // Skip blank lines between cue blocks.
        while let Some(&raw) = lines.peek() {
            if !raw.trim().is_empty() {
                break;
            }
            lines.next();
            line_count += 1;
            check_line_limits(line_count, raw.len(), limits)?;
        }

        if lines.peek().is_none() {
            break;
        }

        block.clear();
        while let Some(&raw) = lines.peek() {
            if raw.trim().is_empty() {
                break;
            }
            lines.next();
            line_count += 1;
            check_line_limits(line_count, raw.len(), limits)?;
            block.push((line_count, raw));
        }

        if block.is_empty() {
            continue;
        }

        if cues.len() >= limits.max_cues {
            return Err(SubrenderError::ResourceLimitExceeded {
                what: "cues",
                actual: cues.len() + 1,
                limit: limits.max_cues,
            });
        }

        let block_start_line = block[0].0;
        let timing_pos = if block[0].1.contains("-->") {
            0
        } else if block.len() >= 2 && block[1].1.contains("-->") {
            let seq = block[0].1.trim();
            if seq.is_empty() || !seq.bytes().all(|b| b.is_ascii_digit()) {
                return Err(SubrenderError::ParseError {
                    line: block[0].0,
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

        let (timing_line_no, timing_line) = block[timing_pos];
        let (start_ms, end_ms) = parse_srt_timing_line(timing_line, timing_line_no)?;
        if start_ms > end_ms {
            return Err(SubrenderError::InvalidCueRange { start_ms, end_ms });
        }

        let mut text = String::new();
        let mut align: Option<Alignment> = None;

        for (i, &(_, raw_line)) in block[timing_pos + 1..].iter().enumerate() {
            if i > 0 {
                text.push('\n');
            }
            let (no_overrides, line_align) = strip_override_tags_and_extract_align(raw_line);
            if align.is_none() {
                align = line_align;
            }
            let cleaned = strip_basic_html_tags(&no_overrides);
            text.push_str(&cleaned);
            if text.len() > limits.max_cue_text_bytes {
                return Err(SubrenderError::ResourceLimitExceeded {
                    what: "cue_text_bytes",
                    actual: text.len(),
                    limit: limits.max_cue_text_bytes,
                });
            }
        }

        total_text_bytes = total_text_bytes.checked_add(text.len()).ok_or(
            SubrenderError::ResourceLimitExceeded {
                what: "total_text_bytes",
                actual: usize::MAX,
                limit: limits.max_total_text_bytes,
            },
        )?;
        if total_text_bytes > limits.max_total_text_bytes {
            return Err(SubrenderError::ResourceLimitExceeded {
                what: "total_text_bytes",
                actual: total_text_bytes,
                limit: limits.max_total_text_bytes,
            });
        }

        let mut cue = Cue::new(start_ms, end_ms, text)?;
        cue.align = align;
        cues.push(cue);
    }

    Ok(cues)
}

fn check_line_limits(
    line_count: usize,
    line_bytes: usize,
    limits: &ParseLimits,
) -> Result<(), SubrenderError> {
    if line_count > limits.max_lines {
        return Err(SubrenderError::ResourceLimitExceeded {
            what: "lines",
            actual: line_count,
            limit: limits.max_lines,
        });
    }
    if line_bytes > limits.max_line_bytes {
        return Err(SubrenderError::ResourceLimitExceeded {
            what: "line_bytes",
            actual: line_bytes,
            limit: limits.max_line_bytes,
        });
    }
    Ok(())
}

fn parse_srt_timing_line(line: &str, line_no: usize) -> Result<(u64, u64), SubrenderError> {
    let (lhs, rhs) = line
        .split_once("-->")
        .ok_or_else(|| SubrenderError::ParseError {
            line: line_no,
            message: "missing '-->' separator in SRT timing line".to_string(),
        })?;

    if rhs.contains("-->") {
        return Err(SubrenderError::ParseError {
            line: line_no,
            message: "duplicate '-->' separator in SRT timing line".to_string(),
        });
    }

    let start_str = lhs.trim();
    let mut rhs_tokens = rhs.split_whitespace();
    let end_str = rhs_tokens
        .next()
        .ok_or_else(|| SubrenderError::ParseError {
            line: line_no,
            message: "missing end timestamp in SRT timing line".to_string(),
        })?;

    // Only valid SRT positioning coordinates (X1/X2/Y1/Y2:<u32>) may follow the end timestamp.
    for token in rhs_tokens {
        if !is_valid_srt_coord_token(token) {
            return Err(SubrenderError::ParseError {
                line: line_no,
                message: format!("unexpected trailing token '{token}' in SRT timing line"),
            });
        }
    }

    let start_ms = parse_srt_timestamp(start_str, line_no)?;
    let end_ms = parse_srt_timestamp(end_str, line_no)?;
    Ok((start_ms, end_ms))
}

fn is_valid_srt_coord_token(token: &str) -> bool {
    let Some((key, val)) = token.split_once(':') else {
        return false;
    };
    let valid_key = key.eq_ignore_ascii_case("x1")
        || key.eq_ignore_ascii_case("x2")
        || key.eq_ignore_ascii_case("y1")
        || key.eq_ignore_ascii_case("y2");
    valid_key
        && !val.is_empty()
        && val.bytes().all(|b| b.is_ascii_digit())
        && val.parse::<u32>().is_ok()
}

fn parse_srt_timestamp(ts: &str, line_no: usize) -> Result<u64, SubrenderError> {
    // Format: HH:MM:SS,mmm or HH:MM:SS.mmm (1..=3 fractional digits)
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
/// their closing tags) case-insensitively in strict `O(n)` time and zero extra
/// allocations while preserving literal `<` characters that are not part of a
/// recognized tag.
fn strip_basic_html_tags(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0;
    // Monotonic cursor for the next '>' strictly after i; None means no '>' remains.
    let mut next_gt: Option<usize> = input.find('>');

    while i < bytes.len() {
        if bytes[i] == b'<' {
            while let Some(gt) = next_gt {
                if gt > i {
                    break;
                }
                next_gt = input[i + 1..].find('>').map(|rel| i + 1 + rel);
            }
            match next_gt {
                Some(gt) => {
                    if is_basic_srt_tag_at(bytes, i + 1, gt) {
                        i = gt + 1;
                        continue;
                    }
                    out.push('<');
                    i += 1;
                    continue;
                }
                None => {
                    // No '>' anywhere in the remaining suffix: copy verbatim in O(n) and stop.
                    out.push_str(&input[i..]);
                    break;
                }
            }
        }
        let next_lt = input[i..].find('<').unwrap_or(bytes.len() - i);
        out.push_str(&input[i..i + next_lt]);
        i += next_lt;
    }

    out
}

/// Checks in `O(1)` time (peeking at most 6 bytes, zero allocations) whether
/// `bytes[start..gt]` begins with a recognized SRT tag name (`i`, `b`, `u`, `s`, `font`,
/// optionally preceded by `/`) terminated by `>`, `/`, or ASCII whitespace.
fn is_basic_srt_tag_at(bytes: &[u8], start: usize, gt: usize) -> bool {
    let mut p = start;
    if p < gt && bytes[p] == b'/' {
        p += 1;
    }
    let name_start = p;
    let limit = gt.min(name_start + 5);
    while p < limit && bytes[p].is_ascii_alphabetic() {
        p += 1;
    }
    let name = &bytes[name_start..p];
    let recognized = name.eq_ignore_ascii_case(b"i")
        || name.eq_ignore_ascii_case(b"b")
        || name.eq_ignore_ascii_case(b"u")
        || name.eq_ignore_ascii_case(b"s")
        || name.eq_ignore_ascii_case(b"font");
    if !recognized {
        return false;
    }
    p == gt || bytes[p].is_ascii_whitespace() || bytes[p] == b'/'
}
