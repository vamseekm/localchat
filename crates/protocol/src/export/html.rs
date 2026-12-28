use std::fmt::Write;

use crate::{
    chat::Role,
    export::{
        filename::{format_utc_timestamp, normalize_title, single_line},
        markdown::{
            filter_safe_sources, format_attachment_inline, format_pretty_json, is_safe_http_url,
            mcp_summary_label, python_summary_label,
        },
        segments::ReplySegment,
        types::ExportMode,
    },
    mcp::{McpCallRecord, McpCallStatus},
    sandbox::{PythonRunRecord, SandboxRunStatus},
    storage::{Conversation, StoredMessage},
};

const EMBEDDED_CSS: &str = r#":root {
  color-scheme: light dark;
  --bg: #ffffff;
  --surface: #f7f7f7;
  --surface-deep: #efefef;
  --text: #161616;
  --muted: #5c5c5c;
  --border: #e3e3e3;
  --rail: #d4d4d4;
  --font-sans: 'IBM Plex Sans', -apple-system, BlinkMacSystemFont, 'Segoe UI', Roboto, Helvetica, Arial, sans-serif;
  --font-mono: ui-monospace, 'SF Mono', Menlo, Consolas, monospace;
}
@media (prefers-color-scheme: dark) {
  :root:not([data-print="true"]) {
    --bg: #191919;
    --surface: #161616;
    --surface-deep: #151515;
    --text: #ececec;
    --muted: #9a9a9a;
    --border: rgba(255, 255, 255, 0.08);
    --rail: #262626;
  }
}
html[data-print="true"] {
  color-scheme: light;
  --bg: #ffffff;
  --surface: #f8f8f8;
  --surface-deep: #f1f1f1;
  --text: #111111;
  --muted: #555555;
  --border: #dcdcdc;
  --rail: #cccccc;
}
*, *::before, *::after { box-sizing: border-box; }
html, body {
  margin: 0;
  padding: 0;
  background: var(--bg);
  color: var(--text);
  font-family: var(--font-sans);
  font-size: 14px;
  line-height: 1.65;
  -webkit-font-smoothing: antialiased;
}
main {
  max-width: 740px;
  margin: 0 auto;
  padding: 36px 28px 56px;
}
header {
  padding-bottom: 18px;
  border-bottom: 1px solid var(--border);
  margin-bottom: 24px;
}
h1 {
  margin: 0 0 6px;
  font-size: 22px;
  font-weight: 700;
  letter-spacing: -0.02em;
  line-height: 1.3;
}
.meta {
  margin: 0;
  font-size: 12.5px;
  color: var(--muted);
}
.turn {
  padding: 20px 0;
  border-bottom: 1px solid var(--border);
}
.turn:last-child { border-bottom: 0; }
.turn-role {
  margin: 0 0 10px;
  font-size: 12.5px;
  font-weight: 700;
  color: var(--muted);
}
.attachments {
  margin: 0 0 10px;
  font-size: 12.5px;
  color: var(--muted);
}
.user-body {
  margin: 0;
  white-space: pre-wrap;
  overflow-wrap: anywhere;
}
.disclosure {
  margin: 10px 0 14px;
  padding: 10px 14px;
  border: 1px solid var(--border);
  border-radius: 9px;
  background: var(--surface);
  break-inside: avoid;
}
.disclosure summary {
  cursor: pointer;
  font-size: 12.5px;
  font-weight: 600;
  color: var(--muted);
}
.disclosure-body {
  margin-top: 10px;
}
.thought-text {
  margin: 0;
  padding-left: 12px;
  border-left: 2px solid var(--rail);
  color: var(--muted);
  font-size: 13px;
  white-space: pre-wrap;
  overflow-wrap: anywhere;
}
.answer {
  display: flex;
  flex-direction: column;
  gap: 11px;
  overflow-wrap: anywhere;
}
.answer p {
  margin: 0;
  white-space: pre-wrap;
}
.answer h3, .answer h4, .answer h5 {
  margin: 6px 0 0;
  font-size: 15.5px;
  font-weight: 700;
  line-height: 1.35;
}
.answer h4, .answer h5 { font-size: 14px; }
.answer a {
  color: inherit;
  text-decoration: underline;
  text-underline-offset: 2px;
}
.answer code {
  font-family: var(--font-mono);
  font-size: 12.5px;
  background: var(--surface);
  border: 1px solid var(--border);
  padding: 1px 5px;
  border-radius: 5px;
}
.answer ul, .answer ol {
  margin: 0;
  padding-left: 22px;
  display: flex;
  flex-direction: column;
  gap: 5px;
}
.answer blockquote {
  margin: 0;
  padding: 2px 0 2px 14px;
  border-left: 2px solid var(--rail);
  color: var(--muted);
  white-space: pre-wrap;
}
.answer hr {
  width: 100%;
  height: 1px;
  border: 0;
  background: var(--border);
  margin: 4px 0;
}
.code-block {
  margin: 8px 0;
  border: 1px solid var(--border);
  border-radius: 9px;
  background: var(--surface);
  overflow: hidden;
  break-inside: avoid;
}
.code-head {
  padding: 6px 12px;
  background: var(--surface-deep);
  border-bottom: 1px solid var(--border);
  font-size: 12px;
  font-weight: 600;
  color: var(--muted);
}
.code-block pre {
  margin: 0;
  padding: 11px 13px;
  overflow-x: auto;
  font-family: var(--font-mono);
  font-size: 12.5px;
  line-height: 1.55;
  white-space: pre-wrap;
  overflow-wrap: anywhere;
}
.code-block pre code {
  background: none;
  border: 0;
  padding: 0;
  font-size: inherit;
}
.note {
  margin: 8px 0 0;
  font-size: 12.5px;
  font-style: italic;
  color: var(--muted);
}
.table-wrap {
  width: 100%;
  overflow-x: auto;
  border: 1px solid var(--border);
  border-radius: 9px;
  background: var(--surface);
  break-inside: avoid;
}
table {
  width: 100%;
  border-collapse: collapse;
  font-size: 12.5px;
}
th {
  text-align: left;
  font-weight: 600;
  color: var(--muted);
  background: var(--surface-deep);
  padding: 8px 12px;
}
td {
  padding: 8px 12px;
  border-top: 1px solid var(--border);
}
.sources {
  margin-top: 14px;
  padding-top: 12px;
  border-top: 1px solid var(--border);
}
.sources h3 {
  margin: 0 0 8px;
  font-size: 12.5px;
  font-weight: 700;
  color: var(--muted);
}
.sources ol {
  margin: 0;
  padding-left: 20px;
  display: flex;
  flex-direction: column;
  gap: 6px;
}
.sources li {
  font-size: 13px;
  break-inside: avoid;
}
.sources a {
  color: inherit;
  text-decoration: underline;
  text-underline-offset: 2px;
}
.source-url {
  display: none;
  font-size: 11.5px;
  color: var(--muted);
  overflow-wrap: anywhere;
}
html[data-print="true"] .source-url {
  display: block;
}
@media (max-width: 600px) {
  main {
    padding: 20px 16px 36px;
  }
}
@page {
  margin: 18mm 16mm;
}
@media print {
  :root, html, body {
    color-scheme: light;
    --bg: #ffffff;
    --surface: #f8f8f8;
    --surface-deep: #f1f1f1;
    --text: #111111;
    --muted: #555555;
    --border: #dcdcdc;
    --rail: #cccccc;
    background: #ffffff;
    color: #111111;
  }
  main {
    max-width: none;
    padding: 0;
  }
  .source-url {
    display: block;
  }
  .code-block, .disclosure, .sources li, .table-wrap {
    break-inside: avoid;
  }
}
"#;

