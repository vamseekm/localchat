use std::collections::HashSet;

use crate::{
    attachments::ATTACHMENT_MAX_FILES_PER_MESSAGE,
    export::{ExportFormat, ExportMode},
    mcp::{
        MCP_MAX_ARG_BYTES, MCP_MAX_ARGS, MCP_MAX_COMMAND_BYTES, MCP_MAX_CWD_BYTES,
        MCP_MAX_ENV_VALUE_BYTES, MCP_MAX_ENV_VARS, MCP_MAX_TIMEOUT_SECS, MCP_MIN_TIMEOUT_SECS,
        MCP_SERVER_NAME_MAX_CHARS, McpEnvPatch,
    },
    openai::{
        OPENAI_MAX_STOP_SEQUENCES, OpenAiChatMessage, OpenAiChatRole, OpenAiStop, OpenAiTool,
        OpenAiToolChoice,
    },
    sandbox::{SANDBOX_MAX_CODE_BYTES, SANDBOX_MAX_TIMEOUT_MS, SANDBOX_MIN_TIMEOUT_MS},
    storage::{
        CONTEXT_LENGTH_MAX, CONTEXT_LENGTH_MIN, CONVERSATION_SEARCH_MAX_LIMIT,
        CONVERSATION_SEARCH_MAX_QUERY_CHARS, IDLE_UNLOAD_MINUTES_MAX, IDLE_UNLOAD_MINUTES_MIN,
        MAX_OUTPUT_TOKENS_MAX, MAX_OUTPUT_TOKENS_MIN, PROMPT_PRESET_NAME_MAX_CHARS,
        TEMPERATURE_MAX, TEMPERATURE_MIN, TOP_P_MAX, TOP_P_MIN,
    },
};

/// Rejects empty or whitespace-only text fields.
///
/// # Errors
/// Returns a [`garde::Error`] when `value` contains no non-whitespace characters.
pub(crate) fn non_blank(value: &str, _context: &()) -> garde::Result {
    if value.trim().is_empty() {
        return Err(garde::Error::new("must not be empty"));
    }
    Ok(())
}

/// Rejects `Some(text)` values that contain only whitespace while allowing `None`.
///
/// # Errors
/// Returns a [`garde::Error`] when `value` is `Some` with no non-whitespace characters.
pub(crate) fn optional_non_blank(value: &Option<String>, _context: &()) -> garde::Result {
    if let Some(text) = value
        && text.trim().is_empty()
    {
        return Err(garde::Error::new("must not be empty"));
    }
    Ok(())
}

/// Rejects `Some(Some(text))` values that contain only whitespace while allowing `None` or
/// `Some(None)`.
///
/// # Errors
/// Returns a [`garde::Error`] when `value` is `Some(Some(text))` with no non-whitespace
/// characters.
pub(crate) fn optional_double_non_blank(
    value: &Option<Option<String>>,
    _context: &(),
) -> garde::Result {
    if let Some(Some(text)) = value
        && text.trim().is_empty()
    {
        return Err(garde::Error::new("must not be empty"));
    }
    Ok(())
}

/// Validates a prompt preset name, rejecting blank text and trimmed names longer than
/// [`PROMPT_PRESET_NAME_MAX_CHARS`] characters.
///
/// # Errors
/// Returns a [`garde::Error`] when `value` is blank or exceeds the maximum character limit.
pub(crate) fn preset_name(value: &str, _context: &()) -> garde::Result {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(garde::Error::new("must not be empty"));
    }
    if trimmed.chars().count() > PROMPT_PRESET_NAME_MAX_CHARS {
        return Err(garde::Error::new("must be at most 80 characters"));
    }
    Ok(())
}

/// Validates an optional prompt preset name when present.
///
/// # Errors
/// Returns a [`garde::Error`] when `value` is `Some` and blank or longer than
/// [`PROMPT_PRESET_NAME_MAX_CHARS`] characters.
pub(crate) fn optional_preset_name(value: &Option<String>, context: &()) -> garde::Result {
    if let Some(text) = value {
        preset_name(text, context)?;
    }
    Ok(())
}

