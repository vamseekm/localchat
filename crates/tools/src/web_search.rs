//! Built-in `web_search` tool backed by [`ResearchClient`] (DuckDuckGo search + page reading).

use std::collections::HashSet;
use std::sync::Arc;

use futures::{channel::mpsc::UnboundedSender, future::join_all};
use protocol::{
    ResearchPhase, ResearchStatus, StreamEvent, ToolDefinition, WEB_SEARCH_TOOL_NAME, WebSource,
};
use research::{PageContent, ResearchClient, SearchResult};

use crate::{
    error::ToolError,
    interface::{
        Tool, ToolContext, ToolFuture, ToolOutput, normalize_source_key, parse_string_argument,
    },
};

const MAX_SEARCH_RESULTS: usize = 5;
const MAX_FETCHED_PAGES: usize = 3;
const MAX_QUERY_CHARS: usize = 200;
const MAX_PAGE_EXCERPT_CHARS: usize = 2_400;
const MAX_RESPONSE_CHARS: usize = 8_000;

const WEB_SEARCH_DESCRIPTION: &str = "Search the web with DuckDuckGo and read top web pages for \
current facts, recent versions, or external references.";

const WEB_SEARCH_PARAMETERS_JSON: &str = "\
{\"type\":\"object\",\"properties\":{\"query\":{\"type\":\"string\",\"description\":\"Concise search query.\"}},\"required\":[\"query\"]}";

const CITATION_REMINDER: &str = "\n\nCite sources inline with [1], [2], etc.";

/// Built-in `"web_search"` [`Tool`] backed by [`ResearchClient`] (DuckDuckGo search + page
/// reading).
pub struct WebSearchTool {
    client: Arc<ResearchClient>,
}

impl WebSearchTool {
    /// Creates a [`WebSearchTool`] wrapping `client`.
    pub fn new(client: Arc<ResearchClient>) -> Self {
        Self { client }
    }
}

impl Tool for WebSearchTool {
    /// Returns the JSON Schema [`ToolDefinition`] for `web_search`.
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: WEB_SEARCH_TOOL_NAME.to_string(),
            description: WEB_SEARCH_DESCRIPTION.to_string(),
            parameters_json: WEB_SEARCH_PARAMETERS_JSON.to_string(),
        }
    }

    /// Returns [`WEB_SEARCH_TOOL_NAME`] (`"web_search"`).
    fn name(&self) -> &'static str {
        WEB_SEARCH_TOOL_NAME
    }

    /// Parses the JSON `query` argument, searches DuckDuckGo, fetches top pages concurrently,
    /// registers cited [`WebSource`] entries into `ctx`, emits live [`StreamEvent::ResearchStatus`]
    /// frames, and returns bounded numbered excerpts for inference weights.
    ///
    /// # Errors
    /// Returns [`ToolError::InvalidInput`] if `arguments_json` is invalid or `query` is blank, or
    /// [`ToolError::Execution`] if search fails or returns no results.
    fn execute<'a>(
        &'a self,
        arguments_json: &'a str,
        ctx: &'a mut ToolContext,
        status_tx: &'a UnboundedSender<StreamEvent>,
    ) -> ToolFuture<'a, Result<ToolOutput, ToolError>> {
        Box::pin(async move {
            let query = parse_search_query(arguments_json)?;

            // Phase 1: Search DuckDuckGo and emit live searching status.
            let _ = status_tx.unbounded_send(StreamEvent::ResearchStatus(ResearchStatus {
                phase: ResearchPhase::Searching,
                detail: query.clone(),
            }));
            let results = self
                .client
                .search(&query, MAX_SEARCH_RESULTS)
                .await
                .map_err(|err| ToolError::Execution(err.to_string()))?;
            if results.is_empty() {
                return Err(ToolError::Execution(format!(
                    "no web results found for `{query}`"
                )));
            }

            // Phase 2: Fetch top pages concurrently while reporting target hosts.
            let targets: Vec<String> = results
                .iter()
                .take(MAX_FETCHED_PAGES)
                .map(|r| r.url.clone())
                .collect();
            let hosts: Vec<String> = targets.iter().map(|u| display_host(u)).collect();
            let _ = status_tx.unbounded_send(StreamEvent::ResearchStatus(ResearchStatus {
                phase: ResearchPhase::Reading,
                detail: hosts.join(", "),
            }));

            let fetches = targets
                .into_iter()
                .map(|url| async move { self.client.fetch_page(&url).await.ok() });
            let docs: Vec<PageContent> = join_all(fetches).await.into_iter().flatten().collect();

            // Phase 3: Register deduplicated global sources and format bounded excerpts.
            let model_content = format_web_response(&docs, &results, ctx);
            Ok(ToolOutput {
                model_content,
                stream_token: None,
            })
        })
    }
}