/// Renders a saved [`Conversation`] into a self-contained UTF-8 HTML5 document with full XSS
/// escaping and zero raw HTML passthrough.
pub(super) fn render_html(conversation: &Conversation, mode: ExportMode) -> String {
    let title = normalize_title(&conversation.title);
    let updated = format_utc_timestamp(conversation.updated_at);
    let is_print = mode == ExportMode::Print;
    let html_open = if is_print {
        "<html lang=\"en\" data-print=\"true\">"
    } else {
        "<html lang=\"en\">"
    };

    let mut out = String::with_capacity(4096);
    let _ = writeln!(out, "<!DOCTYPE html>");
    let _ = writeln!(out, "{html_open}");
    out.push_str("<head>\n<meta charset=\"utf-8\">\n<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n<title>");
    push_escaped(&mut out, &title);
    out.push_str("</title>\n<style>\n");
    out.push_str(EMBEDDED_CSS);
    out.push_str("</style>\n</head>\n<body>\n<main>\n<header>\n<h1>");
    push_escaped(&mut out, &title);
    out.push_str("</h1>\n<p class=\"meta\">Updated: ");
    push_escaped(&mut out, &updated);
    out.push_str("</p>\n</header>\n");

    for message in &conversation.messages {
        render_turn_html(&mut out, message, is_print);
    }

    out.push_str("</main>\n</body>\n</html>\n");
    out
}

