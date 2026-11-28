//! Prompt formatting and Qwen-style thinking control for `llama.cpp` GGUF inference.

use llama_cpp_2::model::{LlamaChatMessage, LlamaModel};
use protocol::{ChatMessage, ParsedMessage, Role};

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
/// not fed back into subsequent turns. For models whose template declares `enable_thinking` with
/// `<think>` tags (such as Qwen3.5), this explicitly appends `<think>\n` when `enable_thinking` is
/// `true` or `<think>\n\n</think>\n\n` when `false`.
pub(crate) fn format_prompt(
    weights: &LlamaModel,
    messages: &[ChatMessage],
    system_prompt: Option<&str>,
    enable_thinking: bool,
) -> FormattedPrompt {
    // Strip prior assistant thinking blocks so history matches the model's chat template rules.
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

    // Convert optional system prompt and sanitized chat turns into llama.cpp chat messages.
    let system_text = system_prompt.map(str::trim).filter(|text| !text.is_empty());
    let mut llama_messages =
        Vec::with_capacity(cleaned_messages.len() + usize::from(system_text.is_some()));
    let mut ok = true;
    if let Some(system) = system_text {
        match LlamaChatMessage::new("system".to_string(), system.to_string()) {
            Ok(msg) => llama_messages.push(msg),
            Err(_) => ok = false,
        }
    }
    if ok {
        for msg in &cleaned_messages {
            let role = match msg.role {
                Role::User => "user",
                Role::Assistant => "assistant",
            };
            match LlamaChatMessage::new(role.to_string(), msg.content.clone()) {
                Ok(chat_msg) => llama_messages.push(chat_msg),
                Err(_) => {
                    ok = false;
                    break;
                }
            }
        }
    }

    // Prefer the GGUF file's embedded chat template when present, then apply thinking suffix rules.
    let embedded_template = weights.chat_template(None).ok();
    let supports_thinking = embedded_template
        .as_ref()
        .and_then(|tmpl| tmpl.to_str().ok())
        .is_some_and(template_supports_thinking);

    let mut prompt = if ok
        && let Some(template) = embedded_template.as_ref()
        && let Ok(rendered) = weights.apply_chat_template(template, &llama_messages, true)
    {
        rendered
    } else {
        format_chatml_fallback(&cleaned_messages, system_text)
    };

    // Append Qwen-style thinking prefix/skip block because llama.cpp's heuristic ChatML formatter
    // does not evaluate Jinja `enable_thinking` branches.
    let mut thinking_prefilled = false;
    if supports_thinking {
        if enable_thinking {
            prompt.push_str("<think>\n");
            thinking_prefilled = true;
        } else {
            prompt.push_str("<think>\n\n</think>\n\n");
        }
    }

    FormattedPrompt {
        prompt,
        thinking_prefilled,
    }
}

/// Returns `true` when an embedded Jinja chat template declares `<think>` thinking control via
/// `enable_thinking`.
fn template_supports_thinking(template: &str) -> bool {
    template.contains("<think>")
        && template.contains("</think>")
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
        let role = match msg.role {
            Role::User => "user",
            Role::Assistant => "assistant",
        };
        out.push_str("<|im_start|>");
        out.push_str(role);
        out.push('\n');
        out.push_str(&msg.content);
        out.push_str("<|im_end|>\n");
    }
    out.push_str("<|im_start|>assistant\n");
    out
}
