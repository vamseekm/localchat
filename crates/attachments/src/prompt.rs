//! KV-cache-friendly attachment prompt injection and structured previews for large data files.

use std::collections::HashMap;

use protocol::{ATTACHMENT_SANDBOX_DIR, AttachmentKind, InferenceImage, InferenceMessage, Role};

use crate::sandbox::SandboxAttachment;

/// Minimum per-message character budget allocated to injected attachments (`4,000` chars).
const MIN_MESSAGE_CHAR_BUDGET: usize = 4_000;

/// Maximum per-message character budget allocated to injected attachments (`256,000` chars).
const MAX_MESSAGE_CHAR_BUDGET: usize = 256_000;

/// Maximum raw JSON bytes parsed for lightweight top-level structure hints on truncated JSON files.
const MAX_JSON_INSPECT_BYTES: usize = 512 * 1024;

/// Attachment data supplied to [`AttachmentPrompt::inject_into_messages`] and
/// [`crate::SandboxProjection::build`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptAttachment {
    pub id: String,
    pub filename: String,
    pub kind: AttachmentKind,
    pub size_bytes: u64,
    pub page_count: Option<u32>,
    pub truncated: bool,
    pub content_text: String,
    pub content_blob: Option<Vec<u8>>,
}

/// One conversation message paired with its ordered attachments for prompt assembly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptMessage {
    pub role: Role,
    pub content: String,
    pub attachments: Vec<PromptAttachment>,
}

/// Formats persisted messages and attached files into prompt [`InferenceMessage`] turns without
/// mutating stored message text in SQLite.
pub struct AttachmentPrompt;

impl AttachmentPrompt {
    /// Injects `<attached_file ...>...</attached_file>` blocks after each message's user text and
    /// attaches image bytes onto [`InferenceMessage::User::images`] when `include_images` is true.
    ///
    /// When `include_images` is `false` (continuing a multimodal conversation on text-only
    /// weights), image bitmaps are omitted and replaced by a short plain placeholder note.
    ///
    /// The per-message text character budget depends strictly on `context_length` (never on turn
    /// index or whether Python is toggled on), ensuring historical user turns stay byte-identical
    /// across follow-up turns for `LlamaCppEngine` KV prefix reuse.
    pub fn inject_into_messages(
        messages: &[PromptMessage],
        sandbox_files: &[SandboxAttachment],
        context_length: u32,
        include_images: bool,
    ) -> Vec<InferenceMessage> {
        let sandbox_by_id: HashMap<&str, &str> = sandbox_files
            .iter()
            .map(|entry| (entry.attachment_id.as_str(), entry.path.as_str()))
            .collect();
        let message_budget = per_message_char_budget(context_length);

        messages
            .iter()
            .map(|msg| {
                if msg.role == Role::Assistant {
                    return InferenceMessage::Assistant {
                        content: msg.content.clone(),
                        tool_calls: Vec::new(),
                    };
                }
                if msg.attachments.is_empty() {
                    return InferenceMessage::User {
                        content: msg.content.clone(),
                        images: Vec::new(),
                    };
                }

                // Partition text/document attachments from binary image attachments.
                let mut text_atts: Vec<&PromptAttachment> = Vec::new();
                let mut image_atts: Vec<&PromptAttachment> = Vec::new();
                for att in &msg.attachments {
                    if att.kind.is_image() {
                        image_atts.push(att);
                    } else {
                        text_atts.push(att);
                    }
                }

                let mut blocks: Vec<String> = Vec::new();
                if !text_atts.is_empty() {
                    let safe_texts: Vec<String> = text_atts
                        .iter()
                        .map(|att| escape_closing_tag(&att.content_text))
                        .collect();
                    let budgets = distribute_budget(&safe_texts, message_budget);
                    for ((att, safe_text), char_budget) in
                        text_atts.iter().zip(safe_texts.iter()).zip(budgets)
                    {
                        let sandbox_path = sandbox_by_id.get(att.id.as_str()).copied();
                        blocks.push(render_attachment_block(
                            att,
                            safe_text,
                            sandbox_path,
                            char_budget,
                        ));
                    }
                }

                let mut images: Vec<InferenceImage> = Vec::new();
                for att in &image_atts {
                    if include_images {
                        if let Some(bytes) = att.content_blob.as_ref()
                            && !bytes.is_empty()
                        {
                            images.push(InferenceImage {
                                id: att.id.clone(),
                                bytes: bytes.clone(),
                            });
                        }
                    } else {
                        blocks.push(format!(
                            "[Attached image omitted: {} (current weights do not support vision)]",
                            att.filename
                        ));
                    }
                }

                let content = if blocks.is_empty() {
                    msg.content.clone()
                } else {
                    let lead = if msg.content.trim().is_empty() {
                        if !text_atts.is_empty() {
                            attachment_only_lead(&text_atts)
                        } else {
                            String::new()
                        }
                    } else {
                        msg.content.clone()
                    };
                    if lead.is_empty() {
                        blocks.join("\n\n")
                    } else {
                        format!("{lead}\n\n{}", blocks.join("\n\n"))
                    }
                };

                InferenceMessage::User { content, images }
            })
            .collect()
    }