/// Validates a Hugging Face repository identifier in strict `owner/name` form.
///
/// # Errors
/// Returns a [`garde::Error`] if `value` has surrounding whitespace, does not split into two
/// safe non-empty segments, contains control/query/path-traversal tokens, or has `--` in `owner`.
pub(crate) fn valid_hf_repo(value: &str, _context: &()) -> garde::Result {
    if value.is_empty() || value.trim() != value {
        return Err(garde::Error::new("must be a trimmed owner/name repository"));
    }
    let Some((owner, name)) = value.split_once('/') else {
        return Err(garde::Error::new("must be in owner/name format"));
    };
    if name.contains('/') || owner.contains("--") {
        return Err(garde::Error::new("must be a valid owner/name repository"));
    }
    if !is_safe_path_segment(owner) || !is_safe_path_segment(name) {
        return Err(garde::Error::new("contains unsafe repository characters"));
    }
    Ok(())
}

/// Validates a non-empty, deduplicated list of relative `.gguf` file paths inside a repository.
///
/// # Errors
/// Returns a [`garde::Error`] when `files` is empty, contains duplicate paths, or includes any
/// absolute, non-`.gguf`, or path-traversal entry.
pub(crate) fn valid_gguf_files(files: &[String], _context: &()) -> garde::Result {
    if files.is_empty() {
        return Err(garde::Error::new("must include at least one GGUF file"));
    }
    let mut seen = HashSet::with_capacity(files.len());
    for path in files {
        if path.is_empty()
            || path.trim() != path
            || path.starts_with('/')
            || path.ends_with('/')
            || path.contains('\\')
            || !path.to_ascii_lowercase().ends_with(".gguf")
        {
            return Err(garde::Error::new("must be a safe relative .gguf file path"));
        }
        if !path.split('/').all(is_safe_path_segment) {
            return Err(garde::Error::new("contains unsafe file path segments"));
        }
        if !seen.insert(path.as_str()) {
            return Err(garde::Error::new("must not contain duplicate file paths"));
        }
    }
    Ok(())
}

/// Validates an optional list of relative `.gguf` file paths inside a repository when present.
///
/// # Errors
/// Propagates any [`garde::Error`] from [`valid_gguf_files`] when `files` is `Some`.
pub(crate) fn optional_gguf_files(files: &Option<Vec<String>>, context: &()) -> garde::Result {
    if let Some(files) = files {
        valid_gguf_files(files, context)?;
    }
    Ok(())
}

/// Returns `true` when `segment` is a safe single path component with no traversal or URI markers.
fn is_safe_path_segment(segment: &str) -> bool {
    !segment.is_empty()
        && segment != "."
        && segment != ".."
        && !segment.contains("..")
        && !segment
            .chars()
            .any(|ch| ch.is_control() || ch.is_whitespace() || matches!(ch, '\\' | '?' | '#' | ':'))
}

const MAX_LOCAL_GGUF_PATH_BYTES: usize = 4096;

/// Trims outer whitespace and strips at most one matching pair of outer single or double quotes
/// from a user-supplied local filesystem path, returning `None` on mismatched quotes or empty text.
pub(crate) fn unquote_local_path(value: &str) -> Option<&str> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return None;
    }
    let bytes = trimmed.as_bytes();
    let first = bytes[0];
    let last = bytes[bytes.len() - 1];
    let is_quote = |b: u8| b == b'"' || b == b'\'';
    if is_quote(first) || is_quote(last) {
        if bytes.len() < 2 || first != last {
            return None;
        }
        let inner = &trimmed[1..trimmed.len() - 1];
        return (!inner.is_empty()).then_some(inner);
    }
    Some(trimmed)
}

/// Validates a user-supplied local `.gguf` filesystem path (absolute path or `~/` home shorthand).
///
/// # Errors
/// Returns a [`garde::Error`] when `value` is blank, exceeds 4096 bytes, contains mismatched outer
/// quotes or control characters, is relative or uses `~user/` syntax, includes a `..` traversal
/// component, or does not name a `.gguf` file.
pub(crate) fn valid_local_gguf_path(value: &str, _context: &()) -> garde::Result {
    // Reject oversized or malformed quoted input before parsing path structure.
    if value.len() > MAX_LOCAL_GGUF_PATH_BYTES {
        return Err(garde::Error::new("path is too long"));
    }
    let Some(path) = unquote_local_path(value) else {
        return Err(garde::Error::new(
            "must be a non-empty path without mismatched quotes",
        ));
    };
    if path.chars().any(char::is_control) {
        return Err(garde::Error::new("must not contain control characters"));
    }

    // Require an absolute Unix/Windows path or `~/` home shorthand (never relative or `~user/`).
    let bytes = path.as_bytes();
    let is_unix_abs = path.starts_with('/');
    let is_home_rel = path.starts_with("~/") || path.starts_with("~\\");
    let is_win_abs = bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'/' || bytes[2] == b'\\');
    if !is_unix_abs && !is_home_rel && !is_win_abs {
        return Err(garde::Error::new(
            "must be an absolute path or start with ~/",
        ));
    }
    if path.ends_with('/') || path.ends_with('\\') {
        return Err(garde::Error::new(
            "must point to a .gguf file, not a folder",
        ));
    }
    if path.split(['/', '\\']).any(|segment| segment == "..") {
        return Err(garde::Error::new(
            "must not contain parent directory (..) segments",
        ));
    }

    // Require a non-empty filename stem with a case-insensitive `.gguf` extension.
    let leaf = path.rsplit(['/', '\\']).next().unwrap_or("");
    let has_gguf_ext = leaf.len() > 5
        && leaf.is_char_boundary(leaf.len() - 5)
        && leaf[leaf.len() - 5..].eq_ignore_ascii_case(".gguf");
    if !has_gguf_ext {
        return Err(garde::Error::new("must end with a .gguf filename"));
    }
    Ok(())
}

