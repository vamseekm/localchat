use std::collections::HashSet;

use protocol::{ChatMessage, ParsedMessage, Role, WebSource};

use crate::interface::{ToolCall, ToolOutput};

const MAX_ARGUMENT_CHARS: usize = 160;
const MAX_TOTAL_CONTEXT_CHARS: usize = 10_000;

/// Prompt builders and tool-call parsers shared by [`crate::ToolRegistry`].
pub struct ToolPrompt;

impl ToolPrompt {
    /// Builds a tool-routing prompt listing available `(name, description)` tools so the model can
    /// emit `TOOL: <name> | <argument>` calls (or `SEARCH: <query>` for `web_search`), or reply
    /// `NO_TOOL` when no tool is needed.
    pub fn decision_messages(history: &[ChatMessage], tools: &[(&str, &str)]) -> Vec<ChatMessage> {
        let tool_list = tools
            .iter()
            .map(|(name, desc)| format!("- {name}: {desc}"))
            .collect::<Vec<_>>()
            .join("\n");
        let context = recent_history_summary(history, 4);
        let prompt = format!(
            "You have access to these tools:\n{tool_list}\n\n\
             Decide whether the user's latest message needs a tool (for example: current events, recent versions, live facts, or external references).\n\
             If a tool is needed, output 1 or 2 lines in this exact format:\n\
             TOOL: <tool_name> | <argument>\n\
             (For web_search you may also write: SEARCH: <short query>)\n\
             If you can answer accurately without any tool, reply with exactly:\n\
             NO_TOOL\n\n\
             Conversation:\n{context}"
        );
        vec![ChatMessage {
            role: Role::User,
            content: prompt,
        }]
    }

    /// Parses up to `max_calls` explicit tool calls (`TOOL: <name> | <arg>` or `SEARCH: <query>`)
    /// from raw model output, stripping any `<think>` block and returning an empty list when the
    /// model declines to call a tool.
    pub fn parse_calls(
        raw: &str,
        allowed_tools: &[&str],
        seen_calls: &[ToolCall],
        max_calls: usize,
    ) -> Vec<ToolCall> {
        if max_calls == 0 || allowed_tools.is_empty() {
            return Vec::new();
        }
        let answer = ParsedMessage::parse(raw).answer;
        let trimmed = answer.trim();
        if trimmed.is_empty()
            || trimmed.eq_ignore_ascii_case("no_tool")
            || trimmed.eq_ignore_ascii_case("no_search")
            || trimmed.eq_ignore_ascii_case("done")
        {
            return Vec::new();
        }

        let allowed: HashSet<String> = allowed_tools
            .iter()
            .map(|name| name.to_ascii_lowercase())
            .collect();
        let mut seen: HashSet<(String, String)> = seen_calls
            .iter()
            .map(|c| {
                (
                    c.name.to_ascii_lowercase(),
                    c.argument.trim().to_ascii_lowercase(),
                )
            })
            .collect();
        let mut out = Vec::new();

        for line in answer.lines() {
            let stripped = strip_list_prefix(line);
            let Some((raw_name, raw_arg)) = parse_tool_line(stripped) else {
                continue;
            };
            let name = raw_name.to_ascii_lowercase();
            if !allowed.contains(&name) {
                continue;
            }
            let argument = normalize_argument(raw_arg);
            if argument.is_empty() {
                continue;
            }
            let key = (name.clone(), argument.to_ascii_lowercase());
            if seen.insert(key) {
                out.push(ToolCall { name, argument });
                if out.len() >= max_calls {
                    break;
                }
            }
        }

        out
    }

    /// Builds a follow-up decision prompt asking whether the gathered tool results are enough
    /// (`DONE`) or if one more tool call is needed.
    pub fn followup_messages(
        history: &[ChatMessage],
        tools: &[(&str, &str)],
        evidence_summary: &str,
    ) -> Vec<ChatMessage> {
        let question = latest_user_question(history);
        let tool_names = tools
            .iter()
            .map(|(name, _)| *name)
            .collect::<Vec<_>>()
            .join(", ");
        let prompt = format!(
            "User question: {question}\n\
             Available tools: {tool_names}\n\n\
             Information gathered so far:\n{evidence_summary}\n\n\
             If this is enough to answer the question accurately, reply with exactly DONE.\n\
             Otherwise, output 1 follow-up tool call in this exact format:\n\
             TOOL: <tool_name> | <argument>"
        );
        vec![ChatMessage {
            role: Role::User,
            content: prompt,
        }]
    }

