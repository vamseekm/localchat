use std::collections::HashSet;
use std::sync::Arc;

use futures::{channel::mpsc::UnboundedSender, future::join_all};
use protocol::{ResearchPhase, ResearchStatus, StreamEvent, WebSource};
use research::{PageContent, ResearchClient, SearchResult};

use crate::{
    error::ToolError,
    interface::{Tool, ToolFuture, ToolOutput},
};

const MAX_SEARCH_RESULTS: usize = 5;
const MAX_FETCHED_PAGES: usize = 3;
const MAX_PAGE_EXCERPT_CHARS: usize = 2_400;

/// Built-in `"web_search"` [`Tool`] backed by [`ResearchClient`] (DuckDuckGo search + page reading).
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
    /// Returns `"web_search"`.
    fn name(&self) -> &'static str {
        "web_search"
    }

    /// Returns a concise description of the web search tool for model routing.
    fn description(&self) -> &'static str {
        "Search the web with DuckDuckGo and read top web pages for current facts or references."
    }

    /// Searches DuckDuckGo for `query`, fetches top pages concurrently, emits live
    /// [`StreamEvent::ResearchStatus`] updates, and returns formatted excerpts with cited
    /// [`WebSource`] entries.
    ///
    /// # Errors
    /// Returns [`ToolError::InvalidInput`] if `query` is blank, or [`ToolError::Execution`] if
    /// search fails and returns no results.
    fn execute<'a>(
        &'a self,
        query: &'a str,
        status_tx: &'a UnboundedSender<StreamEvent>,
    ) -> ToolFuture<'a, Result<ToolOutput, ToolError>> {
        Box::pin(async move {
            let query = query.trim();
            if query.is_empty() {
                return Err(ToolError::InvalidInput(
                    "search query must not be empty".to_string(),
                ));
            }

            // Phase 1: Search DuckDuckGo and emit live searching status.
            let _ = status_tx.unbounded_send(StreamEvent::ResearchStatus(ResearchStatus {
                phase: ResearchPhase::Searching,
                detail: query.to_string(),
            }));
            let results = self
                .client
                .search(query, MAX_SEARCH_RESULTS)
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

            // Phase 3: Format deduplicated evidence excerpts and cited WebSource list.
            Ok(format_web_output(&docs, &results))
        })
    }
}

/// Formats fetched pages and fallback snippets into a [`ToolOutput`] with cited sources.
fn format_web_output(docs: &[PageContent], results: &[SearchResult]) -> ToolOutput {
    let mut seen = HashSet::new();
    let mut sources = Vec::new();
    let mut sections = Vec::new();
    let mut summary_lines = Vec::new();

    for doc in docs {
        let key = doc.url.trim().trim_end_matches('/').to_string();
        if !seen.insert(key) {
            continue;
        }
        let snippet = results
            .iter()
            .find(|r| r.url.trim().trim_end_matches('/') == doc.url.trim().trim_end_matches('/'))
            .map(|r| r.snippet.clone())
            .filter(|s| !s.is_empty());
        let title = if doc.title.trim().is_empty() {
            doc.url.clone()
        } else {
            doc.title.clone()
        };
        let idx = sources.len() + 1;
        let excerpt = truncate_chars(&doc.text, MAX_PAGE_EXCERPT_CHARS);
        sections.push(format!("[{idx}] {title} ({})\n{excerpt}", doc.url));
        if summary_lines.len() < 3 {
            summary_lines.push(format!(
                "- {title} ({}): {}",
                doc.url,
                truncate_chars(&doc.text, 400)
            ));
        }
        sources.push(WebSource {
            title,
            url: doc.url.clone(),
            snippet,
        });
    }

    for res in results {
        let key = res.url.trim().trim_end_matches('/').to_string();
        if !seen.insert(key) {
            continue;
        }
        let idx = sources.len() + 1;
        let snippet = res.snippet.trim();
        if snippet.is_empty() {
            sections.push(format!("[{idx}] {} ({})", res.title, res.url));
        } else {
            sections.push(format!("[{idx}] {} ({})\n{snippet}", res.title, res.url));
        }
        if summary_lines.len() < 3 {
            summary_lines.push(format!("- {} ({}): {snippet}", res.title, res.url));
        }
        sources.push(WebSource {
            title: res.title.clone(),
            url: res.url.clone(),
            snippet: (!snippet.is_empty()).then(|| snippet.to_string()),
        });
    }

    ToolOutput {
        summary: summary_lines.join("\n"),
        content: sections.join("\n\n"),
        sources,
    }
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
