//! Pure JSON-RPC 2.0 and MCP message types, schema normalization, wire-name slugging, content
//! extraction, output capping, and secret redaction for local stdio MCP servers.

use std::collections::{BTreeMap, HashMap};

use protocol::{PYTHON_TOOL_NAME, WEB_SEARCH_TOOL_NAME};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// Primary MCP protocol version advertised during `initialize`.
pub(crate) const MCP_PROTOCOL_VERSION: &str = "2025-03-26";

/// Earlier MCP protocol version accepted when negotiated by the server.
pub(crate) const MCP_COMPAT_PROTOCOL_VERSION: &str = "2024-11-05";

/// Maximum `tools/list` pages followed during one discovery pass to prevent infinite cursor loops.
pub(crate) const MAX_TOOLS_LIST_PAGES: usize = 16;

/// Maximum raw tools retained per server during discovery.
pub(crate) const MAX_DISCOVERED_TOOLS_PER_SERVER: usize = 256;

/// Maximum description length advertised to inference weights (`512` Unicode chars).
pub(crate) const MAX_TOOL_DESCRIPTION_CHARS: usize = 512;

/// Maximum wire tool-name length advertised to inference weights (`64` ASCII chars).
pub(crate) const MAX_EXPOSED_TOOL_NAME_LEN: usize = 64;

/// Maximum characters returned to inference weights from one MCP tool call (`8,000` chars).
pub(crate) const MCP_MODEL_OUTPUT_MAX_CHARS: usize = 8_000;

/// Maximum UTF-8 bytes stored inside one `<mcp_call>` UI disclosure record (`16 KiB`).
pub(crate) const MCP_UI_OUTPUT_MAX_BYTES: usize = 16_384;

/// Minimum byte length for an environment variable value to be redacted from outputs/diagnostics
/// (avoids corrupting short non-secret flags like `"0"`, `"1"`, or `"yes"`).
const MIN_REDACT_SECRET_BYTES: usize = 4;

/// Outgoing JSON-RPC 2.0 request envelope.
#[derive(Debug, Serialize)]
pub(crate) struct RpcRequest<'a> {
    pub(crate) jsonrpc: &'static str,
    pub(crate) id: u64,
    pub(crate) method: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) params: Option<Value>,
}

/// Outgoing JSON-RPC 2.0 notification envelope (no `id`).
#[derive(Debug, Serialize)]
pub(crate) struct RpcNotification<'a> {
    pub(crate) jsonrpc: &'static str,
    pub(crate) method: &'a str,
}

/// Outgoing JSON-RPC 2.0 error reply used to reject unsupported server-to-client requests so
/// servers never deadlock waiting for a response.
#[derive(Debug, Serialize)]
pub(crate) struct RpcErrorReply<'a> {
    pub(crate) jsonrpc: &'static str,
    pub(crate) id: Value,
    pub(crate) error: RpcErrorObject<'a>,
}

/// JSON-RPC 2.0 error body attached to [`RpcErrorReply`].
#[derive(Debug, Serialize)]
pub(crate) struct RpcErrorObject<'a> {
    pub(crate) code: i64,
    pub(crate) message: &'a str,
}

/// JSON-RPC 2.0 error object received from a server.
#[derive(Debug, Deserialize)]
pub(crate) struct IncomingRpcError {
    pub(crate) code: i64,
    pub(crate) message: String,
}

/// Parsed incoming JSON-RPC 2.0 message from an MCP server's stdout.
#[derive(Debug)]
pub(crate) enum IncomingRpc {
    Response {
        id: u64,
        result: Option<Value>,
        error: Option<IncomingRpcError>,
    },
    ServerRequest {
        id: Value,
    },
    Notification {
        method: String,
    },
    Ignore,
}

/// Result payload of MCP `initialize`.
#[derive(Debug, Deserialize)]
pub(crate) struct InitializeResult {
    #[serde(rename = "protocolVersion")]
    pub(crate) protocol_version: String,
}

/// Raw tool entry returned by MCP `tools/list`.
#[derive(Debug, Deserialize)]
pub(crate) struct RawMcpTool {
    pub(crate) name: String,
    #[serde(default)]
    pub(crate) description: Option<String>,
    #[serde(default, rename = "inputSchema")]
    pub(crate) input_schema: Option<Value>,
}

/// Result payload of one MCP `tools/list` page.
#[derive(Debug, Deserialize)]
pub(crate) struct ToolsListResult {
    #[serde(default)]
    pub(crate) tools: Vec<RawMcpTool>,
    #[serde(default, rename = "nextCursor")]
    pub(crate) next_cursor: Option<String>,
}