/// Validates an optional user-supplied local `.gguf` filesystem path when present.
///
/// # Errors
/// Propagates any [`garde::Error`] from [`valid_local_gguf_path`] when `value` is `Some`.
pub(crate) fn optional_local_gguf_path(value: &Option<String>, context: &()) -> garde::Result {
    if let Some(path) = value {
        valid_local_gguf_path(path, context)?;
    }
    Ok(())
}

/// Validates an optional `idle_unload_minutes` override, requiring a value in
/// [`IDLE_UNLOAD_MINUTES_MIN`]..=[`IDLE_UNLOAD_MINUTES_MAX`] when set to `Some(Some(minutes))`.
///
/// # Errors
/// Returns a [`garde::Error`] when `Some(Some(minutes))` falls outside `1..=1440`.
pub(crate) fn optional_idle_unload_minutes(
    value: &Option<Option<u32>>,
    _context: &(),
) -> garde::Result {
    if let Some(Some(minutes)) = value
        && !(IDLE_UNLOAD_MINUTES_MIN..=IDLE_UNLOAD_MINUTES_MAX).contains(minutes)
    {
        return Err(garde::Error::new("must be between 1 and 1440 minutes"));
    }
    Ok(())
}

/// Validates an optional `context_length` override, requiring a value in
/// [`CONTEXT_LENGTH_MIN`]..=[`CONTEXT_LENGTH_MAX`] when present.
///
/// # Errors
/// Returns a [`garde::Error`] when `Some(tokens)` falls outside `512..=262144`.
pub(crate) fn optional_context_length(value: &Option<u32>, _context: &()) -> garde::Result {
    if let Some(tokens) = value
        && !(CONTEXT_LENGTH_MIN..=CONTEXT_LENGTH_MAX).contains(tokens)
    {
        return Err(garde::Error::new("must be between 512 and 262144 tokens"));
    }
    Ok(())
}

/// Validates an optional `max_output_tokens` override, requiring a value in
/// [`MAX_OUTPUT_TOKENS_MIN`]..=[`MAX_OUTPUT_TOKENS_MAX`] when set to `Some(Some(tokens))`.
///
/// # Errors
/// Returns a [`garde::Error`] when `Some(Some(tokens))` falls outside `128..=65536`.
pub(crate) fn optional_max_output_tokens(
    value: &Option<Option<u32>>,
    _context: &(),
) -> garde::Result {
    if let Some(Some(tokens)) = value
        && !(MAX_OUTPUT_TOKENS_MIN..=MAX_OUTPUT_TOKENS_MAX).contains(tokens)
    {
        return Err(garde::Error::new("must be between 128 and 65536 tokens"));
    }
    Ok(())
}

/// Validates an optional `temperature` override, requiring a finite value in
/// [`TEMPERATURE_MIN`]..=[`TEMPERATURE_MAX`].
///
/// # Errors
/// Returns a [`garde::Error`] when `Some(temp)` is non-finite or outside `0.0..=2.0`.
pub(crate) fn optional_temperature(value: &Option<f32>, _context: &()) -> garde::Result {
    if let Some(temp) = value
        && (!temp.is_finite() || !(TEMPERATURE_MIN..=TEMPERATURE_MAX).contains(temp))
    {
        return Err(garde::Error::new("must be finite and between 0.0 and 2.0"));
    }
    Ok(())
}

