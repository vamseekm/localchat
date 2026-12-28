use std::fmt::Write;

use crate::{
    attachments::{AttachmentKind, AttachmentSummary},
    chat::Role,
    export::{
        filename::{format_utc_timestamp, normalize_title, single_line},
        segments::ReplySegment,
    },
    mcp::{McpCallRecord, McpCallStatus},
    research::WebSource,
    sandbox::{PythonRunRecord, SandboxRunStatus},
    storage::{Conversation, StoredMessage},
};

/// Renders a saved [`Conversation`] into a clean Markdown (`.md`) document.
pub(super) fn render_markdown(conversation: &Conversation) -> String {
    let mut out = String::new();
    let title = normalize_title(&conversation.title);
    let updated = format_utc_timestamp(conversation.updated_at);

    // Document title and deterministic UTC timestamp header.
    let _ = writeln!(out, "# {title}");
    out.push('\n');
    let _ = writeln!(out, "Updated: {updated}");

    // Render each persisted turn separated by horizontal rules.
    for message in &conversation.messages {
        out.push_str("\n---\n\n");
        render_message(&mut out, message);
    }

    if !out.ends_with('\n') {
        out.push('\n');
    }
    out
}

/// Renders one user or assistant message in Markdown.
fn render_message(out: &mut String, message: &StoredMessage) {
    match message.role {
        Role::User => render_user_message(out, message),
        Role::Assistant => render_assistant_message(out, message),
    }
}

/// Renders a user turn with optional attachment metadata and verbatim user text.
fn render_user_message(out: &mut String, message: &StoredMessage) {
    out.push_str("## User\n");
    if !message.attachments.is_empty() {
        let items: Vec<String> = message
            .attachments
            .iter()
            .map(format_attachment_inline)
            .collect();
        let _ = writeln!(out, "\n**Attachments:** {}", items.join(", "));
    }
    let body = message.content.trim_end();
    if !body.is_empty() {
        out.push('\n');
        out.push_str(body);
        out.push('\n');
    }
}

/// Renders an assistant turn with optional weights label, ordered segments, and safe sources.
fn render_assistant_message(out: &mut String, message: &StoredMessage) {
    let weights_label = message
        .weights_name
        .as_deref()
        .map(single_line)
        .filter(|name| !name.is_empty());
    match weights_label {
        Some(name) => {
            let _ = writeln!(out, "## Assistant ({name})");
        }
        None => {
            out.push_str("## Assistant\n");
        }
    }

    // Render chronological thinking, Python run, MCP call, and Markdown answer segments.
    for segment in ReplySegment::parse_all(&message.content) {
        out.push('\n');
        match segment {
            ReplySegment::Thinking(text) => render_thinking(out, &text),
            ReplySegment::PythonRun(record) => render_python_run(out, &record),
            ReplySegment::McpCall(record) => render_mcp_call(out, &record),
            ReplySegment::Answer(text) => {
                out.push_str(text.trim_end());
                out.push('\n');
            }
        }
    }

    // Append strictly http(s) cited sources when present.
    let safe_sources = filter_safe_sources(&message.sources);
    if !safe_sources.is_empty() {
        out.push_str("\n### Sources\n\n");
        for (idx, (title, url)) in safe_sources.into_iter().enumerate() {
            let escaped_title = escape_md_link_label(&title);
            let encoded_url = encode_md_link_url(&url);
            let _ = writeln!(out, "{}. [{escaped_title}]({encoded_url})", idx + 1);
        }
    }
}

/// Renders one `<think>` reasoning block inside a collapsible `<details>` disclosure.
fn render_thinking(out: &mut String, text: &str) {
    let safe_body = escape_closing_details(text.trim());
    out.push_str("<details>\n<summary>Thinking</summary>\n\n");
    out.push_str(&safe_body);
    out.push_str("\n\n</details>\n");
}