/// Result payload of MCP `tools/call`.
#[derive(Debug, Deserialize)]
pub(crate) struct ToolCallResult {
    #[serde(default)]
    pub(crate) content: Vec<Value>,
    #[serde(default, rename = "isError")]
    pub(crate) is_error: bool,
    #[serde(default, rename = "structuredContent")]
    pub(crate) structured_content: Option<Value>,
}

/// Parses one raw stdout JSON line into a discriminated [`IncomingRpc`] message.
///
/// Non-object or non-JSON lines return [`IncomingRpc::Ignore`] so startup banners on stdout do
/// not crash the reader pump.
pub(crate) fn parse_incoming_line(line: &str) -> IncomingRpc {
    let trimmed = line.trim();
    if !trimmed.starts_with('{') {
        return IncomingRpc::Ignore;
    }
    let Ok(Value::Object(mut map)) = serde_json::from_str::<Value>(trimmed) else {
        return IncomingRpc::Ignore;
    };

    // Messages carrying a `method` field are either server-to-client requests (with `id`) or
    // server notifications (without `id`).
    if let Some(method) = map.remove("method").and_then(|v| match v {
        Value::String(s) => Some(s),
        _ => None,
    }) {
        if let Some(id) = map.remove("id")
            && !id.is_null()
        {
            return IncomingRpc::ServerRequest { id };
        }
        return IncomingRpc::Notification { method };
    }

    // Otherwise expect a JSON-RPC response matching one of our numeric request IDs.
    let Some(id) = map.remove("id").and_then(|v| v.as_u64()) else {
        return IncomingRpc::Ignore;
    };
    let error = map
        .remove("error")
        .and_then(|v| serde_json::from_value::<IncomingRpcError>(v).ok());
    let result = map.remove("result");
    IncomingRpc::Response { id, result, error }
}

/// Returns `true` when `version` is one of the MCP protocol versions supported by this client.
pub(crate) fn is_supported_protocol_version(version: &str) -> bool {
    matches!(version, MCP_PROTOCOL_VERSION | MCP_COMPAT_PROTOCOL_VERSION)
}

/// Normalizes an optional MCP tool description to a concise single-block string of at most
/// [`MAX_TOOL_DESCRIPTION_CHARS`] Unicode scalar values.
pub(crate) fn normalize_tool_description(raw: Option<&str>) -> String {
    let trimmed = raw.unwrap_or("").trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let (capped, _) = truncate_chars(trimmed, MAX_TOOL_DESCRIPTION_CHARS);
    capped
}