/// Validates an optional `top_p` override, requiring a finite value in
/// (`TOP_P_MIN`, `TOP_P_MAX`].
///
/// # Errors
/// Returns a [`garde::Error`] when `Some(top_p)` is non-finite, `<= 0.0`, or `> 1.0`.
pub(crate) fn optional_top_p(value: &Option<f32>, _context: &()) -> garde::Result {
    if let Some(top_p) = value
        && (!top_p.is_finite() || *top_p <= TOP_P_MIN || *top_p > TOP_P_MAX)
    {
        return Err(garde::Error::new(
            "must be finite, greater than 0.0, and at most 1.0",
        ));
    }
    Ok(())
}

/// Validates sandbox source code, rejecting blank text and scripts larger than
/// [`SANDBOX_MAX_CODE_BYTES`].
///
/// # Errors
/// Returns a [`garde::Error`] when `value` is blank or exceeds the maximum byte limit.
pub(crate) fn sandbox_code(value: &str, _context: &()) -> garde::Result {
    if value.trim().is_empty() {
        return Err(garde::Error::new("must not be empty"));
    }
    if value.len() > SANDBOX_MAX_CODE_BYTES {
        return Err(garde::Error::new("exceeds maximum script size"));
    }
    Ok(())
}

/// Validates an optional sandbox timeout override within
/// [`SANDBOX_MIN_TIMEOUT_MS`]..=[`SANDBOX_MAX_TIMEOUT_MS`].
///
/// # Errors
/// Returns a [`garde::Error`] when `Some(timeout_ms)` falls outside the allowed bounds.
pub(crate) fn optional_sandbox_timeout(value: &Option<u64>, _context: &()) -> garde::Result {
    if let Some(timeout_ms) = value
        && !(SANDBOX_MIN_TIMEOUT_MS..=SANDBOX_MAX_TIMEOUT_MS).contains(timeout_ms)
    {
        return Err(garde::Error::new(
            "must be between 100 and 15000 milliseconds",
        ));
    }
    Ok(())
}

/// Validates a list of attachment IDs on a message, enforcing at most
/// [`ATTACHMENT_MAX_FILES_PER_MESSAGE`] unique non-blank trimmed identifiers.
///
/// # Errors
/// Returns a [`garde::Error`] when `ids` exceeds the per-message file cap, contains a blank or
/// untrimmed ID, or includes duplicate IDs.
pub(crate) fn attachment_ids(ids: &[String], _context: &()) -> garde::Result {
    if ids.len() > ATTACHMENT_MAX_FILES_PER_MESSAGE {
        return Err(garde::Error::new(
            "at most 5 files may be attached per message",
        ));
    }
    let mut seen = HashSet::with_capacity(ids.len());
    for id in ids {
        let trimmed = id.trim();
        if trimmed.is_empty() || trimmed != id {
            return Err(garde::Error::new("attachment id must not be blank"));
        }
        if !seen.insert(trimmed) {
            return Err(garde::Error::new("duplicate attachment id"));
        }
    }
    Ok(())
}

/// Validates an optional list of attachment IDs on message edits when present.
///
/// # Errors
/// Propagates any [`garde::Error`] from [`attachment_ids`] when `ids` is `Some`.
pub(crate) fn optional_attachment_ids(ids: &Option<Vec<String>>, context: &()) -> garde::Result {
    if let Some(ids) = ids {
        attachment_ids(ids, context)?;
    }
    Ok(())
}

/// Requires either non-blank message `content` or at least one attachment ID.
///
/// # Errors
/// Returns a [`garde::Error`] when `content` is blank and `attachment_ids` is empty.
pub(crate) fn message_content_or_attachments(
    attachment_ids: &[String],
) -> impl FnOnce(&str, &()) -> garde::Result + '_ {
    move |content, _context| {
        if content.trim().is_empty() && attachment_ids.is_empty() {
            return Err(garde::Error::new(
                "must provide a message or at least one attachment",
            ));
        }
        Ok(())
    }
}

/// Validates edited message `content` alongside optional `attachment_ids`: requires non-blank
/// `content` unless `attachment_ids` explicitly supplies at least one attachment.
///
/// # Errors
/// Returns a [`garde::Error`] when `content` is blank and `attachment_ids` is `None` or empty.
pub(crate) fn edit_content_or_attachments(
    attachment_ids: &Option<Vec<String>>,
) -> impl FnOnce(&str, &()) -> garde::Result + '_ {
    move |content, _context| {
        let has_attachments = attachment_ids.as_ref().is_some_and(|ids| !ids.is_empty());
        if content.trim().is_empty() && !has_attachments {
            return Err(garde::Error::new(
                "must provide a message or at least one attachment",
            ));
        }
        Ok(())
    }
}

