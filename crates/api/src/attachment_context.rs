//! Shared attachment prompt-assembly and Python sandbox projection helpers for `/api/*` handlers.

use std::collections::HashMap;

use attachments::{
    AttachmentPrompt, PromptAttachment, PromptMessage, SandboxAttachment, SandboxProjection,
};
use protocol::{InferenceMessage, Role, StoredMessage};
use sandbox::SandboxFile;
use storage::StoredAttachment;

/// Converts a persisted [`StoredAttachment`] into a [`PromptAttachment`] for prompt and sandbox
/// projection.
pub(crate) fn to_prompt_attachment(stored: &StoredAttachment) -> PromptAttachment {
    PromptAttachment {
        id: stored.summary.id.clone(),
        filename: stored.summary.filename.clone(),
        kind: stored.summary.kind,
        size_bytes: stored.summary.size_bytes,
        page_count: stored.summary.page_count,
        truncated: stored.summary.truncated,
        content_text: stored.content_text.clone(),
        content_blob: stored.content_blob.clone(),
    }
}

/// Converts projected [`SandboxAttachment`] entries into [`SandboxFile`] inputs for
/// [`sandbox::SandboxRunner`].
pub(crate) fn to_sandbox_files(mounted: &[SandboxAttachment]) -> Vec<SandboxFile> {
    mounted
        .iter()
        .map(|entry| SandboxFile {
            path: entry.path.clone(),
            content: entry.content.clone(),
        })
        .collect()
}

/// Appends the stable `/attachments/` sandbox guidance note to `system_prompt` when Python
/// execution is enabled and at least one data file is mounted.
pub(crate) fn append_sandbox_system_note(
    system_prompt: &mut Option<String>,
    enable_python: bool,
    mounted: &[SandboxAttachment],
) {
    if !enable_python {
        return;
    }
    let Some(note) = AttachmentPrompt::sandbox_system_note(mounted) else {
        return;
    };
    match system_prompt.as_deref().map(str::trim) {
        Some(existing) if !existing.is_empty() => {
            *system_prompt = Some(format!("{existing}\n\n{note}"));
        }
        _ => {
            *system_prompt = Some(note);
        }
    }
}

/// Builds prompt [`InferenceMessage`] turns (with `<attached_file>` blocks injected after user
/// text and image bytes attached when `include_images` is `true`, or plain placeholder notes when
/// `false`) and matching read-only [`SandboxAttachment`] entries for `stored_messages` plus an
/// optional uncommitted trailing edited user turn.
///
/// Only attachments belonging to `stored_messages` (plus `extra_user_turn`) are included so
/// regenerate and edit flows never leak attachments from superseded or later turns.
pub(crate) fn assemble_turn_context(
    stored_messages: &[StoredMessage],
    conversation_attachments: &[StoredAttachment],
    extra_user_turn: Option<(&str, &[StoredAttachment])>,
    context_length: u32,
    include_images: bool,
) -> (Vec<InferenceMessage>, Vec<SandboxAttachment>) {
    // Group conversation attachments by message_id in their existing chronological order.
    let mut by_msg_id: HashMap<i64, Vec<PromptAttachment>> = HashMap::new();
    for att in conversation_attachments {
        if let Some(mid) = att.message_id {
            by_msg_id
                .entry(mid)
                .or_default()
                .push(to_prompt_attachment(att));
        }
    }

    // Collect ordered PromptMessages and active attachments across only the included turns.
    let mut ordered_attachments = Vec::new();
    let mut prompt_messages =
        Vec::with_capacity(stored_messages.len() + usize::from(extra_user_turn.is_some()));
    for msg in stored_messages {
        let msg_atts = by_msg_id.remove(&msg.id).unwrap_or_default();
        ordered_attachments.extend(msg_atts.iter().cloned());
        prompt_messages.push(PromptMessage {
            role: msg.role,
            content: msg.content.clone(),
            attachments: msg_atts,
        });
    }

    if let Some((user_content, extra_atts)) = extra_user_turn {
        let extra_prompt_atts: Vec<PromptAttachment> =
            extra_atts.iter().map(to_prompt_attachment).collect();
        ordered_attachments.extend(extra_prompt_atts.iter().cloned());
        prompt_messages.push(PromptMessage {
            role: Role::User,
            content: user_content.to_string(),
            attachments: extra_prompt_atts,
        });
    }

    // Project read-only sandbox paths in forward chronological order and render prompt messages.
    let sandbox_attachments = SandboxProjection::build(&ordered_attachments);
    let inference_messages = AttachmentPrompt::inject_into_messages(
        &prompt_messages,
        &sandbox_attachments,
        context_length,
        include_images,
    );
    (inference_messages, sandbox_attachments)
}
