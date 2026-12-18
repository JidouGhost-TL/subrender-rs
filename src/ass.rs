use crate::cue::{strip_override_tags_and_extract_align, Cue, LineIter, ParseLimits};
use crate::error::SubrenderError;

/// Parses a restricted SubStation Alpha / Advanced SubStation Alpha (`.ass`/`.ssa`)
/// document using default [`ParseLimits`].
///
/// See [`parse_ass_with_limits`] for the full parsing and strictness rules.
pub fn parse_ass(input: &str) -> Result<Vec<Cue>, SubrenderError> {
    parse_ass_with_limits(input, &ParseLimits::default())
}

/// Parses a restricted SubStation Alpha / Advanced SubStation Alpha (`.ass`/`.ssa`)
/// document into a list of validated [`Cue`]s while enforcing `limits`.
///
/// # Format & Strictness Policy
/// - Parses `[Events]` sections' `Format:` headers and `Dialogue:` entries.
/// - Resets `Format:` column state whenever a new `[Section]` header is encountered.
/// - Rejects duplicate recognized columns (`Start`, `End`, `Style`, `Text`) and requires
///   `Text` to be the final column so commas inside dialogue text are preserved.
/// - Converts `\N` and `\n` to newline (`\n`) and `\h` to a breakable space (` `).
/// - Strips `{...}` override blocks in strict `O(n)` time while mapping `\an1`..`\an9`
///   to [`Cue::align`].
pub fn parse_ass_with_limits(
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

    let mut in_events = false;
    let mut format_cols: Option<EventFormat> = None;
    let mut cues = Vec::new();
    let mut line_count: usize = 0;
    let mut total_text_bytes: usize = 0;

    for raw_line in LineIter::new(stripped) {
        line_count += 1;
        if line_count > limits.max_lines {
            return Err(SubrenderError::ResourceLimitExceeded {
                what: "lines",
                actual: line_count,
                limit: limits.max_lines,
            });
        }
        if raw_line.len() > limits.max_line_bytes {
            return Err(SubrenderError::ResourceLimitExceeded {
                what: "line_bytes",
                actual: raw_line.len(),
                limit: limits.max_line_bytes,
            });
        }

        let line_no = line_count;
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with(';') {
            continue;
        }

        if line.starts_with('[') && line.ends_with(']') {
            let section = line[1..line.len() - 1].trim();
            in_events = section.eq_ignore_ascii_case("events");
            // Always reset format state at section boundaries so stale columns never leak.
            format_cols = None;
            continue;
        }

        if !in_events {
            continue;
        }

        if let Some(rest) = strip_ascii_prefix_ignore_case(line, "Format:") {
            format_cols = Some(parse_event_format(rest, line_no, limits.max_ass_fields)?);
            continue;
        }

        if let Some(rest) = strip_ascii_prefix_ignore_case(line, "Dialogue:") {
            let fmt = format_cols
                .as_ref()
                .ok_or_else(|| SubrenderError::ParseError {
                    line: line_no,
                    message: "encountered 'Dialogue:' before 'Format:' in [Events]".to_string(),
                })?;

            if cues.len() >= limits.max_cues {
                return Err(SubrenderError::ResourceLimitExceeded {
                    what: "cues",
                    actual: cues.len() + 1,
                    limit: limits.max_cues,
                });
            }

            let fields = split_ass_fields(rest.trim_start(), fmt.field_count, line_no)?;
            let start_ms = parse_ass_timestamp(fields[fmt.start_idx].trim(), line_no)?;
            let end_ms = parse_ass_timestamp(fields[fmt.end_idx].trim(), line_no)?;
            if start_ms > end_ms {
                return Err(SubrenderError::InvalidCueRange { start_ms, end_ms });
            }

            let style = fmt.style_idx.and_then(|s_idx| {
                let s = fields[s_idx].trim();
                if s.is_empty() {
                    None
                } else {
                    Some(s.to_string())
                }
            });

            let raw_text = fields[fmt.text_idx];
            let (no_overrides, align) = strip_override_tags_and_extract_align(raw_text);
            let text = decode_ass_escapes(&no_overrides);

            if text.len() > limits.max_cue_text_bytes {
                return Err(SubrenderError::ResourceLimitExceeded {
                    what: "cue_text_bytes",
                    actual: text.len(),
                    limit: limits.max_cue_text_bytes,
                });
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
            cue.style = style;
            cue.align = align;
            cues.push(cue);
        }
    }

    Ok(cues)
}

struct EventFormat {
    field_count: usize,
    start_idx: usize,
    end_idx: usize,
    style_idx: Option<usize>,
    text_idx: usize,
}

fn parse_event_format(
    spec: &str,
    line_no: usize,
    max_fields: usize,
) -> Result<EventFormat, SubrenderError> {
    let mut cols = Vec::new();
    for col in spec.split(',') {
        if cols.len() >= max_fields {
            return Err(SubrenderError::ResourceLimitExceeded {
                what: "ass_fields",
                actual: cols.len() + 1,
                limit: max_fields,
            });
        }
        cols.push(col.trim());
    }

    if cols.is_empty() || (cols.len() == 1 && cols[0].is_empty()) {
        return Err(SubrenderError::ParseError {
            line: line_no,
            message: "empty 'Format:' line in [Events]".to_string(),
        });
    }

    let mut start_idx = None;
    let mut end_idx = None;
    let mut style_idx = None;
    let mut text_idx = None;

    for (i, col) in cols.iter().enumerate() {
        if col.eq_ignore_ascii_case("start") {
            if start_idx.is_some() {
                return Err(SubrenderError::ParseError {
                    line: line_no,
                    message: "duplicate 'Start' column in ASS [Events] Format".to_string(),
                });
            }
            start_idx = Some(i);
        } else if col.eq_ignore_ascii_case("end") {
            if end_idx.is_some() {
                return Err(SubrenderError::ParseError {
                    line: line_no,
                    message: "duplicate 'End' column in ASS [Events] Format".to_string(),
                });
            }
            end_idx = Some(i);
        } else if col.eq_ignore_ascii_case("style") {
            if style_idx.is_some() {
                return Err(SubrenderError::ParseError {
                    line: line_no,
                    message: "duplicate 'Style' column in ASS [Events] Format".to_string(),
                });
            }
            style_idx = Some(i);
        } else if col.eq_ignore_ascii_case("text") {
            if text_idx.is_some() {
                return Err(SubrenderError::ParseError {
                    line: line_no,
                    message: "duplicate 'Text' column in ASS [Events] Format".to_string(),
                });
            }
            text_idx = Some(i);
        }
    }

    let start_idx = start_idx.ok_or_else(|| SubrenderError::ParseError {
        line: line_no,
        message: "ASS [Events] Format line missing 'Start' column".to_string(),
    })?;
    let end_idx = end_idx.ok_or_else(|| SubrenderError::ParseError {
        line: line_no,
        message: "ASS [Events] Format line missing 'End' column".to_string(),
    })?;
    let text_idx = text_idx.ok_or_else(|| SubrenderError::ParseError {
        line: line_no,
        message: "ASS [Events] Format line missing 'Text' column".to_string(),
    })?;

    if text_idx + 1 != cols.len() {
        return Err(SubrenderError::ParseError {
            line: line_no,
            message: "ASS [Events] 'Text' column must be the last column in Format".to_string(),
        });
    }

    Ok(EventFormat {
        field_count: cols.len(),
        start_idx,
        end_idx,
        style_idx,
        text_idx,
    })
}

fn split_ass_fields(
    line: &str,
    field_count: usize,
    line_no: usize,
) -> Result<Vec<&str>, SubrenderError> {
    let mut fields = Vec::with_capacity(field_count);
    let mut rest = line;

    for _ in 0..field_count.saturating_sub(1) {
        let Some((head, tail)) = rest.split_once(',') else {
            return Err(SubrenderError::ParseError {
                line: line_no,
                message: format!(
                    "ASS Dialogue line has fewer than {field_count} comma-separated fields"
                ),
            });
        };
        fields.push(head);
        rest = tail;
    }
    fields.push(rest);
    Ok(fields)
}

fn parse_ass_timestamp(ts: &str, line_no: usize) -> Result<u64, SubrenderError> {
    // Format: H:MM:SS.cc (or .mmm / .d)
    let (hms, frac) = ts
        .split_once('.')
        .ok_or_else(|| SubrenderError::ParseError {
            line: line_no,
            message: format!("invalid ASS timestamp '{ts}': missing '.'"),
        })?;

    let mut parts = hms.split(':');
    let h_str = parts.next();
    let m_str = parts.next();
    let s_str = parts.next();
    if parts.next().is_some() {
        return Err(SubrenderError::ParseError {
            line: line_no,
            message: format!("invalid ASS timestamp '{ts}': too many ':' segments"),
        });
    }

    let (Some(h_str), Some(m_str), Some(s_str)) = (h_str, m_str, s_str) else {
        return Err(SubrenderError::ParseError {
            line: line_no,
            message: format!("invalid ASS timestamp '{ts}': expected H:MM:SS.cc"),
        });
    };

    let hours = parse_u64(h_str, line_no, "hours")?;
    let minutes = parse_u64(m_str, line_no, "minutes")?;
    let seconds = parse_u64(s_str, line_no, "seconds")?;

    if minutes >= 60 || seconds >= 60 {
        return Err(SubrenderError::ParseError {
            line: line_no,
            message: format!("out-of-range minutes or seconds in ASS timestamp '{ts}'"),
        });
    }

    if frac.is_empty() || frac.len() > 3 || !frac.bytes().all(|b| b.is_ascii_digit()) {
        return Err(SubrenderError::ParseError {
            line: line_no,
            message: format!("invalid fractional seconds '{frac}' in ASS timestamp '{ts}'"),
        });
    }
    let frac_val = parse_u64(frac, line_no, "fractional seconds")?;
    let millis = match frac.len() {
        1 => frac_val * 100,
        2 => frac_val * 10,
        3 => frac_val,
        _ => unreachable!(),
    };

    hours
        .checked_mul(3_600_000)
        .and_then(|v| v.checked_add(minutes * 60_000))
        .and_then(|v| v.checked_add(seconds * 1_000))
        .and_then(|v| v.checked_add(millis))
        .ok_or_else(|| SubrenderError::ParseError {
            line: line_no,
            message: format!("ASS timestamp overflow: '{ts}'"),
        })
}

fn parse_u64(s: &str, line_no: usize, field: &str) -> Result<u64, SubrenderError> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return Err(SubrenderError::ParseError {
            line: line_no,
            message: format!("invalid ASS {field} '{s}'"),
        });
    }
    s.parse::<u64>().map_err(|_| SubrenderError::ParseError {
        line: line_no,
        message: format!("ASS {field} overflow: '{s}'"),
    })
}

fn decode_ass_escapes(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.peek().copied() {
                Some('N') | Some('n') => {
                    chars.next();
                    out.push('\n');
                    continue;
                }
                Some('h') => {
                    chars.next();
                    out.push(' ');
                    continue;
                }
                _ => {}
            }
        }
        out.push(ch);
    }
    out
}

/// UTF-8 safe ASCII case-insensitive prefix strip: compares raw bytes first so
/// slicing `&s[prefix.len()..]` only happens when the matched prefix is pure ASCII
/// (and therefore guaranteed to end on a UTF-8 character boundary).
fn strip_ascii_prefix_ignore_case<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    debug_assert!(prefix.is_ascii());
    let head = s.as_bytes().get(..prefix.len())?;
    if head.eq_ignore_ascii_case(prefix.as_bytes()) {
        Some(&s[prefix.len()..])
    } else {
        None
    }
}