/// Renders one user or assistant turn as a semantic `<section class="turn">`.
fn render_turn_html(out: &mut String, message: &StoredMessage, is_print: bool) {
    out.push_str("<section class=\"turn\">\n<h2 class=\"turn-role\">");
    match message.role {
        Role::User => out.push_str("User"),
        Role::Assistant => {
            let weights_label = message
                .weights_name
                .as_deref()
                .map(single_line)
                .filter(|name| !name.is_empty());
            match weights_label {
                Some(name) => {
                    out.push_str("Assistant (");
                    push_escaped(out, &name);
                    out.push(')');
                }
                None => out.push_str("Assistant"),
            }
        }
    }
    out.push_str("</h2>\n");

    match message.role {
        Role::User => {
            if !message.attachments.is_empty() {
                let items: Vec<String> = message
                    .attachments
                    .iter()
                    .map(format_attachment_inline)
                    .collect();
                out.push_str("<p class=\"attachments\"><strong>Attachments:</strong> ");
                push_escaped(out, &items.join(", "));
                out.push_str("</p>\n");
            }
            let body = message.content.trim_end();
            if !body.is_empty() {
                out.push_str("<p class=\"user-body\">");
                push_escaped(out, body);
                out.push_str("</p>\n");
            }
        }
        Role::Assistant => {
            for segment in ReplySegment::parse_all(&message.content) {
                match segment {
                    ReplySegment::Thinking(text) => render_thinking_html(out, &text, is_print),
                    ReplySegment::PythonRun(record) => {
                        render_python_run_html(out, &record, is_print);
                    }
                    ReplySegment::McpCall(record) => render_mcp_call_html(out, &record, is_print),
                    ReplySegment::Answer(text) => {
                        out.push_str("<div class=\"answer\">\n");
                        render_markdown_html(out, text.trim_end());
                        out.push_str("</div>\n");
                    }
                }
            }

            let safe_sources = filter_safe_sources(&message.sources);
            if !safe_sources.is_empty() {
                out.push_str("<div class=\"sources\">\n<h3>Sources</h3>\n<ol>\n");
                for (title, url) in safe_sources {
                    out.push_str("<li><a href=\"");
                    push_escaped(out, &url);
                    out.push_str("\" target=\"_blank\" rel=\"noreferrer noopener\">");
                    push_escaped(out, &title);
                    out.push_str("</a><span class=\"source-url\">");
                    push_escaped(out, &url);
                    out.push_str("</span></li>\n");
                }
                out.push_str("</ol>\n</div>\n");
            }
        }
    }

    out.push_str("</section>\n");
}

/// Opens a `<details class="disclosure">` element, adding `open` in print mode.
fn open_disclosure(out: &mut String, summary: &str, is_print: bool) {
    if is_print {
        out.push_str("<details class=\"disclosure\" open>\n<summary>");
    } else {
        out.push_str("<details class=\"disclosure\">\n<summary>");
    }
    push_escaped(out, summary);
    out.push_str("</summary>\n<div class=\"disclosure-body\">\n");
}

/// Renders one `<think>` reasoning block in HTML.
fn render_thinking_html(out: &mut String, text: &str, is_print: bool) {
    open_disclosure(out, "Thinking", is_print);
    out.push_str("<p class=\"thought-text\">");
    push_escaped(out, text.trim());
    out.push_str("</p>\n</div>\n</details>\n");
}