/// Renders one `<python_run>` execution inside a collapsible `<details>` disclosure with dynamic
/// backtick fences, combined output, separate error pane, truncation notice, and status fallback.
fn render_python_run(out: &mut String, record: &PythonRunRecord) {
    let summary = python_summary_label(record.status);
    let safe_code = escape_closing_details(record.code.trim_end());
    let code_fence = backtick_fence(&safe_code);

    let _ = writeln!(out, "<details>\n<summary>{summary}</summary>\n");
    let _ = writeln!(out, "{code_fence}python\n{safe_code}\n{code_fence}");

    // Combine stdout with a non-duplicate expression result on completed runs.
    let stdout = record.stdout.trim_end();
    let result = record
        .result
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let mut output_parts = Vec::new();
    if !stdout.is_empty() {
        output_parts.push(stdout);
    }
    if record.status == SandboxRunStatus::Completed
        && let Some(res) = result
        && res != stdout.trim()
    {
        output_parts.push(res);
    }

    let stderr = record.stderr.trim_end();
    if !output_parts.is_empty() {
        let joined = escape_closing_details(&output_parts.join("\n"));
        let fence = backtick_fence(&joined);
        let _ = writeln!(out, "\n**Output**\n\n{fence}\n{joined}\n{fence}");
    }
    if !stderr.is_empty() {
        let safe_err = escape_closing_details(stderr);
        let fence = backtick_fence(&safe_err);
        let _ = writeln!(out, "\n**Error**\n\n{fence}\n{safe_err}\n{fence}");
    }
    if record.truncated {
        out.push_str("\n_Output truncated._\n");
    }
    if output_parts.is_empty() && stderr.is_empty() && !record.truncated {
        let fallback = match record.status {
            SandboxRunStatus::Completed => "_No output._",
            SandboxRunStatus::Failed => "_Execution failed._",
            SandboxRunStatus::TimedOut => "_Execution timed out._",
            SandboxRunStatus::LimitExceeded => "_Execution resource limit exceeded._",
        };
        let _ = writeln!(out, "\n{fallback}");
    }
    out.push_str("\n</details>\n");
}

/// Renders one `<mcp_call>` tool execution inside a collapsible `<details>` disclosure.
fn render_mcp_call(out: &mut String, record: &McpCallRecord) {
    let summary = escape_summary_text(&mcp_summary_label(record));
    let pretty_args = format_pretty_json(&record.arguments_json);
    let safe_args = escape_closing_details(&pretty_args);
    let args_fence = backtick_fence(&safe_args);

    let _ = writeln!(out, "<details>\n<summary>{summary}</summary>\n");
    let _ = writeln!(
        out,
        "**Arguments**\n\n{args_fence}json\n{safe_args}\n{args_fence}"
    );

    let output = record.output.trim_end();
    let label = if record.status == McpCallStatus::Completed {
        "Output"
    } else {
        "Error"
    };
    if !output.is_empty() {
        let safe_output = escape_closing_details(output);
        let fence = backtick_fence(&safe_output);
        let _ = writeln!(out, "\n**{label}**\n\n{fence}\n{safe_output}\n{fence}");
    }
    if record.truncated {
        out.push_str("\n_Output truncated._\n");
    }
    if output.is_empty() && !record.truncated {
        let fallback = match record.status {
            McpCallStatus::Completed => "_No output._",
            McpCallStatus::Failed => "_Tool call failed._",
            McpCallStatus::TimedOut => "_Tool call timed out._",
        };
        let _ = writeln!(out, "\n{fallback}");
    }
    out.push_str("\n</details>\n");
}

/// Returns the plain-English disclosure summary title for a Python sandbox run status.
pub(super) fn python_summary_label(status: SandboxRunStatus) -> &'static str {
    match status {
        SandboxRunStatus::Completed => "Python run",
        SandboxRunStatus::Failed => "Python run (failed)",
        SandboxRunStatus::TimedOut => "Python run (timed out)",
        SandboxRunStatus::LimitExceeded => "Python run (limit exceeded)",
    }
}

/// Returns the plain-English disclosure summary title for an MCP tool call record.
pub(super) fn mcp_summary_label(record: &McpCallRecord) -> String {
    let server = single_line(&record.server_name);
    let tool = single_line(&record.tool_name);
    let suffix = match record.status {
        McpCallStatus::Completed => "",
        McpCallStatus::Failed => " (failed)",
        McpCallStatus::TimedOut => " (timed out)",
    };
    format!("MCP: {server} · {tool}{suffix}")
}

/// Pretty-prints valid JSON arguments, falling back to trimmed raw text or `"{}"`.
pub(super) fn format_pretty_json(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return "{}".to_string();
    }
    serde_json::from_str::<serde_json::Value>(trimmed)
        .and_then(|value| serde_json::to_string_pretty(&value))
        .unwrap_or_else(|_| trimmed.to_string())
}