/// Normalizes an optional MCP tool `inputSchema` into a compact JSON Schema object string
/// guaranteed to carry `"type": "object"` and `"properties"`.
pub(crate) fn normalize_parameters_json(schema: Option<&Value>) -> String {
    let mut obj = match schema {
        Some(Value::Object(map)) => map.clone(),
        _ => Map::new(),
    };
    obj.entry("type".to_string())
        .or_insert_with(|| Value::String("object".to_string()));
    if !matches!(obj.get("type"), Some(Value::String(t)) if t == "object") {
        obj.insert("type".to_string(), Value::String("object".to_string()));
    }
    obj.entry("properties".to_string())
        .or_insert_with(|| Value::Object(Map::new()));
    serde_json::to_string(&Value::Object(obj))
        .unwrap_or_else(|_| r#"{"type":"object","properties":{}}"#.to_string())
}

/// Assigns deterministic, collision-free, `<= 64`-character wire tool names (`[a-z0-9_-]`) of the
/// form `mcp__<server_slug>__<tool_slug>`, appending a deterministic 8-hex FNV-1a suffix only on
/// length truncation or collision.
pub(crate) fn assign_exposed_names(entries: &[(String, String, String)]) -> Vec<String> {
    let bases: Vec<String> = entries
        .iter()
        .map(|(_, server_name, tool_name)| {
            let server_slug = slugify_component(server_name, "server");
            let tool_slug = slugify_component(tool_name, "tool");
            format!("mcp__{server_slug}__{tool_slug}")
        })
        .collect();

    // Count base-name frequencies so any colliding base triggers deterministic hashing for every
    // colliding entry (keeping names independent of server ordering).
    let mut counts: HashMap<String, usize> = HashMap::with_capacity(bases.len());
    for base in &bases {
        *counts.entry(base.clone()).or_insert(0) += 1;
    }

    let mut used: HashMap<String, usize> = HashMap::with_capacity(bases.len());
    let mut result = Vec::with_capacity(entries.len());
    for ((server_id, _, tool_name), base) in entries.iter().zip(bases) {
        let collides_builtin = base.eq_ignore_ascii_case(WEB_SEARCH_TOOL_NAME)
            || base.eq_ignore_ascii_case(PYTHON_TOOL_NAME);
        let needs_hash = base.len() > MAX_EXPOSED_TOOL_NAME_LEN
            || counts.get(&base).copied().unwrap_or(0) > 1
            || collides_builtin;

        let mut candidate = if needs_hash {
            format_hashed_tool_name(&base, server_id, tool_name, 0)
        } else {
            base.clone()
        };

        // Guard against the vanishingly rare 32-bit/64-bit hash collision across distinct entries.
        let mut salt: u64 = 1;
        while used.contains_key(&candidate) {
            candidate = format_hashed_tool_name(&base, server_id, tool_name, salt);
            salt += 1;
        }
        used.insert(candidate.clone(), 1);
        result.push(candidate);
    }
    result
}

/// Formats `<truncated_base>_<8hex>` fitting strictly within [`MAX_EXPOSED_TOOL_NAME_LEN`].
fn format_hashed_tool_name(base: &str, server_id: &str, tool_name: &str, salt: u64) -> String {
    let digest = fnv1a_64(server_id, tool_name, salt);
    let suffix = format!("_{:08x}", (digest & 0xffff_ffff) as u32);
    let max_prefix = MAX_EXPOSED_TOOL_NAME_LEN - suffix.len();
    let trimmed = base[..base.len().min(max_prefix)].trim_end_matches('_');
    let prefix = if trimmed.is_empty() { "mcp" } else { trimmed };
    format!("{prefix}{suffix}")
}

/// Computes a deterministic 64-bit FNV-1a hash for disambiguating truncated or colliding MCP tool
/// names without adding an external hashing dependency.
fn fnv1a_64(server_id: &str, tool_name: &str, salt: u64) -> u64 {
    const OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;

    let mut hash = OFFSET_BASIS;
    for byte in server_id
        .bytes()
        .chain(std::iter::once(0))
        .chain(tool_name.bytes())
        .chain(salt.to_le_bytes())
    {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(PRIME);
    }
    hash
}

/// Converts an arbitrary label into a lowercase `[a-z0-9_-]` slug segment, collapsing unsupported
/// characters into single `_` separators and falling back to `fallback` when empty.
fn slugify_component(raw: &str, fallback: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut prev_sep = false;
    for ch in raw.chars() {
        let lower = ch.to_ascii_lowercase();
        if lower.is_ascii_lowercase() || lower.is_ascii_digit() || lower == '-' {
            out.push(lower);
            prev_sep = false;
        } else if !prev_sep && !out.is_empty() {
            out.push('_');
            prev_sep = true;
        }
    }
    let trimmed = out.trim_matches('_');
    if trimmed.is_empty() {
        fallback.to_string()
    } else {
        trimmed.to_string()
    }
}

/// Parses a JSON object (or double-encoded JSON object string) for MCP `tools/call` arguments,
/// treating blank strings as an empty JSON object `{}` so zero-argument tool calls succeed.
///
/// # Errors
/// Returns a descriptive error string when `raw` is malformed JSON or not a JSON object.
pub(crate) fn parse_tool_arguments(raw: &str) -> Result<Map<String, Value>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(Map::new());
    }
    let parsed: Value =
        serde_json::from_str(trimmed).map_err(|err| format!("invalid JSON arguments: {err}"))?;
    match parsed {
        Value::Object(map) => Ok(map),
        Value::String(inner) => match serde_json::from_str::<Value>(inner.trim()) {
            Ok(Value::Object(map)) => Ok(map),
            _ => Err("tool arguments must be a JSON object".to_string()),
        },
        _ => Err("tool arguments must be a JSON object".to_string()),
    }
}

