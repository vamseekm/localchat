//! Read-only `/attachments/<safe_name>` projection for data files exposed to the Python sandbox.

use std::collections::HashSet;

use protocol::{ATTACHMENT_SANDBOX_DIR, AttachmentKind};

use crate::prompt::PromptAttachment;

/// One read-only attached data file mapped into the embedded Python sandbox virtual filesystem.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SandboxAttachment {
    pub attachment_id: String,
    pub path: String,
    pub content: String,
}

/// Projects active conversation attachments into deterministic, collision-free read-only paths
/// under [`ATTACHMENT_SANDBOX_DIR`].
pub struct SandboxProjection;

impl SandboxProjection {
    /// Builds read-only sandbox mount entries in chronological conversation order, skipping PDF
    /// attachments and deduplicating colliding filenames (`name-2.ext`, `name-3.ext`, ...).
    ///
    /// Chronological forward assignment guarantees earlier turns keep identical virtual paths when
    /// later turns attach files with the same name.
    pub fn build(attachments: &[PromptAttachment]) -> Vec<SandboxAttachment> {
        let mut used_lower = HashSet::new();
        let mut out = Vec::new();

        for att in attachments {
            if !att.kind.is_sandbox_data_file() {
                continue;
            }
            let base_name = sanitize_sandbox_leaf(&att.filename, att.kind);
            let unique_name = deduplicate_name(&base_name, &mut used_lower);
            out.push(SandboxAttachment {
                attachment_id: att.id.clone(),
                path: format!("{ATTACHMENT_SANDBOX_DIR}/{unique_name}"),
                content: att.content_text.clone(),
            });
        }

        out
    }
}

/// Converts an attachment filename into a safe POSIX leaf name suitable for `/attachments/<name>`.
fn sanitize_sandbox_leaf(filename: &str, kind: AttachmentKind) -> String {
    let mut out = String::with_capacity(filename.len());
    let mut prev_underscore = false;

    for ch in filename.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_') {
            out.push(ch);
            prev_underscore = ch == '_';
        } else if !prev_underscore {
            out.push('_');
            prev_underscore = true;
        }
    }

    // Preserve a valid extension when non-ASCII characters leave an empty stem (e.g. `日本語.csv`).
    let stripped = out.trim_matches('_');
    if stripped.starts_with('.')
        && !filename.starts_with('.')
        && let Some((_, ext)) = stripped.rsplit_once('.')
    {
        let clean_ext = ext.trim_matches(['.', '_']);
        if !clean_ext.is_empty() {
            return format!("file.{clean_ext}");
        }
    }

    let trimmed = stripped
        .trim_start_matches(['.', '_'])
        .trim_end_matches('_');
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        let ext = match kind {
            AttachmentKind::Csv => "csv",
            AttachmentKind::Json => "json",
            AttachmentKind::Markdown => "md",
            AttachmentKind::Code
            | AttachmentKind::Text
            | AttachmentKind::Pdf
            | AttachmentKind::Image => "txt",
        };
        return format!("file.{ext}");
    }

    trimmed.to_string()
}

/// Returns `name` when unused (case-insensitively), or appends `-2`, `-3`, ... before the file
/// extension until unique.
fn deduplicate_name(name: &str, used_lower: &mut HashSet<String>) -> String {
    let lower = name.to_ascii_lowercase();
    if used_lower.insert(lower) {
        return name.to_string();
    }

    let (stem, ext) = match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && !ext.is_empty() => (stem, Some(ext)),
        _ => (name, None),
    };

    let mut suffix = 2u64;
    loop {
        let candidate = match ext {
            Some(ext) => format!("{stem}-{suffix}.{ext}"),
            None => format!("{stem}-{suffix}"),
        };
        if used_lower.insert(candidate.to_ascii_lowercase()) {
            return candidate;
        }
        suffix = suffix.saturating_add(1);
    }
}