    /// Builds one concise system-prompt note telling local weights about read-only data files
    /// available under [`ATTACHMENT_SANDBOX_DIR`] when Python execution is enabled.
    ///
    /// Returns `None` when `sandbox_files` is empty.
    pub fn sandbox_system_note(sandbox_files: &[SandboxAttachment]) -> Option<String> {
        let first = sandbox_files.first()?;
        let listed = sandbox_files
            .iter()
            .map(|file| file.path.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        Some(format!(
            "Read-only attached data files are available in the Python sandbox under {ATTACHMENT_SANDBOX_DIR}/ \
             (use open('{}'), csv.DictReader, json.load, or os.listdir('{ATTACHMENT_SANDBOX_DIR}')): {listed}.",
            first.path
        ))
    }
}

/// Computes a deterministic per-message character budget derived solely from `context_length`.
fn per_message_char_budget(context_length: u32) -> usize {
    let scaled = usize::try_from((u64::from(context_length) * 3) / 2).unwrap_or(usize::MAX);
    scaled.clamp(MIN_MESSAGE_CHAR_BUDGET, MAX_MESSAGE_CHAR_BUDGET)
}

/// Distributes `total_budget` characters fairly across `safe_texts` in deterministic order so
/// small files are included in full before capping larger siblings.
fn distribute_budget(safe_texts: &[String], total_budget: usize) -> Vec<usize> {
    let count = safe_texts.len();
    if count == 0 {
        return Vec::new();
    }

    let lengths: Vec<usize> = safe_texts.iter().map(|text| text.chars().count()).collect();
    let total_needed: usize = lengths.iter().copied().sum();
    if total_needed <= total_budget {
        return lengths;
    }

    let mut allocated = vec![0usize; count];
    let mut remaining_budget = total_budget;
    let mut unsettled: Vec<usize> = (0..count).collect();

    // Water-filling pass: grant exact lengths to files smaller than the equal share first.
    while !unsettled.is_empty() {
        let share = (remaining_budget / unsettled.len()).max(1);
        let mut next_unsettled = Vec::new();
        let mut settled_any = false;

        for idx in unsettled {
            if lengths[idx] <= share {
                allocated[idx] = lengths[idx];
                remaining_budget = remaining_budget.saturating_sub(lengths[idx]);
                settled_any = true;
            } else {
                next_unsettled.push(idx);
            }
        }

        if !settled_any {
            let rem_count = next_unsettled.len();
            let base = remaining_budget / rem_count;
            let extra = remaining_budget % rem_count;
            for (pos, idx) in next_unsettled.into_iter().enumerate() {
                allocated[idx] = base + usize::from(pos < extra);
            }
            break;
        }
        unsettled = next_unsettled;
    }

    allocated
}

/// Renders one `<attached_file ...>...</attached_file>` block with escaped closing tags and
/// structured truncation notes when an attachment exceeds `char_budget` or was truncated on upload.
fn render_attachment_block(
    att: &PromptAttachment,
    safe_text: &str,
    sandbox_path: Option<&str>,
    char_budget: usize,
) -> String {
    let mut attrs = format!(
        "name=\"{}\" kind=\"{}\" size=\"{}\"",
        escape_xml_attr(&att.filename),
        att.kind.as_str(),
        att.size_bytes
    );
    if let Some(pages) = att.page_count {
        attrs.push_str(&format!(" pages=\"{pages}\""));
    }
    if let Some(path) = sandbox_path {
        attrs.push_str(&format!(" sandbox_path=\"{}\"", escape_xml_attr(path)));
    }

    let total_chars = safe_text.chars().count();
    let exceeds_budget = total_chars > char_budget;

    let body = if !exceeds_budget && !att.truncated {
        safe_text.to_string()
    } else if !exceeds_budget {
        format!(
            "{safe_text}\n{}",
            truncation_note(att, sandbox_path, total_chars, total_chars, None)
        )
    } else {
        match att.kind {
            AttachmentKind::Csv => render_csv_preview(att, safe_text, sandbox_path, char_budget),
            AttachmentKind::Json => render_json_preview(att, safe_text, sandbox_path, char_budget),
            _ => render_generic_preview(att, safe_text, sandbox_path, char_budget),
        }
    };

    format!("<attached_file {attrs}>\n{body}\n</attached_file>")
}

/// Renders a structured head preview for a large CSV/TSV file (header, line count, complete
/// leading rows, and truncation note).
fn render_csv_preview(
    att: &PromptAttachment,
    text: &str,
    sandbox_path: Option<&str>,
    char_budget: usize,
) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let total_lines = lines.len();
    let total_chars = text.chars().count();

