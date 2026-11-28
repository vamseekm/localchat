//! Prompt formatting and Qwen-style thinking control for `llama.cpp` GGUF inference.

use llama_cpp_2::model::{LlamaChatMessage, LlamaModel};
use protocol::{ChatMessage, ParsedMessage, Role, THINK_CLOSE_TAG, THINK_OPEN_TAG};

/// Formatted GGUF prompt string and whether an opening `<think>\n` block was prefilled into the
/// assistant generation header.
pub(crate) struct FormattedPrompt {
    pub(crate) prompt: String,
    pub(crate) thinking_prefilled: bool,
}

/// Renders `messages` (and an optional leading `system_prompt`) into a prompt string using the
/// GGUF weights' embedded chat template when available, falling back to ChatML formatting if the
/// template is absent or fails to apply.
///
/// Prior assistant turns have any `<think>...</think>` blocks stripped so historical reasoning is
/// not fed back into subsequent turns. For weights whose template declares `enable_thinking` with
/// `<think>` tags (such as Qwen3.5), this explicitly appends `<think>\n` when `enable_thinking` is
/// `true` or `<think>\n\n</think>\n\n` when `false`.
pub(crate) fn format_prompt(
    weights: &LlamaModel,
    messages: &[ChatMessage],
    system_prompt: Option<&str>,
    enable_thinking: bool,
) -> FormattedPrompt {
    // Strip prior assistant thinking blocks so history matches the weights chat template rules.
    let cleaned_messages: Vec<ChatMessage> = messages
        .iter()
        .map(|msg| match msg.role {
            Role::User => msg.clone(),
            Role::Assistant => ChatMessage {
                role: Role::Assistant,
                content: ParsedMessage::strip_thinking(&msg.content),
            },
        })
        .collect();

    // Prefer the GGUF file's embedded chat template when present, then apply thinking suffix rules.
    let system_text = system_prompt.map(str::trim).filter(|text| !text.is_empty());
    let embedded_template = weights.chat_template(None).ok();
    let supports_thinking = embedded_template
        .as_ref()
        .and_then(|tmpl| tmpl.to_str().ok())
        .is_some_and(template_supports_thinking);

    let mut prompt = build_llama_messages(&cleaned_messages, system_text)
        .and_then(|llama_messages| {
            let template = embedded_template.as_ref()?;
            weights
                .apply_chat_template(template, &llama_messages, true)
                .ok()
        })
        .unwrap_or_else(|| format_chatml_fallback(&cleaned_messages, system_text));

    // Append Qwen-style thinking prefix/skip block because llama.cpp's heuristic ChatML formatter
    // does not evaluate Jinja `enable_thinking` branches.
    let mut thinking_prefilled = false;
    if supports_thinking {
        if enable_thinking {
            prompt.push_str(THINK_OPEN_TAG);
            prompt.push('\n');
            thinking_prefilled = true;
        } else {
            prompt.push_str(THINK_OPEN_TAG);
            prompt.push_str("\n\n");
            prompt.push_str(THINK_CLOSE_TAG);
            prompt.push_str("\n\n");
        }
    }

    FormattedPrompt {
        prompt,
        thinking_prefilled,
    }
}

/// Converts an optional `system_text` and sanitized `messages` into `llama.cpp` chat messages,
/// returning `None` if any message contains an interior NUL byte.
fn build_llama_messages(
    messages: &[ChatMessage],
    system_text: Option<&str>,
) -> Option<Vec<LlamaChatMessage>> {
    let mut out = Vec::with_capacity(messages.len() + usize::from(system_text.is_some()));
    if let Some(system) = system_text {
        out.push(LlamaChatMessage::new("system".to_string(), system.to_string()).ok()?);
    }
    for msg in messages {
        out.push(LlamaChatMessage::new(msg.role.as_str().to_string(), msg.content.clone()).ok()?);
    }
    Some(out)
}

/// Returns `true` when an embedded Jinja chat template declares `<think>` thinking control via
/// `enable_thinking`.
fn template_supports_thinking(template: &str) -> bool {
    template.contains(THINK_OPEN_TAG)
        && template.contains(THINK_CLOSE_TAG)
        && template.contains("enable_thinking")
}

/// Formats `messages` (plus optional `system_prompt`) using standard `<|im_start|>` / `<|im_end|>`
/// ChatML markers and opens an assistant turn at the end.
fn format_chatml_fallback(messages: &[ChatMessage], system_prompt: Option<&str>) -> String {
    let mut out = String::new();
    if let Some(system) = system_prompt {
        out.push_str("<|im_start|>system\n");
        out.push_str(system);
        out.push_str("<|im_end|>\n");
    }
    for msg in messages {
        out.push_str("<|im_start|>");
        out.push_str(msg.role.as_str());
        out.push('\n');
        out.push_str(&msg.content);
        out.push_str("<|im_end|>\n");
    }
    out.push_str("<|im_start|>assistant\n");
    out
}
