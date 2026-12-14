use url::Url;

use crate::client::SearchResult;

/// Detects whether a DuckDuckGo HTML response is an anti-bot challenge page.
pub(crate) fn is_duckduckgo_challenge(html: &str) -> bool {
    let lower = html.to_ascii_lowercase();
    lower.contains("anomaly-modal")
        || lower.contains("bots use duckduckgo")
        || lower.contains("challenge-form")
}

/// Extracts search results from a DuckDuckGo HTML (`html.duckduckgo.com/html/`) response.
///
/// Unwraps DuckDuckGo redirect URLs (`uddg=` query parameter), decodes HTML entities, and caps
/// output to `max_results` unique entries.
pub(crate) fn parse_duckduckgo_html(html: &str, max_results: usize) -> Vec<SearchResult> {
    if max_results == 0 || is_duckduckgo_challenge(html) {
        return Vec::new();
    }

    let mut results = Vec::new();
    let mut cursor = 0;

    // Scan each anchor carrying the DuckDuckGo `result__a` class and pair it with its nearby snippet.
    while results.len() < max_results {
        let Some(class_pos) = find_from(html, cursor, "result__a") else {
            break;
        };
        let Some(tag_start) = html[..class_pos].rfind("<a") else {
            cursor = class_pos + 9;
            continue;
        };
        let Some(tag_end_rel) = html[tag_start..].find('>') else {
            break;
        };
        let open_tag = &html[tag_start..tag_start + tag_end_rel + 1];
        let body_start = tag_start + tag_end_rel + 1;
        let Some(close_rel) = find_ascii_case_insensitive(&html[body_start..], "</a>") else {
            break;
        };
        let title_raw = &html[body_start..body_start + close_rel];
        cursor = body_start + close_rel + 4;

        let Some(href) = extract_attribute(open_tag, "href") else {
            continue;
        };
        let Some(url) = unwrap_duckduckgo_url(&href) else {
            continue;
        };
        let title = collapse_whitespace(&decode_entities(&strip_tags(title_raw)));
        if title.is_empty() {
            continue;
        }

        // Look ahead only up to the next `result__a` anchor so snippets stay matched to their link.
        let lookahead_end = find_from(html, cursor, "result__a").unwrap_or(html.len());
        let snippet = extract_ddg_snippet(&html[cursor..lookahead_end]);

        results.push(SearchResult {
            title,
            url,
            snippet,
        });
    }

    results
}

/// Extracts the `<title>` element text from an HTML document, decoded and normalized.
pub(crate) fn extract_title(html: &str) -> Option<String> {
    let start = find_ascii_case_insensitive(html, "<title")?;
    let after_open = html[start..].find('>')? + start + 1;
    let end = find_ascii_case_insensitive(&html[after_open..], "</title>")? + after_open;
    let title = collapse_whitespace(&decode_entities(&strip_tags(&html[after_open..end])));
    (!title.is_empty()).then_some(title)
}

/// Extracts readable plain text from an HTML document, stripping scripts, styles, and chrome.
///
/// Preserves paragraph breaks from block-level HTML tags and truncates at `max_chars` on a clean
/// UTF-8 character boundary.
pub(crate) fn extract_readable_text(html: &str, max_chars: usize) -> String {
    // Strip HTML comments and non-content blocks (scripts, styles, navigation, and chrome).
    let without_comments = strip_delimited_blocks(html, "<!--", "-->");
    let mut cleaned = without_comments;
    for tag in [
        "script", "style", "noscript", "svg", "nav", "footer", "header", "aside", "template",
    ] {
        cleaned = strip_tag_blocks(&cleaned, tag);
    }

    // Convert tags to spaces or newlines depending on whether the tag creates a block boundary.
    let mut raw_text = String::with_capacity(cleaned.len().min(max_chars.saturating_mul(2)));
    let mut chars = cleaned.char_indices().peekable();
    while let Some((idx, ch)) = chars.next() {
        if ch != '<' {
            raw_text.push(ch);
            continue;
        }
        let tag_start = idx + 1;
        let mut tag_end = cleaned.len();
        for (end_idx, end_ch) in chars.by_ref() {
            if end_ch == '>' {
                tag_end = end_idx;
                break;
            }
        }
        let tag_body = cleaned[tag_start..tag_end].trim();
        let tag_name = tag_body
            .trim_start_matches('/')
            .split(|c: char| c.is_whitespace() || c == '/')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        if is_block_tag(&tag_name) {
            raw_text.push('\n');
        } else {
            raw_text.push(' ');
        }
    }

    // Decode HTML entities, collapse blank lines and spaces, and enforce the character budget.
    let decoded = decode_entities(&raw_text);
    let normalized = normalize_paragraphs(&decoded);
    truncate_chars(&normalized, max_chars)
}

