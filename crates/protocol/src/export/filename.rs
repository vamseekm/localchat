use std::fmt::Write;

use crate::{export::types::ExportFormat, storage::DEFAULT_CONVERSATION_TITLE};

const MAX_FILENAME_STEM_CHARS: usize = 64;
const FALLBACK_STEM: &str = "conversation";

/// Formats a Unix timestamp in milliseconds as deterministic UTC `YYYY-MM-DD HH:MM UTC` using pure
/// integer civil-date arithmetic (no external date crate or OS clock dependency).
pub(super) fn format_utc_timestamp(unix_ms: i64) -> String {
    let secs = i128::from(unix_ms).div_euclid(1_000);
    let days = secs.div_euclid(86_400);
    let secs_of_day = secs.rem_euclid(86_400);
    let hour = secs_of_day / 3_600;
    let minute = (secs_of_day % 3_600) / 60;

    // Howard Hinnant's proleptic Gregorian civil-from-days conversion.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { y + 1 } else { y };

    format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02} UTC")
}

/// Normalizes a conversation title onto a single trimmed line, falling back to `"New chat"` when
/// empty or whitespace-only.
pub(super) fn normalize_title(raw: &str) -> String {
    let normalized = single_line(raw);
    if normalized.is_empty() {
        DEFAULT_CONVERSATION_TITLE.to_string()
    } else {
        normalized
    }
}

/// Collapses runs of whitespace and control characters onto one trimmed single-line string.
pub(super) fn single_line(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut pending_space = false;
    for ch in raw.chars() {
        if ch.is_control() || ch.is_whitespace() {
            if !out.is_empty() {
                pending_space = true;
            }
        } else {
            if pending_space {
                out.push(' ');
                pending_space = false;
            }
            out.push(ch);
        }
    }
    out
}

/// Builds a sanitized download filename and RFC 6266 + RFC 5987 `Content-Disposition` header value.
///
/// The quoted `filename="..."` parameter is always a strict lowercase ASCII slug (`[a-z0-9-]`, max
/// 64 chars, no leading dots, path separators, control characters, or Windows reserved names),
/// while `filename*=UTF-8''...` preserves safe Unicode letters when present and matches the ASCII
/// slug identically for ASCII titles.
pub(super) fn build_download_headers(title: &str, format: ExportFormat) -> (String, String) {
    let ext = format.extension();
    let ascii_stem = sanitize_stem(title, true);
    let unicode_stem = sanitize_stem(title, false);
    let ascii_name = format!("{ascii_stem}.{ext}");
    let display_name = format!("{unicode_stem}.{ext}");
    let encoded_utf8 = percent_encode_rfc5987(&display_name);
    let disposition =
        format!("attachment; filename=\"{ascii_name}\"; filename*=UTF-8''{encoded_utf8}");
    (display_name, disposition)
}

/// Sanitizes `title` into a safe slug stem (ASCII-only when `ascii_only` is `true`, or
/// Unicode-preserving otherwise), capping at 64 chars and falling back to `"conversation"` for
/// empty or Windows-reserved device names.
fn sanitize_stem(title: &str, ascii_only: bool) -> String {
    let mut stem = String::new();
    let mut count = 0usize;
    let mut pending_dash = false;

    for ch in title.chars() {
        let keep = if ascii_only {
            ch.is_ascii_alphanumeric()
        } else {
            ch.is_alphanumeric() && !ch.is_control()
        };

        if keep {
            if pending_dash && !stem.is_empty() {
                if count + 1 >= MAX_FILENAME_STEM_CHARS {
                    break;
                }
                stem.push('-');
                count += 1;
                pending_dash = false;
            }
            for lower in ch.to_lowercase() {
                if count >= MAX_FILENAME_STEM_CHARS {
                    break;
                }
                stem.push(lower);
                count += 1;
            }
            if count >= MAX_FILENAME_STEM_CHARS {
                break;
            }
        } else if !stem.is_empty() {
            pending_dash = true;
        }
    }

    while stem.ends_with('-') {
        stem.pop();
    }
    if stem.is_empty() || is_windows_reserved_name(&stem) {
        FALLBACK_STEM.to_string()
    } else {
        stem
    }
}

/// Returns `true` when `stem` matches a Windows reserved device name (`con`, `prn`, `aux`, `nul`,
/// `com1`..`com9`, or `lpt1`..`lpt9`, case-insensitive).
fn is_windows_reserved_name(stem: &str) -> bool {
    let lower = stem.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "con"
            | "prn"
            | "aux"
            | "nul"
            | "com1"
            | "com2"
            | "com3"
            | "com4"
            | "com5"
            | "com6"
            | "com7"
            | "com8"
            | "com9"
            | "lpt1"
            | "lpt2"
            | "lpt3"
            | "lpt4"
            | "lpt5"
            | "lpt6"
            | "lpt7"
            | "lpt8"
            | "lpt9"
    )
}

/// Percent-encodes UTF-8 `input` per RFC 5987 `attr-char` rules for `filename*=UTF-8''...`.
fn percent_encode_rfc5987(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        let is_attr_char = byte.is_ascii_alphanumeric()
            || matches!(
                byte,
                b'!' | b'#' | b'$' | b'&' | b'+' | b'-' | b'.' | b'^' | b'_' | b'`' | b'|' | b'~'
            );
        if is_attr_char {
            out.push(char::from(byte));
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}
