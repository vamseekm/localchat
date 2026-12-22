//! Prompt formatting and Qwen-style thinking control for `llama.cpp` GGUF inference.

use std::fmt::Write as _;

use llama_cpp_2::model::{LlamaChatMessage, LlamaModel};
use protocol::{
    ChatMessage, ParsedMessage, PythonRunRecord, Role, THINK_CLOSE_TAG, THINK_OPEN_TAG,
    TOOL_RESPONSE_CLOSE_TAG, TOOL_RESPONSE_OPEN_TAG,
};

/// Shared tool header and JSON function signature for `run_python`.
const PYTHON_TOOLS_HEADER: &str = "\
# Tools

You may call a Python sandbox function to run exact calculations, verify logic, or inspect output.
You are provided with function signatures within <tools></tools> XML tags:
<tools>
{\"type\": \"function\", \"function\": {\"name\": \"run_python\", \"description\": \"Run pure Python code in an isolated sandbox (standard library including math, json, re, datetime, collections, itertools, functools, random, hashlib; no external packages, no network or host file access). Returns printed output and the final expression value.\", \"parameters\": {\"type\": \"object\", \"properties\": {\"code\": {\"type\": \"string\", \"description\": \"Pure Python source code to execute.\"}}, \"required\": [\"code\"]}}}
</tools>

";

/// Native XML call instructions for Qwen3.5 and Qwen4 weights.
const PYTHON_TOOLS_XML_SYNTAX: &str = "\
When a calculation or code check helps answer the user, use exactly this format:
<tool_call>
<function=run_python>
<parameter=code>
<python code>
</parameter>
</function>
</tool_call>";

/// JSON call instructions for standard non-Qwen weights.
const PYTHON_TOOLS_JSON_SYNTAX: &str = "\
When a calculation or code check helps answer the user, return a JSON object with function name and arguments inside <tool_call></tool_call> XML tags:
<tool_call>
{\"name\": \"run_python\", \"arguments\": {\"code\": \"<python code>\"}}
</tool_call>";

/// Formatted GGUF prompt string with prefilled thinking-stream metadata and sampling guidance.
#[derive(Debug, Clone, PartialEq)]
pub struct FormattedPrompt {
    pub prompt: String,
    /// Opening `<think>` prefix prefilled into `prompt` that must be mirrored to the token stream
    /// before the first generated chunk so callers see balanced `<think>...</think>` blocks.
    pub thinking_open_prefix: Option<&'static str>,
    /// Recommended presence penalty for the formatted template and thinking mode (`0.0` disables
    /// the extra penalty sampler).
    pub presence_penalty: f32,
}

/// Classification of an embedded GGUF chat template's thinking-control conventions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TemplateKind {
    Qwen4,
    QwenThinking,
    Standard,
}

impl FormattedPrompt {
    /// Formats `messages` and an optional `system_prompt` according to the GGUF `template`
    /// metadata, `enable_thinking`, and `enable_python` flags, reusing `rendered_base` for
    /// non-Qwen4 templates or falling back to ChatML formatting.
    pub fn render(
        template: Option<&str>,
        rendered_base: Option<String>,
        messages: &[ChatMessage],
        system_prompt: Option<&str>,
        enable_thinking: bool,
        enable_python: bool,
    ) -> Self {
        let kind = classify_template(template);
        let cleaned_messages = sanitize_prior_messages(messages);
        let system_text = build_system_prompt(system_prompt, kind, enable_python);
        render_cleaned(
            kind,
            rendered_base,
            &cleaned_messages,
            system_text.as_deref(),
            enable_thinking,
        )
    }
}

/// Renders `messages` (and an optional leading `system_prompt`) into a prompt string using the
/// GGUF weights' embedded chat template when available, falling back to ChatML formatting if the
/// template is absent or fails to apply.
///
/// Prior assistant turns have any `<think>...</think>` blocks stripped and `<python_run>` records
/// summarized so historical reasoning and UI transport tags are not fed back into subsequent turns.
pub(crate) fn format_prompt(
    weights: &LlamaModel,
    messages: &[ChatMessage],
    system_prompt: Option<&str>,
    enable_thinking: bool,
    enable_python: bool,
) -> FormattedPrompt {
    let cleaned_messages = sanitize_prior_messages(messages);
    let embedded_template = weights.chat_template(None).ok();
    let kind = classify_template(
        embedded_template
            .as_ref()
            .and_then(|tmpl| tmpl.to_str().ok()),
    );
    let system_text = build_system_prompt(system_prompt, kind, enable_python);

    // Qwen4 formatting is rendered directly because llama.cpp's heuristic ChatML formatter omits
    // the leading reasoning-effort system message and `<think></think>` assistant history tags.
    let rendered_base = if kind == TemplateKind::Qwen4 {
        None
    } else {
        build_llama_messages(&cleaned_messages, system_text.as_deref()).and_then(|msgs| {
            let template = embedded_template.as_ref()?;
            weights.apply_chat_template(template, &msgs, true).ok()
        })
    };

    render_cleaned(
        kind,
        rendered_base,
        &cleaned_messages,
        system_text.as_deref(),
        enable_thinking,
    )
}

/// Renders a prompt from pre-sanitized messages and classified `TemplateKind`.
fn render_cleaned(
    kind: TemplateKind,
    rendered_base: Option<String>,
    cleaned_messages: &[ChatMessage],
    system_text: Option<&str>,
    enable_thinking: bool,
) -> FormattedPrompt {
    match kind {
        TemplateKind::Qwen4 => format_qwen4(cleaned_messages, system_text, enable_thinking),
        TemplateKind::QwenThinking => {
            let mut prompt = rendered_base
                .unwrap_or_else(|| format_chatml_fallback(cleaned_messages, system_text));
            let (thinking_open_prefix, presence_penalty) = if enable_thinking {
                let _ = writeln!(prompt, "{THINK_OPEN_TAG}");
                (Some("<think>\n"), 1.5)
            } else {
                let _ = write!(prompt, "{THINK_OPEN_TAG}\n\n{THINK_CLOSE_TAG}\n\n");
                (None, 0.0)
            };
            FormattedPrompt {
                prompt,
                thinking_open_prefix,
                presence_penalty,
            }
        }
        TemplateKind::Standard => FormattedPrompt {
            prompt: rendered_base
                .unwrap_or_else(|| format_chatml_fallback(cleaned_messages, system_text)),
            thinking_open_prefix: None,
            presence_penalty: 0.0,
        },
    }
}

/// Strips `<think>...</think>` blocks and summarizes `<python_run>` records from prior assistant
/// messages while preserving active `<tool_call>` turns.
fn sanitize_prior_messages(messages: &[ChatMessage]) -> Vec<ChatMessage> {
    messages
        .iter()
        .map(|msg| match msg.role {
            Role::User => msg.clone(),
            Role::Assistant => {
                let without_thinking = ParsedMessage::strip_thinking(&msg.content);
                let cleaned = PythonRunRecord::strip_from_history(&without_thinking);
                ChatMessage {
                    role: Role::Assistant,
                    content: cleaned,
                }
            }
        })
        .collect()
}

/// Combines the optional user `system_prompt` with the template-appropriate `run_python` tool
/// specification when `enable_python` is enabled.
fn build_system_prompt(
    system_prompt: Option<&str>,
    kind: TemplateKind,
    enable_python: bool,
) -> Option<String> {
    let user = trim_non_empty(system_prompt);
    if !enable_python {
        return user.map(ToString::to_string);
    }
    let syntax = match kind {
        TemplateKind::Qwen4 | TemplateKind::QwenThinking => PYTHON_TOOLS_XML_SYNTAX,
        TemplateKind::Standard => PYTHON_TOOLS_JSON_SYNTAX,
    };
    match user {
        Some(text) => Some(format!("{text}\n\n{PYTHON_TOOLS_HEADER}{syntax}")),
        None => Some(format!("{PYTHON_TOOLS_HEADER}{syntax}")),
    }
}

/// Returns `Some(trimmed)` when `text` is present and non-empty.
fn trim_non_empty(text: Option<&str>) -> Option<&str> {
    text.map(str::trim).filter(|value| !value.is_empty())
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

/// Classifies an embedded Jinja chat template into Qwen4 reasoning-effort control, Qwen3.5-style
/// `enable_thinking` control, or standard formatting.
fn classify_template(template: Option<&str>) -> TemplateKind {
    let Some(tmpl) = template else {
        return TemplateKind::Standard;
    };
    if tmpl.contains(THINK_OPEN_TAG)
        && tmpl.contains(THINK_CLOSE_TAG)
        && tmpl.contains("reasoning_effort")
        && tmpl.contains("Reasoning effort is set to ")
    {
        TemplateKind::Qwen4
    } else if tmpl.contains(THINK_OPEN_TAG)
        && tmpl.contains(THINK_CLOSE_TAG)
        && tmpl.contains("enable_thinking")
    {
        TemplateKind::QwenThinking
    } else {
        TemplateKind::Standard
    }
}

/// Renders `messages` using Qwen4's reasoning-effort system header, `<think></think>` assistant
/// history wrapper, and generation-turn opener.
fn format_qwen4(
    messages: &[ChatMessage],
    system_prompt: Option<&str>,
    enable_thinking: bool,
) -> FormattedPrompt {
    let effort = if enable_thinking { "high" } else { "off" };
    let mut out = format!("<|im_start|>system\nReasoning effort is set to {effort}.<|im_end|>\n");
    if let Some(system) = system_prompt {
        let _ = write!(out, "<|im_start|>system\n{system}<|im_end|>\n");
    }
    for msg in messages {
        match msg.role {
            Role::User => {
                if let Some(tool_body) = unwrap_tool_response(&msg.content) {
                    let _ = write!(out, "<|im_start|>tool\n{tool_body}\n<|im_end|>\n");
                } else {
                    let _ = write!(out, "<|im_start|>user\n{}<|im_end|>\n", msg.content);
                }
            }
            Role::Assistant => {
                let _ = write!(
                    out,
                    "<|im_start|>assistant\n{THINK_OPEN_TAG}{THINK_CLOSE_TAG}{}<|im_end|>\n",
                    msg.content.trim()
                );
            }
        }
    }

    let (thinking_open_prefix, presence_penalty) = if enable_thinking {
        let _ = write!(out, "<|im_start|>assistant\n{THINK_OPEN_TAG}");
        (Some(THINK_OPEN_TAG), 0.0)
    } else {
        let _ = write!(
            out,
            "<|im_start|>assistant\n{THINK_OPEN_TAG}{THINK_CLOSE_TAG}"
        );
        (None, 1.5)
    };
    FormattedPrompt {
        prompt: out,
        thinking_open_prefix,
        presence_penalty,
    }
}

/// Extracts the trimmed body from a `<tool_response>...</tool_response>` message so Qwen4 can
/// render it in its native `<|im_start|>tool` turn role.
fn unwrap_tool_response(content: &str) -> Option<&str> {
    let trimmed = content.trim();
    let inner = trimmed
        .strip_prefix(TOOL_RESPONSE_OPEN_TAG)?
        .strip_suffix(TOOL_RESPONSE_CLOSE_TAG)?;
    Some(inner.trim())
}

/// Formats `messages` (plus optional `system_prompt`) using standard `<|im_start|>` / `<|im_end|>`
/// ChatML markers and opens an assistant turn at the end.
fn format_chatml_fallback(messages: &[ChatMessage], system_prompt: Option<&str>) -> String {
    let mut out = String::new();
    if let Some(system) = system_prompt {
        let _ = write!(out, "<|im_start|>system\n{system}<|im_end|>\n");
    }
    for msg in messages {
        let _ = write!(
            out,
            "<|im_start|>{}\n{}<|im_end|>\n",
            msg.role.as_str(),
            msg.content
        );
    }
    out.push_str("<|im_start|>assistant\n");
    out
}