/// Extracts concise plain-text content from an MCP `tools/call` result, summarizing binary image,
/// audio, and blob resource payloads without leaking raw base64 data.
pub(crate) fn extract_tool_call_text(result: &ToolCallResult) -> String {
    let mut parts = Vec::new();
    for item in &result.content {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let item_type = obj.get("type").and_then(Value::as_str).unwrap_or("unknown");
        match item_type {
            "text" => {
                if let Some(text) = obj.get("text").and_then(Value::as_str)
                    && !text.is_empty()
                {
                    parts.push(text.to_string());
                }
            }
            "image" | "audio" => {
                let mime = obj
                    .get("mimeType")
                    .and_then(Value::as_str)
                    .unwrap_or("application/octet-stream");
                let approx_bytes = obj
                    .get("data")
                    .and_then(Value::as_str)
                    .map(estimate_base64_bytes)
                    .unwrap_or(0);
                parts.push(format!("[{item_type}: {mime}, ~{approx_bytes} bytes]"));
            }
            "resource" => {
                if let Some(res) = obj.get("resource").and_then(Value::as_object) {
                    let uri = res.get("uri").and_then(Value::as_str).unwrap_or("unknown");
                    if let Some(text) = res.get("text").and_then(Value::as_str)
                        && !text.is_empty()
                    {
                        parts.push(format!("[resource: {uri}]\n{text}"));
                    } else {
                        let mime = res
                            .get("mimeType")
                            .and_then(Value::as_str)
                            .unwrap_or("application/octet-stream");
                        let approx_bytes = res
                            .get("blob")
                            .and_then(Value::as_str)
                            .map(estimate_base64_bytes)
                            .unwrap_or(0);
                        parts.push(format!("[resource: {uri} ({mime}, ~{approx_bytes} bytes)]"));
                    }
                }
            }
            "resource_link" => {
                let name = obj
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("resource");
                let uri = obj.get("uri").and_then(Value::as_str).unwrap_or("");
                if uri.is_empty() {
                    parts.push(format!("[resource link: {name}]"));
                } else {
                    parts.push(format!("[resource link: {name} ({uri})]"));
                }
            }
            other => {
                parts.push(format!("[{other} content]"));
            }
        }
    }

    if parts.is_empty()
        && let Some(structured) = &result.structured_content
        && !structured.is_null()
        && let Ok(json) = serde_json::to_string_pretty(structured)
    {
        parts.push(json);
    }

    parts.join("\n\n")
}

/// Estimates decoded byte count from a base64 payload string without allocating decoded bytes.
fn estimate_base64_bytes(encoded: &str) -> usize {
    let trimmed = encoded.trim();
    let pad = trimmed.bytes().rev().take(2).filter(|&b| b == b'=').count();
    (trimmed.len() * 3) / 4 - pad.min((trimmed.len() * 3) / 4)
}

/// Replaces configured secret environment variable values (at least [`MIN_REDACT_SECRET_BYTES`]
/// bytes long, sorted longest-first) in `text` with `"[REDACTED]"`.
pub(crate) fn redact_secrets(text: &str, env: &BTreeMap<String, String>) -> String {
    if text.is_empty() || env.is_empty() {
        return text.to_string();
    }
    let mut secrets: Vec<&str> = env
        .values()
        .map(String::as_str)
        .filter(|val| val.len() >= MIN_REDACT_SECRET_BYTES)
        .collect();
    if secrets.is_empty() {
        return text.to_string();
    }
    secrets.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
    secrets.dedup();

    let mut redacted = text.to_string();
    for secret in secrets {
        if redacted.contains(secret) {
            redacted = redacted.replace(secret, "[REDACTED]");
        }
    }
    redacted
}

/// Truncates `text` to at most [`MCP_MODEL_OUTPUT_MAX_CHARS`] Unicode scalar values for inference
/// weights, returning `(text, was_truncated)`.
pub(crate) fn cap_model_output(text: &str) -> (String, bool) {
    truncate_chars(text, MCP_MODEL_OUTPUT_MAX_CHARS)
}

/// Truncates `text` to at most [`MCP_UI_OUTPUT_MAX_BYTES`] UTF-8 bytes on a valid character
/// boundary for `<mcp_call>` UI disclosure cards, returning `(text, was_truncated)`.
pub(crate) fn cap_ui_output(text: &str) -> (String, bool) {
    if text.len() <= MCP_UI_OUTPUT_MAX_BYTES {
        return (text.to_string(), false);
    }
    let mut end = MCP_UI_OUTPUT_MAX_BYTES.saturating_sub(3);
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    (format!("{}...", text[..end].trim_end()), true)
}

/// Truncates `text` to at most `max_chars` Unicode scalar values, appending `"..."` when trimmed.
fn truncate_chars(text: &str, max_chars: usize) -> (String, bool) {
    if text.chars().count() <= max_chars {
        return (text.to_string(), false);
    }
    if max_chars <= 3 {
        return (text.chars().take(max_chars).collect(), true);
    }
    let prefix: String = text.chars().take(max_chars - 3).collect();
    (format!("{}...", prefix.trim_end()), true)
}