/// Formats one attachment summary into concise inline metadata (for example `budget.csv (2.0 KB)`).
pub(super) fn format_attachment_inline(att: &AttachmentSummary) -> String {
    let name = single_line(&att.filename);
    let mut meta = vec![format_bytes(att.size_bytes)];
    if att.kind == AttachmentKind::Image
        && let (Some(width), Some(height)) = (att.image_width, att.image_height)
    {
        meta.push(format!("{width}x{height}"));
    } else if let Some(pages) = att.page_count {
        let unit = if pages == 1 { "page" } else { "pages" };
        meta.push(format!("{pages} {unit}"));
    }
    format!("{name} ({})", meta.join(", "))
}

/// Formats a byte count into compact human-readable units (`B`, `KB`, `MB`).
fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    if bytes < 1024 {
        format!("{bytes} B")
    } else if (bytes as f64) < MB {
        format!("{:.1} KB", (bytes as f64) / KB)
    } else {
        format!("{:.1} MB", (bytes as f64) / MB)
    }
}

/// Filters `sources` strictly to `http://` and `https://` URLs with normalized single-line titles.
pub(super) fn filter_safe_sources(sources: &[WebSource]) -> Vec<(String, String)> {
    sources
        .iter()
        .filter_map(|source| {
            let url = source.url.trim();
            if !is_safe_http_url(url) {
                return None;
            }
            let title = single_line(&source.title);
            let label = if title.is_empty() {
                url.to_string()
            } else {
                title
            };
            Some((label, url.to_string()))
        })
        .collect()
}

/// Returns `true` when `url` starts with `http://` or `https://` (case-insensitive) and has a
/// non-empty authority/path after the scheme.
pub(super) fn is_safe_http_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    (lower.starts_with("http://") && url.len() > 7)
        || (lower.starts_with("https://") && url.len() > 8)
}

/// Escapes `[` and `]` inside a Markdown link label so brackets never terminate the link early.
fn escape_md_link_label(title: &str) -> String {
    let mut out = String::with_capacity(title.len());
    for ch in title.chars() {
        match ch {
            '[' | ']' => {
                out.push('\\');
                out.push(ch);
            }
            _ => out.push(ch),
        }
    }
    out
}

/// Percent-encodes whitespace, `(`, `)`, `<`, and `>` in a Markdown link URL so links with
/// parentheses (such as Wikipedia articles) remain valid Markdown.
fn encode_md_link_url(url: &str) -> String {
    let mut out = String::with_capacity(url.len());
    for ch in url.chars() {
        match ch {
            '(' => out.push_str("%28"),
            ')' => out.push_str("%29"),
            '<' => out.push_str("%3C"),
            '>' => out.push_str("%3E"),
            c if c.is_whitespace() => {
                for byte in c.encode_utf8(&mut [0; 4]).as_bytes() {
                    let _ = write!(out, "%{byte:02X}");
                }
            }
            c => out.push(c),
        }
    }
    out
}

/// Computes a backtick fence string longer than the longest consecutive backtick run in `text`
/// (minimum 3 backticks).
fn backtick_fence(text: &str) -> String {
    let mut longest = 0usize;
    let mut current = 0usize;
    for byte in text.bytes() {
        if byte == b'`' {
            current += 1;
            if current > longest {
                longest = current;
            }
        } else {
            current = 0;
        }
    }
    "`".repeat(longest.max(2) + 1)
}

/// Escapes case-insensitive `</details>` tags as `&lt;/details>` (preserving original casing) so
/// embedded text never prematurely closes a Markdown `<details>` disclosure.
fn escape_closing_details(text: &str) -> String {
    const NEEDLE: &[u8] = b"</details>";
    let bytes = text.as_bytes();
    if bytes.len() < NEEDLE.len() {
        return text.to_string();
    }

    let mut out = String::with_capacity(text.len());
    let mut last = 0usize;
    let mut i = 0usize;
    while i + NEEDLE.len() <= bytes.len() {
        if bytes[i..i + NEEDLE.len()].eq_ignore_ascii_case(NEEDLE) {
            out.push_str(&text[last..i]);
            out.push_str("&lt;");
            out.push_str(&text[i + 1..i + NEEDLE.len()]);
            i += NEEDLE.len();
            last = i;
        } else {
            i += 1;
        }
    }
    out.push_str(&text[last..]);
    out
}

/// Escapes `<` and `>` inside an HTML `<summary>` line embedded in Markdown.
fn escape_summary_text(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}