/// Decodes common named and numeric HTML entities into UTF-8 characters.
pub(crate) fn decode_entities(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp + 1..];
        let Some(semi) = after.find(';').filter(|&pos| pos > 0 && pos <= 10) else {
            out.push('&');
            rest = after;
            continue;
        };
        let entity = &after[..semi];
        if let Some(decoded) = decode_single_entity(entity) {
            out.push_str(&decoded);
        } else {
            out.push('&');
            out.push_str(entity);
            out.push(';');
        }
        rest = &after[semi + 1..];
    }
    out.push_str(rest);
    out
}

/// Extracts the `result__snippet` text inside one DuckDuckGo HTML result slice.
fn extract_ddg_snippet(slice: &str) -> String {
    let Some(class_pos) = slice.find("result__snippet") else {
        return String::new();
    };
    let Some(tag_end_rel) = slice[class_pos..].find('>') else {
        return String::new();
    };
    let body_start = class_pos + tag_end_rel + 1;
    let body_end = find_ascii_case_insensitive(&slice[body_start..], "</a>")
        .or_else(|| find_ascii_case_insensitive(&slice[body_start..], "</div>"))
        .map(|rel| body_start + rel)
        .unwrap_or_else(|| slice.len().min(body_start + 600));
    collapse_whitespace(&decode_entities(&strip_tags(&slice[body_start..body_end])))
}

/// Resolves a DuckDuckGo `href` attribute, unwrapping `//duckduckgo.com/l/?uddg=...` redirects.
fn unwrap_duckduckgo_url(href: &str) -> Option<String> {
    let decoded_href = decode_entities(href.trim());
    let normalized = if decoded_href.starts_with("//") {
        format!("https:{decoded_href}")
    } else if decoded_href.starts_with('/') {
        format!("https://duckduckgo.com{decoded_href}")
    } else {
        decoded_href
    };

    let parsed = Url::parse(&normalized).ok()?;
    if parsed
        .host_str()
        .is_some_and(|h| h.ends_with("duckduckgo.com"))
        && let Some((_, target)) = parsed.query_pairs().find(|(k, _)| k == "uddg")
    {
        let target = target.trim().to_string();
        if target.starts_with("http://") || target.starts_with("https://") {
            return Some(target);
        }
    }

    matches!(parsed.scheme(), "http" | "https").then(|| parsed.to_string())
}

/// Extracts an HTML attribute value (double-quoted or single-quoted) from an opening tag slice.
fn extract_attribute(tag: &str, name: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let needle = format!("{name}=");
    let pos = lower.find(&needle)? + needle.len();
    let rest = tag[pos..].trim_start();
    let quote = rest.chars().next()?;
    if quote == '"' || quote == '\'' {
        let after = &rest[1..];
        let end = after.find(quote)?;
        Some(after[..end].to_string())
    } else {
        let end = rest
            .find(|c: char| c.is_whitespace() || c == '>')
            .unwrap_or(rest.len());
        Some(rest[..end].to_string())
    }
}

/// Removes all `<...>` markup tags from a short HTML fragment.
pub(crate) fn strip_tags(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut in_tag = false;
    for ch in input.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => {
                in_tag = false;
                out.push(' ');
            }
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out
}