/// Parses and normalizes the `query` argument from `arguments_json` (trimmed, max 200 chars).
///
/// # Errors
/// Returns [`ToolError::InvalidInput`] if `arguments_json` cannot be parsed or `query` is blank.
pub(crate) fn parse_search_query(arguments_json: &str) -> Result<String, ToolError> {
    let raw = parse_string_argument(arguments_json, "query")?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ToolError::InvalidInput(
            "search query must not be empty".to_string(),
        ));
    }
    let bounded: String = trimmed.chars().take(MAX_QUERY_CHARS).collect();
    Ok(bounded.trim_end().to_string())
}

/// Registers sources into `ctx` with stable turn-wide indices and formats capped page excerpts and
/// fallback snippets within [`MAX_RESPONSE_CHARS`].
fn format_web_response(
    docs: &[PageContent],
    results: &[SearchResult],
    ctx: &mut ToolContext,
) -> String {
    let mut seen_in_call = HashSet::new();
    let mut raw_sections = Vec::new();
    let mut has_sources = false;

    for doc in docs {
        let key = normalize_source_key(&doc.url);
        if !seen_in_call.insert(key.clone()) {
            continue;
        }
        let snippet = results
            .iter()
            .find(|r| normalize_source_key(&r.url) == key)
            .map(|r| r.snippet.clone())
            .filter(|s| !s.is_empty());
        let title = if doc.title.trim().is_empty() {
            doc.url.clone()
        } else {
            doc.title.clone()
        };
        let idx = ctx.register_source(WebSource {
            title: title.clone(),
            url: doc.url.clone(),
            snippet,
        });
        has_sources = true;
        let excerpt = truncate_chars(&doc.text, MAX_PAGE_EXCERPT_CHARS);
        raw_sections.push(format!("[{idx}] {title} ({})\n{excerpt}", doc.url));
    }

    for res in results {
        let key = normalize_source_key(&res.url);
        if !seen_in_call.insert(key) {
            continue;
        }
        let snippet = res.snippet.trim();
        let idx = ctx.register_source(WebSource {
            title: res.title.clone(),
            url: res.url.clone(),
            snippet: (!snippet.is_empty()).then(|| snippet.to_string()),
        });
        has_sources = true;
        if snippet.is_empty() {
            raw_sections.push(format!("[{idx}] {} ({})", res.title, res.url));
        } else {
            raw_sections.push(format!("[{idx}] {} ({})\n{snippet}", res.title, res.url));
        }
    }

    // Cap total assembled response (including citation reminder) to MAX_RESPONSE_CHARS.
    let footer = if has_sources { CITATION_REMINDER } else { "" };
    let body_budget = MAX_RESPONSE_CHARS.saturating_sub(footer.chars().count());
    let mut out = String::new();
    let mut used_chars = 0usize;

    for section in raw_sections {
        let sep_len = if out.is_empty() { 0 } else { 2 };
        let remaining = body_budget.saturating_sub(used_chars + sep_len);
        if remaining == 0 {
            break;
        }
        let chunk = truncate_chars(&section, remaining);
        if !out.is_empty() {
            out.push_str("\n\n");
            used_chars += 2;
        }
        used_chars += chunk.chars().count();
        out.push_str(&chunk);
    }

    out.push_str(footer);
    out
}

/// Extracts a concise host label from a URL for live reading progress indicators.
fn display_host(raw: &str) -> String {
    let without_scheme = raw
        .strip_prefix("https://")
        .or_else(|| raw.strip_prefix("http://"))
        .unwrap_or(raw);
    let host = without_scheme.split('/').next().unwrap_or(raw);
    host.strip_prefix("www.").unwrap_or(host).to_string()
}

/// Truncates `text` to at most `max_chars` Unicode scalar values, appending `"..."` when trimmed.
fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    if max_chars <= 3 {
        return text.chars().take(max_chars).collect();
    }
    let prefix: String = text.chars().take(max_chars - 3).collect();
    format!("{}...", prefix.trim_end())
}