/// Renders one `<python_run>` record in HTML with escaped code, output, error, and status fallback.
fn render_python_run_html(out: &mut String, record: &PythonRunRecord, is_print: bool) {
    open_disclosure(out, python_summary_label(record.status), is_print);
    render_code_card(out, "python", record.code.trim_end());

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
        render_code_card(out, "Output", &output_parts.join("\n"));
    }
    if !stderr.is_empty() {
        render_code_card(out, "Error", stderr);
    }
    if record.truncated {
        out.push_str("<p class=\"note\">Output truncated.</p>\n");
    }
    if output_parts.is_empty() && stderr.is_empty() && !record.truncated {
        let fallback = match record.status {
            SandboxRunStatus::Completed => "No output.",
            SandboxRunStatus::Failed => "Execution failed.",
            SandboxRunStatus::TimedOut => "Execution timed out.",
            SandboxRunStatus::LimitExceeded => "Execution resource limit exceeded.",
        };
        let _ = writeln!(out, "<p class=\"note\">{fallback}</p>");
    }
    out.push_str("</div>\n</details>\n");
}

/// Renders one `<mcp_call>` record in HTML with escaped JSON arguments and output/error pane.
fn render_mcp_call_html(out: &mut String, record: &McpCallRecord, is_print: bool) {
    open_disclosure(out, &mcp_summary_label(record), is_print);
    render_code_card(
        out,
        "Arguments",
        &format_pretty_json(&record.arguments_json),
    );

    let output = record.output.trim_end();
    let label = if record.status == McpCallStatus::Completed {
        "Output"
    } else {
        "Error"
    };
    if !output.is_empty() {
        render_code_card(out, label, output);
    }
    if record.truncated {
        out.push_str("<p class=\"note\">Output truncated.</p>\n");
    }
    if output.is_empty() && !record.truncated {
        let fallback = match record.status {
            McpCallStatus::Completed => "No output.",
            McpCallStatus::Failed => "Tool call failed.",
            McpCallStatus::TimedOut => "Tool call timed out.",
        };
        let _ = writeln!(out, "<p class=\"note\">{fallback}</p>");
    }
    out.push_str("</div>\n</details>\n");
}

/// Renders a single labeled `<div class="code-block">` with HTML-escaped code text.
fn render_code_card(out: &mut String, label: &str, body: &str) {
    out.push_str("<div class=\"code-block\">\n<div class=\"code-head\">");
    push_escaped(out, if label.is_empty() { "code" } else { label });
    out.push_str("</div>\n<pre><code>");
    push_escaped(out, body);
    out.push_str("</code></pre>\n</div>\n");
}