/// Validates OpenAI chat messages: requires at least one message, at least one non-system /
/// non-developer message, text-only content parts, non-null content where required, valid
/// assistant `tool_calls`, and non-blank `tool_call_id` on `tool` messages.
///
/// # Errors
/// Returns a [`garde::Error`] describing the first malformed or unsupported message field.
pub(crate) fn openai_messages(messages: &[OpenAiChatMessage], _context: &()) -> garde::Result {
    if messages.is_empty() {
        return Err(garde::Error::new("messages must not be empty"));
    }
    let mut has_conversational = false;
    for msg in messages {
        if let Some(content) = &msg.content {
            content.to_plain_text().map_err(garde::Error::new)?;
        }
        match msg.role {
            OpenAiChatRole::System | OpenAiChatRole::Developer => {
                if msg.content.is_none() {
                    return Err(garde::Error::new(
                        "system and developer messages must include content",
                    ));
                }
            }
            OpenAiChatRole::User => {
                has_conversational = true;
                if msg.content.is_none() {
                    return Err(garde::Error::new("user messages must include content"));
                }
            }
            OpenAiChatRole::Assistant => {
                has_conversational = true;
                if let Some(calls) = &msg.tool_calls {
                    for call in calls {
                        if call.call_type != "function" {
                            return Err(garde::Error::new(
                                "only function tool_calls are supported",
                            ));
                        }
                        if call.function.name.trim().is_empty() {
                            return Err(garde::Error::new(
                                "tool_call function name must not be empty",
                            ));
                        }
                    }
                }
            }
            OpenAiChatRole::Tool => {
                has_conversational = true;
                if msg
                    .tool_call_id
                    .as_deref()
                    .is_none_or(|id| id.trim().is_empty())
                {
                    return Err(garde::Error::new(
                        "tool messages must include a non-empty tool_call_id",
                    ));
                }
                if msg.content.is_none() {
                    return Err(garde::Error::new("tool messages must include content"));
                }
            }
        }
    }
    if !has_conversational {
        return Err(garde::Error::new(
            "messages must include at least one non-system message",
        ));
    }
    Ok(())
}

/// Validates OpenAI `max_completion_tokens` / `max_tokens` (`1..=CONTEXT_LENGTH_MAX`).
///
/// # Errors
/// Returns a [`garde::Error`] when `Some(tokens)` is `0` or exceeds [`CONTEXT_LENGTH_MAX`].
pub(crate) fn optional_openai_max_tokens(value: &Option<u32>, _context: &()) -> garde::Result {
    if let Some(tokens) = value
        && !(1..=CONTEXT_LENGTH_MAX).contains(tokens)
    {
        return Err(garde::Error::new("must be between 1 and 262144 tokens"));
    }
    Ok(())
}

/// Validates OpenAI `stop` sequences (one non-empty string or up to 4 non-empty strings).
///
/// # Errors
/// Returns a [`garde::Error`] when more than 4 sequences are supplied or any sequence is empty.
pub(crate) fn optional_openai_stop(value: &Option<OpenAiStop>, _context: &()) -> garde::Result {
    match value {
        None => Ok(()),
        Some(OpenAiStop::Single(stop)) => {
            if stop.is_empty() {
                return Err(garde::Error::new("stop sequence must not be empty"));
            }
            Ok(())
        }
        Some(OpenAiStop::Multiple(stops)) => {
            if stops.len() > OPENAI_MAX_STOP_SEQUENCES {
                return Err(garde::Error::new("at most 4 stop sequences are allowed"));
            }
            if stops.iter().any(String::is_empty) {
                return Err(garde::Error::new("stop sequences must not be empty"));
            }
            Ok(())
        }
    }
}

/// Validates OpenAI choice count `n`, allowing only `1`.
///
/// # Errors
/// Returns a [`garde::Error`] when `Some(n)` is not `1`.
pub(crate) fn optional_openai_n(value: &Option<u32>, _context: &()) -> garde::Result {
    if let Some(n) = value
        && *n != 1
    {
        return Err(garde::Error::new("only n = 1 is supported"));
    }
    Ok(())
}