    /// Combines conversation `history` with collected [`ToolOutput`] blocks into a grounded prompt
    /// and a deduplicated [`WebSource`] citation list.
    pub fn build_grounded_messages(
        history: &[ChatMessage],
        outputs: &[ToolOutput],
    ) -> (Vec<ChatMessage>, Vec<WebSource>) {
        // Deduplicate cited sources across tool outputs and cap injected evidence length.
        let mut seen_urls = HashSet::new();
        let mut sources = Vec::new();
        let mut sections = Vec::new();
        let mut total_chars = 0usize;

        for output in outputs {
            for src in &output.sources {
                let key = src.url.trim().trim_end_matches('/').to_string();
                if seen_urls.insert(key) {
                    sources.push(src.clone());
                }
            }
            let text = output.content.trim();
            if text.is_empty() {
                continue;
            }
            let remaining = MAX_TOTAL_CONTEXT_CHARS.saturating_sub(total_chars);
            if remaining == 0 {
                break;
            }
            let chunk = truncate_chars(text, remaining);
            total_chars += chunk.len();
            sections.push(chunk);
        }

        if sections.is_empty() {
            return (history.to_vec(), sources);
        }

        let context_block = sections.join("\n\n");
        let citation_hint = if sources.is_empty() {
            "Use the tool results above to answer accurately."
        } else {
            "Use the tool results above to answer accurately. Cite sources inline with [1], [2], etc. \
             If the sources do not fully answer the question, state what is missing."
        };

        let mut grounded = history.to_vec();
        if let Some(last_user) = grounded.iter_mut().rev().find(|m| m.role == Role::User) {
            last_user.content = format!(
                "{}\n\nTool results:\n{context_block}\n\n{citation_hint}",
                last_user.content
            );
        }

        (grounded, sources)
    }
}

/// Parses either `TOOL: <name> | <arg>` or shorthand `SEARCH: <query>` from a trimmed line.
fn parse_tool_line(line: &str) -> Option<(&str, &str)> {
    if let Some(prefix) = line.get(..5)
        && prefix.eq_ignore_ascii_case("tool:")
    {
        let rest = line[5..].trim();
        let (name, arg) = rest.split_once('|').or_else(|| rest.split_once(':'))?;
        return Some((name.trim(), arg.trim()));
    }
    if let Some(prefix) = line.get(..7)
        && prefix.eq_ignore_ascii_case("search:")
    {
        return Some(("web_search", line[7..].trim()));
    }
    None
}

/// Returns the latest user message text in `history`, or an empty string when absent.
fn latest_user_question(history: &[ChatMessage]) -> &str {
    history
        .iter()
        .rev()
        .find(|m| m.role == Role::User)
        .map(|m| m.content.as_str())
        .unwrap_or("")
}

/// Renders the last `max_turns` conversation messages into a compact transcript for tool routing.
fn recent_history_summary(history: &[ChatMessage], max_turns: usize) -> String {
    let start = history.len().saturating_sub(max_turns);
    history[start..]
        .iter()
        .map(|msg| {
            let label = match msg.role {
                Role::User => "User",
                Role::Assistant => "Assistant",
            };
            let clean = ParsedMessage::parse(&msg.content).answer;
            format!("{label}: {}", truncate_chars(&clean, 400))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Strips leading bullets or list numbering from a candidate line.
fn strip_list_prefix(line: &str) -> &str {
    let mut trimmed = line.trim();
    trimmed = trimmed.trim_start_matches(['-', '*', '•']).trim_start();
    if let Some(rest) = strip_number_prefix(trimmed) {
        trimmed = rest;
    }
    trimmed
}

/// Strips a leading `1. ` or `2) ` numeric list marker when present.
fn strip_number_prefix(s: &str) -> Option<&str> {
    let digit_end = s.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digit_end == 0 {
        return None;
    }
    let after_digits = &s[digit_end..];
    let after_punct = after_digits
        .strip_prefix('.')
        .or_else(|| after_digits.strip_prefix(')'))?;
    Some(after_punct.trim_start())
}

/// Cleans surrounding quotes, collapses whitespace, and caps length on an extracted argument.
fn normalize_argument(arg: &str) -> String {
    let unquoted = arg
        .trim()
        .trim_matches(|c| c == '"' || c == '\'' || c == '`');
    let collapsed = unquoted.split_whitespace().collect::<Vec<_>>().join(" ");
    truncate_chars(&collapsed, MAX_ARGUMENT_CHARS)
}

/// Truncates `text` to at most `max_chars` Unicode scalar values.
fn truncate_chars(text: &str, max_chars: usize) -> String {
    let mut iter = text.chars();
    let prefix: String = iter.by_ref().take(max_chars).collect();
    if iter.next().is_some() {
        format!("{}...", prefix.trim_end())
    } else {
        prefix
    }
}
