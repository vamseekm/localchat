use llama_cpp_2::model::{LlamaChatMessage, LlamaModel};
use protocol::{ChatMessage, Role};

/// Renders `messages` (and an optional leading `system_prompt`) into a prompt string using the
/// GGUF weights' embedded chat template when available, falling back to ChatML formatting if the
/// template is absent or fails to apply.
pub(crate) fn format_prompt(
    weights: &LlamaModel,
    messages: &[ChatMessage],
    system_prompt: Option<&str>,
) -> String {
    // Convert optional system prompt and chat turns into llama.cpp chat messages.
    let system_text = system_prompt.map(str::trim).filter(|text| !text.is_empty());
    let mut llama_messages = Vec::with_capacity(messages.len() + usize::from(system_text.is_some()));
    let mut ok = true;
    if let Some(system) = system_text {
        match LlamaChatMessage::new("system".to_string(), system.to_string()) {
            Ok(msg) => llama_messages.push(msg),
            Err(_) => ok = false,
        }
    }
    if ok {
        for msg in messages {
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

    // Prefer the GGUF file's embedded chat template when present and valid.
    if ok
        && let Ok(template) = weights.chat_template(None)
        && let Ok(rendered) = weights.apply_chat_template(&template, &llama_messages, true)
    {
        return rendered;
    }

    // Fall back to standard ChatML framing if the template is missing or fails.
    format_chatml_fallback(messages, system_text)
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