/// Validates OpenAI `reasoning_effort` when present.
///
/// # Errors
/// Returns a [`garde::Error`] when `Some(effort)` is not one of the recognized effort levels.
pub(crate) fn optional_openai_reasoning_effort(
    value: &Option<String>,
    _context: &(),
) -> garde::Result {
    if let Some(effort) = value {
        let normalized = effort.trim().to_ascii_lowercase();
        if !matches!(
            normalized.as_str(),
            "none" | "minimal" | "low" | "medium" | "high" | "xhigh"
        ) {
            return Err(garde::Error::new(
                "reasoning_effort must be one of none, minimal, low, medium, high, or xhigh",
            ));
        }
    }
    Ok(())
}

/// Validates OpenAI `tools` declarations, accepting only `"function"` tools with non-blank names
/// and optional JSON-object `parameters`.
///
/// # Errors
/// Returns a [`garde::Error`] when any tool has an unsupported type, blank name, or non-object
/// parameters schema.
pub(crate) fn optional_openai_tools(
    value: &Option<Vec<OpenAiTool>>,
    _context: &(),
) -> garde::Result {
    if let Some(tools) = value {
        for tool in tools {
            if tool.tool_type != "function" {
                return Err(garde::Error::new("only function tools are supported"));
            }
            if tool.function.name.trim().is_empty() {
                return Err(garde::Error::new("tool function name must not be empty"));
            }
            if let Some(params) = &tool.function.parameters
                && !params.is_object()
            {
                return Err(garde::Error::new(
                    "tool function parameters must be a JSON object",
                ));
            }
        }
    }
    Ok(())
}

/// Validates OpenAI `tool_choice`, allowing only `"auto"` and `"none"`.
///
/// # Errors
/// Returns a [`garde::Error`] when `tool_choice` is `"required"`, an unknown mode, or a forced
/// function selector.
pub(crate) fn optional_openai_tool_choice(
    value: &Option<OpenAiToolChoice>,
    _context: &(),
) -> garde::Result {
    match value {
        None => Ok(()),
        Some(OpenAiToolChoice::Mode(mode)) if mode == "auto" || mode == "none" => Ok(()),
        Some(OpenAiToolChoice::Mode(_)) => Err(garde::Error::new(
            "only tool_choice \"auto\" and \"none\" are supported",
        )),
        Some(OpenAiToolChoice::Forced(_)) => Err(garde::Error::new(
            "forced function tool_choice is not supported; use \"auto\" or \"none\"",
        )),
    }
}

/// Validates an MCP server display name (non-blank, at most [`MCP_SERVER_NAME_MAX_CHARS`] chars,
/// no control characters).
///
/// # Errors
/// Returns a [`garde::Error`] when `value` is blank, too long, or contains control characters.
pub(crate) fn mcp_server_name(value: &str, _context: &()) -> garde::Result {
    if value.chars().any(char::is_control) {
        return Err(garde::Error::new("must not contain control characters"));
    }
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(garde::Error::new("must not be empty"));
    }
    if trimmed.chars().count() > MCP_SERVER_NAME_MAX_CHARS {
        return Err(garde::Error::new("must be at most 80 characters"));
    }
    Ok(())
}

/// Validates an optional MCP server display name when present.
///
/// # Errors
/// Propagates any [`garde::Error`] from [`mcp_server_name`] when `value` is `Some`.
pub(crate) fn optional_mcp_server_name(value: &Option<String>, context: &()) -> garde::Result {
    if let Some(name) = value {
        mcp_server_name(name, context)?;
    }
    Ok(())
}

/// Validates an MCP server command executable (non-blank, at most [`MCP_MAX_COMMAND_BYTES`] bytes,
/// no control or NUL characters).
///
/// # Errors
/// Returns a [`garde::Error`] when `value` is blank, oversized, or contains control characters.
pub(crate) fn mcp_command(value: &str, _context: &()) -> garde::Result {
    if value.chars().any(char::is_control) {
        return Err(garde::Error::new("must not contain control characters"));
    }
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(garde::Error::new("must not be empty"));
    }
    if trimmed.len() > MCP_MAX_COMMAND_BYTES {
        return Err(garde::Error::new("command is too long"));
    }
    Ok(())
}

/// Validates an optional MCP server command when present.
///
/// # Errors
/// Propagates any [`garde::Error`] from [`mcp_command`] when `value` is `Some`.
pub(crate) fn optional_mcp_command(value: &Option<String>, context: &()) -> garde::Result {
    if let Some(command) = value {
        mcp_command(command, context)?;
    }
    Ok(())
}