/// Converts a Markdown answer string into safe, escaped HTML blocks matching the subset supported
/// by the browser Markdown parser (`web/src/lib/chat/markdown.js`).
fn render_markdown_html(out: &mut String, source: &str) {
    if source.is_empty() {
        return;
    }
    let normalized = source.replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<&str> = normalized.split('\n').collect();
    let mut i = 0;

    while i < lines.len() {
        let line = lines[i];
        if line.trim().is_empty() {
            i += 1;
            continue;
        }

        // Fenced code blocks consume lines verbatim until a matching closing fence or EOF.
        if let Some((fence_char, fence_len, lang)) = parse_fence_open(line) {
            i += 1;
            let mut body = Vec::new();
            while i < lines.len() && !is_fence_close(lines[i], fence_char, fence_len) {
                body.push(lines[i]);
                i += 1;
            }
            if i < lines.len() {
                i += 1;
            }
            render_code_card(out, lang, &body.join("\n"));
            continue;
        }

        // Headings map inside `.answer` to h3..h5 so document title (h1) and turn roles (h2) stay
        // hierarchically sound.
        if let Some((level, text)) = parse_heading(line) {
            let tag = match level {
                1 => "h3",
                2 => "h4",
                _ => "h5",
            };
            let _ = write!(out, "<{tag}>");
            render_inline_html(out, text);
            let _ = writeln!(out, "</{tag}>");
            i += 1;
            continue;
        }

        if is_rule_line(line) {
            out.push_str("<hr>\n");
            i += 1;
            continue;
        }

        // Pipe tables require a valid separator row immediately below the header row.
        if i + 1 < lines.len() && line.contains('|') && is_table_separator(lines[i + 1]) {
            let headers = split_table_row(line);
            i += 2;
            out.push_str("<div class=\"table-wrap\">\n<table>\n<thead>\n<tr>");
            for cell in &headers {
                out.push_str("<th>");
                render_inline_html(out, cell);
                out.push_str("</th>");
            }
            out.push_str("</tr>\n</thead>\n<tbody>\n");
            while i < lines.len() && !lines[i].trim().is_empty() && lines[i].contains('|') {
                let mut cells = split_table_row(lines[i]);
                cells.resize(headers.len(), String::new());
                out.push_str("<tr>");
                for cell in cells.iter().take(headers.len()) {
                    out.push_str("<td>");
                    render_inline_html(out, cell);
                    out.push_str("</td>");
                }
                out.push_str("</tr>\n");
                i += 1;
            }
            out.push_str("</tbody>\n</table>\n</div>\n");
            continue;
        }

        // Blockquotes group consecutive `>` lines.
        if let Some(first_quote) = strip_quote_prefix(line) {
            let mut quote_lines = vec![first_quote];
            i += 1;
            while i < lines.len() {
                let Some(next_quote) = strip_quote_prefix(lines[i]) else {
                    break;
                };
                quote_lines.push(next_quote);
                i += 1;
            }
            out.push_str("<blockquote>");
            render_inline_html(out, &quote_lines.join("\n"));
            out.push_str("</blockquote>\n");
            continue;
        }

        // Unordered or ordered lists group consecutive items of the same list kind.
        if let Some(first_item) = strip_unordered_item(line) {
            out.push_str("<ul>\n");
            out.push_str("<li>");
            render_inline_html(out, first_item);
            out.push_str("</li>\n");
            i += 1;
            while i < lines.len() {
                let Some(item) = strip_unordered_item(lines[i]) else {
                    break;
                };
                out.push_str("<li>");
                render_inline_html(out, item);
                out.push_str("</li>\n");
                i += 1;
            }
            out.push_str("</ul>\n");
            continue;
        }

        if let Some(first_item) = strip_ordered_item(line) {
            out.push_str("<ol>\n");
            out.push_str("<li>");
            render_inline_html(out, first_item);
            out.push_str("</li>\n");
            i += 1;
            while i < lines.len() {
                let Some(item) = strip_ordered_item(lines[i]) else {
                    break;
                };
                out.push_str("<li>");
                render_inline_html(out, item);
                out.push_str("</li>\n");
                i += 1;
            }
            out.push_str("</ol>\n");
            continue;
        }

        // Contiguous plain lines join into a single paragraph.
        let mut para = vec![line];
        i += 1;
        while i < lines.len() && !starts_block(&lines, i) {
            para.push(lines[i]);
            i += 1;
        }
        out.push_str("<p>");
        render_inline_html(out, &para.join("\n"));
        out.push_str("</p>\n");
    }
}

/// Renders inline Markdown formatting (code, safe http(s) links, strong, strike, em) while
/// HTML-escaping every literal text character and attribute value.
fn render_inline_html(out: &mut String, source: &str) {
    let bytes = source.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        // Inline code spans protect inner punctuation from further formatting.
        if bytes[i] == b'`'
            && let Some(rel_end) = source[i + 1..].find('`')
            && rel_end > 0
        {
            out.push_str("<code>");
            push_escaped(out, &source[i + 1..i + 1 + rel_end]);
            out.push_str("</code>");
            i = i + 2 + rel_end;
            continue;
        }

        // Only allow explicit http:// and https:// links without whitespace.
        if bytes[i] == b'['
            && let Some((label, href, next_idx)) = parse_safe_inline_link(source, i)
        {
            out.push_str("<a href=\"");
            push_escaped(out, href);
            out.push_str("\" target=\"_blank\" rel=\"noreferrer noopener\">");
            push_escaped(out, label);
            out.push_str("</a>");
            i = next_idx;
            continue;
        }

        // Two-character delimiters (**strong**, ~~strike~~) precede single-char emphasis.
        if source[i..].starts_with("**")
            && let Some(rel_end) = source[i + 2..].find("**")
            && rel_end > 0
        {
            out.push_str("<strong>");
            push_escaped(out, &source[i + 2..i + 2 + rel_end]);
            out.push_str("</strong>");
            i = i + 4 + rel_end;
            continue;
        }

        if source[i..].starts_with("~~")
            && let Some(rel_end) = source[i + 2..].find("~~")
            && rel_end > 0
        {
            out.push_str("<del>");
            push_escaped(out, &source[i + 2..i + 2 + rel_end]);
            out.push_str("</del>");
            i = i + 4 + rel_end;
            continue;
        }

        if bytes[i] == b'*'
            && i + 1 < bytes.len()
            && !matches!(bytes[i + 1], b'*' | b' ')
            && let Some(rel_end) = source[i + 1..].find('*')
            && rel_end > 0
            && bytes[i + rel_end] != b' '
        {
            out.push_str("<em>");
            push_escaped(out, &source[i + 1..i + 1 + rel_end]);
            out.push_str("</em>");
            i = i + 2 + rel_end;
            continue;
        }

        let ch = source[i..].chars().next().unwrap_or(' ');
        push_escaped_char(out, ch);
        i += ch.len_utf8();
    }
}