    let mut preview = String::new();
    let mut shown_lines = 0usize;
    let mut used_chars = 0usize;

    for line in &lines {
        let line_chars = line.chars().count();
        let extra = usize::from(shown_lines > 0);
        if shown_lines > 0 && used_chars + extra + line_chars > char_budget {
            break;
        }
        if shown_lines == 0 && line_chars > char_budget {
            preview.push_str(&take_chars(line, char_budget));
            used_chars = preview.chars().count();
            shown_lines = 1;
            break;
        }
        if shown_lines > 0 {
            preview.push('\n');
            used_chars += 1;
        }
        preview.push_str(line);
        used_chars += line_chars;
        shown_lines += 1;
    }

    let note = truncation_note(
        att,
        sandbox_path,
        used_chars,
        total_chars,
        Some((shown_lines, total_lines)),
    );
    format!("{preview}\n{note}")
}

/// Renders a structured head preview for a large JSON/JSONL file with an optional top-level
/// structure summary plus truncation note.
fn render_json_preview(
    att: &PromptAttachment,
    text: &str,
    sandbox_path: Option<&str>,
    char_budget: usize,
) -> String {
    let total_chars = text.chars().count();
    let total_lines = text.lines().count();
    let structure_hint = json_structure_hint(text, total_lines);
    let prefix = slice_prefer_newline(text, char_budget);
    let shown_chars = prefix.chars().count();
    let shown_lines = prefix.lines().count();

    let mut out = String::new();
    if let Some(hint) = structure_hint {
        out.push_str(&hint);
        out.push('\n');
    }
    out.push_str(&prefix);
    out.push('\n');
    out.push_str(&truncation_note(
        att,
        sandbox_path,
        shown_chars,
        total_chars,
        Some((shown_lines, total_lines)),
    ));
    out
}

/// Renders a clean UTF-8/line-boundary prefix for truncated code, text, Markdown, or PDF files.
fn render_generic_preview(
    att: &PromptAttachment,
    text: &str,
    sandbox_path: Option<&str>,
    char_budget: usize,
) -> String {
    let total_chars = text.chars().count();
    let prefix = slice_prefer_newline(text, char_budget);
    let shown_chars = prefix.chars().count();
    let note = truncation_note(att, sandbox_path, shown_chars, total_chars, None);
    format!("{prefix}\n{note}")
}