/// Validates MCP server command arguments (at most [`MCP_MAX_ARGS`] items, each at most
/// [`MCP_MAX_ARG_BYTES`] bytes and free of NUL bytes).
///
/// # Errors
/// Returns a [`garde::Error`] when the list exceeds the cap or any argument is oversized or
/// contains a NUL byte.
pub(crate) fn mcp_args(args: &[String], _context: &()) -> garde::Result {
    if args.len() > MCP_MAX_ARGS {
        return Err(garde::Error::new("at most 64 arguments are allowed"));
    }
    for arg in args {
        if arg.len() > MCP_MAX_ARG_BYTES {
            return Err(garde::Error::new("argument exceeds maximum length"));
        }
        if arg.contains('\0') {
            return Err(garde::Error::new("argument must not contain NUL bytes"));
        }
    }
    Ok(())
}

/// Validates an optional MCP server arguments list when present.
///
/// # Errors
/// Propagates any [`garde::Error`] from [`mcp_args`] when `args` is `Some`.
pub(crate) fn optional_mcp_args(args: &Option<Vec<String>>, context: &()) -> garde::Result {
    if let Some(args) = args {
        mcp_args(args, context)?;
    }
    Ok(())
}

/// Validates an MCP working directory path (absolute path or `~`/`~/` home shorthand, no `..`
/// traversal or control characters).
///
/// # Errors
/// Returns a [`garde::Error`] when `value` is blank, oversized, contains control characters or
/// `..` segments, or is relative.
pub(crate) fn mcp_cwd(value: &str, _context: &()) -> garde::Result {
    if value.len() > MCP_MAX_CWD_BYTES {
        return Err(garde::Error::new("working directory path is too long"));
    }
    if value.chars().any(char::is_control) {
        return Err(garde::Error::new("must not contain control characters"));
    }
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(garde::Error::new("must not be empty"));
    }
    let bytes = trimmed.as_bytes();
    let is_unix_abs = trimmed.starts_with('/');
    let is_home_rel = trimmed == "~" || trimmed.starts_with("~/") || trimmed.starts_with("~\\");
    let is_win_abs = bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'/' || bytes[2] == b'\\');
    if !is_unix_abs && !is_home_rel && !is_win_abs {
        return Err(garde::Error::new(
            "must be an absolute path or start with ~/",
        ));
    }
    if trimmed.split(['/', '\\']).any(|segment| segment == "..") {
        return Err(garde::Error::new(
            "must not contain parent directory (..) segments",
        ));
    }
    Ok(())
}

/// Validates an optional MCP working directory path when present.
///
/// # Errors
/// Propagates any [`garde::Error`] from [`mcp_cwd`] when `value` is `Some`.
pub(crate) fn optional_mcp_cwd(value: &Option<String>, context: &()) -> garde::Result {
    if let Some(cwd) = value {
        mcp_cwd(cwd, context)?;
    }
    Ok(())
}

/// Validates a tri-state MCP working directory path on `PATCH`, checking [`mcp_cwd`] only for
/// `Some(Some(path))`.
///
/// # Errors
/// Propagates any [`garde::Error`] from [`mcp_cwd`] when `value` is `Some(Some(path))`.
pub(crate) fn optional_double_mcp_cwd(
    value: &Option<Option<String>>,
    context: &(),
) -> garde::Result {
    if let Some(Some(cwd)) = value {
        mcp_cwd(cwd, context)?;
    }
    Ok(())
}

/// Validates an MCP environment variable list for `POST` creation (all entries must supply a value).
///
/// # Errors
/// Returns a [`garde::Error`] when the list exceeds [`MCP_MAX_ENV_VARS`], contains duplicate or
/// non-POSIX keys, uses reserved `LOCALCHAT_*` keys, omits a value, or has an oversized/NUL value.
pub(crate) fn mcp_create_env(entries: &[McpEnvPatch], _context: &()) -> garde::Result {
    validate_mcp_env_list(entries, true)
}

/// Validates an optional MCP environment variable patch list for `PATCH` updates (`value: None`
/// preserves an existing saved secret value).
///
/// # Errors
/// Propagates any [`garde::Error`] from [`validate_mcp_env_list`] when `entries` is `Some`.
pub(crate) fn optional_mcp_patch_env(
    entries: &Option<Vec<McpEnvPatch>>,
    _context: &(),
) -> garde::Result {
    if let Some(entries) = entries {
        validate_mcp_env_list(entries, false)?;
    }
    Ok(())
}