/// Parses `[label](https://...)` starting at byte offset `start`, allowing balanced nested
/// parentheses inside URLs and rejecting any non-http(s) or whitespace-containing URL.
fn parse_safe_inline_link(source: &str, start: usize) -> Option<(&str, &str, usize)> {
    let close_label_rel = source[start + 1..].find(']')?;
    if close_label_rel == 0 {
        return None;
    }
    let close_label = start + 1 + close_label_rel;
    if !source[close_label + 1..].starts_with('(') {
        return None;
    }
    let href_start = close_label + 2;
    let mut depth = 0usize;
    let mut close_href = None;
    for (offset, ch) in source[href_start..].char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => {
                if depth == 0 {
                    close_href = Some(href_start + offset);
                    break;
                }
                depth -= 1;
            }
            _ => {}
        }
    }
    let close_href = close_href?;
    let href = source[href_start..close_href].trim();
    if !is_safe_http_url(href) || href.chars().any(char::is_whitespace) {
        return None;
    }
    Some((&source[start + 1..close_label], href, close_href + 1))
}

/// Strips up to 3 leading spaces from `line`.
fn strip_up_to_three_spaces(line: &str) -> &str {
    let mut rest = line;
    for _ in 0..3 {
        if let Some(next) = rest.strip_prefix(' ') {
            rest = next;
        } else {
            break;
        }
    }
    rest
}

/// Parses a fenced code opening line (` ```lang ` or `~~~lang`).
fn parse_fence_open(line: &str) -> Option<(u8, usize, &str)> {
    let rest = strip_up_to_three_spaces(line);
    let first = *rest.as_bytes().first()?;
    if !matches!(first, b'`' | b'~') {
        return None;
    }
    let count = rest.bytes().take_while(|&b| b == first).count();
    if count < 3 {
        return None;
    }
    let lang = rest[count..].split_whitespace().next().unwrap_or("");
    Some((first, count, lang))
}

/// Returns `true` when `line` closes a fenced code block of `fence_char` and length `>= fence_len`.
fn is_fence_close(line: &str, fence_char: u8, fence_len: usize) -> bool {
    let rest = strip_up_to_three_spaces(line);
    let count = rest.bytes().take_while(|&b| b == fence_char).count();
    count >= fence_len && rest[count..].trim().is_empty()
}

/// Parses an ATX heading line (`#`..`######` followed by whitespace).
fn parse_heading(line: &str) -> Option<(usize, &str)> {
    let rest = strip_up_to_three_spaces(line);
    let hashes = rest.bytes().take_while(|&b| b == b'#').count();
    if !(1..=6).contains(&hashes) {
        return None;
    }
    let after = &rest[hashes..];
    if !after.starts_with([' ', '\t']) {
        return None;
    }
    let text = after.trim().trim_end_matches('#').trim();
    if text.is_empty() {
        None
    } else {
        Some((hashes, text))
    }
}