/// Removes all occurrences of `<tag ...>...</tag>` blocks case-insensitively.
fn strip_tag_blocks(input: &str, tag: &str) -> String {
    let open = format!("<{tag}");
    let close = format!("</{tag}>");
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = find_ascii_case_insensitive(rest, &open) {
        out.push_str(&rest[..start]);
        let after_open = &rest[start + open.len()..];
        let valid_boundary = after_open
            .chars()
            .next()
            .is_none_or(|c| c.is_whitespace() || c == '>' || c == '/');
        if !valid_boundary {
            out.push_str(&rest[start..start + open.len()]);
            rest = after_open;
            continue;
        }
        if let Some(end_rel) = find_ascii_case_insensitive(after_open, &close) {
            rest = &after_open[end_rel + close.len()..];
        } else {
            return out;
        }
    }
    out.push_str(rest);
    out
}

/// Removes all segments enclosed between `open` and `close` delimiters.
fn strip_delimited_blocks(input: &str, open: &str, close: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find(open) {
        out.push_str(&rest[..start]);
        let after = &rest[start + open.len()..];
        if let Some(end) = after.find(close) {
            rest = &after[end + close.len()..];
        } else {
            return out;
        }
    }
    out.push_str(rest);
    out
}

/// Decodes a single HTML entity name or numeric code point without surrounding `&` / `;`.
fn decode_single_entity(entity: &str) -> Option<String> {
    match entity {
        "amp" => Some("&".to_string()),
        "lt" => Some("<".to_string()),
        "gt" => Some(">".to_string()),
        "quot" => Some("\"".to_string()),
        "apos" | "#39" | "#x27" | "#X27" => Some("'".to_string()),
        "nbsp" => Some(" ".to_string()),
        "ndash" => Some("-".to_string()),
        "mdash" => Some(" - ".to_string()),
        "hellip" => Some("...".to_string()),
        "rsquo" | "lsquo" => Some("'".to_string()),
        "rdquo" | "ldquo" => Some("\"".to_string()),
        _ => {
            let code = if let Some(hex) = entity
                .strip_prefix("#x")
                .or_else(|| entity.strip_prefix("#X"))
            {
                u32::from_str_radix(hex, 16).ok()?
            } else {
                let dec = entity.strip_prefix('#')?;
                dec.parse::<u32>().ok()?
            };
            char::from_u32(code).map(|c| c.to_string())
        }
    }
}

/// Returns `true` when an HTML tag name represents a block-level break.
fn is_block_tag(name: &str) -> bool {
    matches!(
        name,
        "p" | "div"
            | "br"
            | "li"
            | "ul"
            | "ol"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "tr"
            | "blockquote"
            | "pre"
            | "section"
            | "article"
            | "main"
            | "hr"
    )
}

/// Collapses runs of whitespace into single ASCII spaces and trims ends.
pub(crate) fn collapse_whitespace(input: &str) -> String {
    input.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Normalizes multi-line text into clean non-empty paragraphs separated by newlines.
fn normalize_paragraphs(input: &str) -> String {
    let mut lines = Vec::new();
    for line in input.lines() {
        let collapsed = collapse_whitespace(line);
        if !collapsed.is_empty() {
            lines.push(collapsed);
        }
    }
    lines.join("\n")
}

/// Truncates `text` to at most `max_chars` Unicode scalar values.
pub(crate) fn truncate_chars(text: &str, max_chars: usize) -> String {
    let mut iter = text.chars();
    let prefix: String = iter.by_ref().take(max_chars).collect();
    if iter.next().is_some() {
        format!("{}...", prefix.trim_end())
    } else {
        prefix
    }
}

/// Finds `needle` starting from byte offset `from` in `haystack`.
fn find_from(haystack: &str, from: usize, needle: &str) -> Option<usize> {
    haystack.get(from..)?.find(needle).map(|rel| from + rel)
}

/// Finds an ASCII needle case-insensitively inside `haystack`.
fn find_ascii_case_insensitive(haystack: &str, needle: &str) -> Option<usize> {
    if needle.is_empty() {
        return Some(0);
    }
    let needle_bytes: Vec<u8> = needle.bytes().map(|b| b.to_ascii_lowercase()).collect();
    haystack
        .as_bytes()
        .windows(needle_bytes.len())
        .position(|window| {
            window
                .iter()
                .zip(&needle_bytes)
                .all(|(a, b)| a.to_ascii_lowercase() == *b)
        })
}