/// Shared validator for MCP environment variable lists on create (`require_value = true`) and
/// patch (`require_value = false`).
fn validate_mcp_env_list(entries: &[McpEnvPatch], require_value: bool) -> garde::Result {
    if entries.len() > MCP_MAX_ENV_VARS {
        return Err(garde::Error::new(
            "at most 32 environment variables are allowed",
        ));
    }
    let mut seen = HashSet::with_capacity(entries.len());
    for entry in entries {
        let key = entry.key.as_str();
        if !is_valid_posix_env_key(key) {
            return Err(garde::Error::new(
                "environment variable names must match [A-Za-z_][A-Za-z0-9_]*",
            ));
        }
        let upper = key.to_ascii_uppercase();
        if upper.starts_with("LOCALCHAT_") {
            return Err(garde::Error::new(
                "LOCALCHAT_* environment variables are reserved",
            ));
        }
        if !seen.insert(upper) {
            return Err(garde::Error::new("duplicate environment variable name"));
        }
        match &entry.value {
            Some(val) => {
                if val.len() > MCP_MAX_ENV_VALUE_BYTES {
                    return Err(garde::Error::new(
                        "environment variable value exceeds maximum length",
                    ));
                }
                if val.contains('\0') {
                    return Err(garde::Error::new(
                        "environment variable value must not contain NUL bytes",
                    ));
                }
            }
            None if require_value => {
                return Err(garde::Error::new(
                    "environment variable value is required when creating a server",
                ));
            }
            None => {}
        }
    }
    Ok(())
}

/// Returns `true` when `key` is a valid non-empty POSIX environment variable identifier
/// (`^[A-Za-z_][A-Za-z0-9_]*$`).
fn is_valid_posix_env_key(key: &str) -> bool {
    let mut bytes = key.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    if !(first.is_ascii_alphabetic() || first == b'_') {
        return false;
    }
    bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// Validates an MCP tool-call timeout within [`MCP_MIN_TIMEOUT_SECS`]..=[`MCP_MAX_TIMEOUT_SECS`].
///
/// # Errors
/// Returns a [`garde::Error`] when `value` falls outside `5..=300` seconds.
pub(crate) fn mcp_timeout_secs(value: &u32, _context: &()) -> garde::Result {
    if !(MCP_MIN_TIMEOUT_SECS..=MCP_MAX_TIMEOUT_SECS).contains(value) {
        return Err(garde::Error::new("must be between 5 and 300 seconds"));
    }
    Ok(())
}

/// Validates an optional MCP tool-call timeout when present.
///
/// # Errors
/// Propagates any [`garde::Error`] from [`mcp_timeout_secs`] when `value` is `Some`.
pub(crate) fn optional_mcp_timeout_secs(value: &Option<u32>, context: &()) -> garde::Result {
    if let Some(secs) = value {
        mcp_timeout_secs(secs, context)?;
    }
    Ok(())
}

/// Validates a conversation search query, rejecting blank text and trimmed queries longer than
/// [`CONVERSATION_SEARCH_MAX_QUERY_CHARS`] characters.
///
/// # Errors
/// Returns a [`garde::Error`] when `value` is blank or exceeds `200` trimmed characters.
pub(crate) fn search_query(value: &str, _context: &()) -> garde::Result {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(garde::Error::new("must not be empty"));
    }
    if trimmed.chars().count() > CONVERSATION_SEARCH_MAX_QUERY_CHARS {
        return Err(garde::Error::new("must be at most 200 characters"));
    }
    Ok(())
}

/// Validates an optional conversation search result limit (`1..=50`).
///
/// # Errors
/// Returns a [`garde::Error`] when `value` is `Some(0)` or exceeds
/// [`CONVERSATION_SEARCH_MAX_LIMIT`].
pub(crate) fn optional_search_limit(value: &Option<usize>, _context: &()) -> garde::Result {
    if let Some(limit) = value
        && !(1..=CONVERSATION_SEARCH_MAX_LIMIT).contains(limit)
    {
        return Err(garde::Error::new("must be between 1 and 50"));
    }
    Ok(())
}

/// Validates that `mode=print` is requested only for [`ExportFormat::Html`] exports.
///
/// # Errors
/// Returns a [`garde::Error`] when `mode` is [`ExportMode::Print`] while `format` is not HTML.
pub(crate) fn export_mode_for_format(
    format: ExportFormat,
) -> impl FnOnce(&ExportMode, &()) -> garde::Result {
    move |mode, _context| {
        if *mode == ExportMode::Print && format != ExportFormat::Html {
            return Err(garde::Error::new(
                "print mode is only supported for html export",
            ));
        }
        Ok(())
    }
}