/// Returns `true` when `line` is a Markdown horizontal rule (`---`, `***`, or `___`).
fn is_rule_line(line: &str) -> bool {
    let rest = strip_up_to_three_spaces(line).trim();
    let Some(first) = rest.bytes().next() else {
        return false;
    };
    if !matches!(first, b'-' | b'*' | b'_') {
        return false;
    }
    let mut count = 0usize;
    for b in rest.bytes() {
        if b == first {
            count += 1;
        } else if !b.is_ascii_whitespace() {
            return false;
        }
    }
    count >= 3
}

/// Returns `true` when `line` is a valid Markdown pipe-table separator row.
fn is_table_separator(line: &str) -> bool {
    let trimmed = line.trim();
    if !trimmed.contains('|') {
        return false;
    }
    let inner = trimmed
        .strip_prefix('|')
        .unwrap_or(trimmed)
        .strip_suffix('|')
        .unwrap_or(trimmed);
    let cells: Vec<&str> = inner.split('|').collect();
    if cells.len() < 2 {
        return false;
    }
    cells.iter().all(|cell| {
        let c = cell.trim();
        let core = c
            .strip_prefix(':')
            .unwrap_or(c)
            .strip_suffix(':')
            .unwrap_or(c);
        core.len() >= 3 && core.bytes().all(|b| b == b'-')
    })
}

/// Splits one pipe-table row into trimmed cells, preserving escaped `\|`.
fn split_table_row(line: &str) -> Vec<String> {
    let trimmed = line.trim();
    let inner = trimmed
        .strip_prefix('|')
        .unwrap_or(trimmed)
        .strip_suffix('|')
        .unwrap_or(trimmed);
    let mut cells = Vec::new();
    let mut current = String::new();
    let mut chars = inner.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\' && chars.peek() == Some(&'|') {
            current.push('|');
            chars.next();
        } else if ch == '|' {
            cells.push(current.trim().to_string());
            current.clear();
        } else {
            current.push(ch);
        }
    }
    cells.push(current.trim().to_string());
    cells
}

/// Strips a blockquote prefix (`>` + optional single space) from `line`.
fn strip_quote_prefix(line: &str) -> Option<&str> {
    let rest = strip_up_to_three_spaces(line);
    let after = rest.strip_prefix('>')?;
    Some(after.strip_prefix(' ').unwrap_or(after))
}

/// Strips an unordered list bullet (`- `, `* `, or `+ `) from `line`.
fn strip_unordered_item(line: &str) -> Option<&str> {
    let rest = strip_up_to_three_spaces(line);
    let bytes = rest.as_bytes();
    if bytes.len() < 2 || !matches!(bytes[0], b'-' | b'*' | b'+') {
        return None;
    }
    let after = &rest[1..];
    if !after.starts_with([' ', '\t']) {
        return None;
    }
    let trimmed = after.trim_start();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

/// Strips an ordered list marker (`1. `) from `line`.
fn strip_ordered_item(line: &str) -> Option<&str> {
    let rest = strip_up_to_three_spaces(line);
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    if digits == 0 {
        return None;
    }
    let after = rest[digits..].strip_prefix('.')?;
    if !after.starts_with([' ', '\t']) {
        return None;
    }
    let trimmed = after.trim_start();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

/// Returns `true` when `lines[index]` opens a block element terminating a plain paragraph.
fn starts_block(lines: &[&str], index: usize) -> bool {
    let line = lines[index];
    if line.trim().is_empty() {
        return true;
    }
    if parse_fence_open(line).is_some()
        || parse_heading(line).is_some()
        || is_rule_line(line)
        || strip_quote_prefix(line).is_some()
        || strip_unordered_item(line).is_some()
        || strip_ordered_item(line).is_some()
    {
        return true;
    }
    index + 1 < lines.len() && line.contains('|') && is_table_separator(lines[index + 1])
}

/// Appends HTML-escaped `text` onto `out`.
fn push_escaped(out: &mut String, text: &str) {
    for ch in text.chars() {
        push_escaped_char(out, ch);
    }
}

/// Appends one HTML-escaped character onto `out`.
fn push_escaped_char(out: &mut String, ch: char) {
    match ch {
        '&' => out.push_str("&amp;"),
        '<' => out.push_str("&lt;"),
        '>' => out.push_str("&gt;"),
        '"' => out.push_str("&quot;"),
        '\'' => out.push_str("&#39;"),
        other => out.push(other),
    }
}