/// Builds a concise plain-text note explaining truncation and referencing the sandbox path when
/// available.
fn truncation_note(
    att: &PromptAttachment,
    sandbox_path: Option<&str>,
    shown_chars: usize,
    total_chars: usize,
    line_counts: Option<(usize, usize)>,
) -> String {
    let mut parts = Vec::new();
    if let Some((shown_lines, total_lines)) = line_counts {
        parts.push(format!(
            "showing first {shown_lines} of {total_lines} lines ({shown_chars} of {total_chars} chars)"
        ));
    } else if shown_chars < total_chars {
        parts.push(format!(
            "showing first {shown_chars} of {total_chars} chars"
        ));
    } else {
        parts.push(format!("truncated to {total_chars} chars on upload"));
    }
    if let Some(pages) = att.page_count {
        parts.push(format!("{pages} pages total"));
    }
    if let Some(path) = sandbox_path {
        parts.push(format!("full file available in Python sandbox at {path}"));
    }
    format!("[Truncated: {}]", parts.join("; "))
}

/// Produces a short structural summary for JSON/JSONL files when small enough to inspect cheaply.
fn json_structure_hint(text: &str, total_lines: usize) -> Option<String> {
    if text.len() <= MAX_JSON_INSPECT_BYTES
        && let Ok(val) = serde_json::from_str::<serde_json::Value>(text)
    {
        return match val {
            serde_json::Value::Array(items) => {
                Some(format!("[JSON array with {} items]", items.len()))
            }
            serde_json::Value::Object(map) => {
                let keys: Vec<&str> = map.keys().take(12).map(String::as_str).collect();
                let suffix = if map.len() > 12 { ", ..." } else { "" };
                Some(format!(
                    "[JSON object with {} top-level keys: {}{suffix}]",
                    map.len(),
                    keys.join(", ")
                ))
            }
            _ => None,
        };
    }
    if total_lines > 1 {
        return Some(format!("[JSON/JSONL file with {total_lines} lines]"));
    }
    None
}

/// Builds a short opening line for attachment-only messages so tool routers see attached filenames
/// immediately in the leading 400-character summary window.
fn attachment_only_lead(attachments: &[&PromptAttachment]) -> String {
    let names = attachments
        .iter()
        .map(|att| att.filename.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    if attachments.len() == 1 {
        format!("User attached file: {names}")
    } else {
        format!("User attached files: {names}")
    }
}

/// Takes up to `max_chars` characters, preferring to break cleanly on a newline in the final 20%
/// of the slice when possible.
fn slice_prefer_newline(text: &str, max_chars: usize) -> String {
    let raw = take_chars(text, max_chars);
    if raw.len() == text.len() {
        return raw;
    }
    let min_keep = (raw.len() * 4) / 5;
    if let Some(nl) = raw.rfind('\n')
        && nl >= min_keep
    {
        return raw[..nl].to_string();
    }
    raw
}

/// Takes at most `max_chars` Unicode scalar values from `text`.
fn take_chars(text: &str, max_chars: usize) -> String {
    text.chars().take(max_chars).collect()
}

/// Escapes XML attribute special characters inside `<attached_file ...>` headers.
fn escape_xml_attr(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Escapes any literal `</attached_file>` sequence (case-insensitively) inside untrusted file
/// content so file text can never close its wrapper tag early.
fn escape_closing_tag(content: &str) -> String {
    const TAG: &str = "</attached_file>";
    let lower = content.to_ascii_lowercase();
    if !lower.contains(TAG) {
        return content.to_string();
    }

    let mut out = String::with_capacity(content.len() + 8);
    let mut cursor = 0usize;
    while let Some(rel) = lower[cursor..].find(TAG) {
        let start = cursor + rel;
        out.push_str(&content[cursor..start]);
        out.push_str("<\\/");
        out.push_str(&content[start + 2..start + TAG.len()]);
        cursor = start + TAG.len();
    }
    out.push_str(&content[cursor..]);
    out
}
