use llama_cpp_2::model::{LlamaChatMessage, LlamaModel};
use protocol::{ChatMessage, Role};

/// Renders `messages` into a prompt string using the GGUF weights' embedded chat template when
/// available, falling back to ChatML formatting if the template is absent or fails to apply.
pub(crate) fn format_prompt(weights: &LlamaModel, messages: &[ChatMessage]) -> String {
    let llama_messages: Result<Vec<LlamaChatMessage>, _> = messages
        .iter()
        .map(|msg| {
            let role = match msg.role {
                Role::User => "user",
                Role::Assistant => "assistant",
            };
            LlamaChatMessage::new(role.to_string(), msg.content.clone())
        })
        .collect();

    if let Ok(chat) = llama_messages
        && let Ok(template) = weights.chat_template(None)
        && let Ok(rendered) = weights.apply_chat_template(&template, &chat, true)
    {
        return rendered;
    }

    format_chatml_fallback(messages)
}

/// Formats `messages` using standard `<|im_start|>` / `<|im_end|>` ChatML markers and opens an
/// assistant turn at the end.
fn format_chatml_fallback(messages: &[ChatMessage]) -> String {
    let mut out = String::new();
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
