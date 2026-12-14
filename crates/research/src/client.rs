use std::collections::HashSet;
use std::sync::Arc;

use serde::Deserialize;
use url::Url;

use crate::{
    error::ResearchError,
    html::{
        collapse_whitespace, decode_entities, extract_readable_text, extract_title,
        is_duckduckgo_challenge, parse_duckduckgo_html, strip_tags,
    },
    transport::{ReqwestTransport, WebTransport},
    url_guard::{display_host, normalize_url_key, validate_url},
};

const DDG_HTML_ENDPOINT: &str = "https://html.duckduckgo.com/html/";
const DDG_INSTANT_ENDPOINT: &str = "https://api.duckduckgo.com/";
const WIKIPEDIA_ENDPOINT: &str = "https://en.wikipedia.org/w/api.php";
const WIKIPEDIA_ORIGIN: &str = "https://en.wikipedia.org";
const MAX_PAGE_BYTES: usize = 256 * 1024;
const MAX_PAGE_CHARS: usize = 3_500;

/// One search result returned by [`ResearchClient::search`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchResult {
    pub title: String,
    pub url: String,
    pub snippet: String,
}

/// Readable text extracted from a fetched web page by [`ResearchClient::fetch_page`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageContent {
    pub url: String,
    pub title: String,
    pub text: String,
}

/// HTTP client for DuckDuckGo web search and SSRF-guarded web page reading.
#[derive(Clone)]
pub struct ResearchClient {
    transport: Arc<dyn WebTransport>,
}

impl Default for ResearchClient {
    /// Constructs a [`ResearchClient`] targeting public DuckDuckGo endpoints with SSRF guards on.
    fn default() -> Self {
        Self::new()
    }
}

impl ResearchClient {
    /// Creates a [`ResearchClient`] using DuckDuckGo HTML search with official DuckDuckGo Instant
    /// Answer and Wikipedia fallbacks when DuckDuckGo HTML presents an anti-bot challenge.
    ///
    /// # Panics
    /// Panics only if the underlying `reqwest` TLS client cannot be initialized.
    pub fn new() -> Self {
        Self::with_transport(Arc::new(ReqwestTransport::new()))
    }

    /// Creates a [`ResearchClient`] backed by a custom [`WebTransport`] implementation.
    pub fn with_transport(transport: Arc<dyn WebTransport>) -> Self {
        Self { transport }
    }

    /// Searches DuckDuckGo for `query` and returns up to `max_results` deduplicated results.
    ///
    /// Queries DuckDuckGo HTML first. If DuckDuckGo HTML returns an anti-bot challenge or empty
    /// results, falls back to DuckDuckGo's official Instant Answer JSON API and Wikipedia's public
    /// search API without attempting to bypass any challenge.
    ///
    /// # Errors
    /// Returns [`ResearchError::InvalidInput`] if `query` is blank, or [`ResearchError::Network`]
    /// if all upstream search requests fail.
    pub async fn search(
        &self,
        query: &str,
        max_results: usize,
    ) -> Result<Vec<SearchResult>, ResearchError> {
        let query = query.trim();
        if query.is_empty() {
            return Err(ResearchError::InvalidInput(
                "search query must not be empty".to_string(),
            ));
        }
        if max_results == 0 {
            return Ok(Vec::new());
        }

        // Phase 1: Try DuckDuckGo HTML search first.
        let mut results = Vec::new();
        let mut seen = HashSet::new();
        let mut last_error: Option<String> = None;

        match self.search_duckduckgo_html(query, max_results).await {
            Ok(ddg_results) => extend_unique(&mut results, &mut seen, ddg_results, max_results),
            Err(err) => last_error = Some(err.to_string()),
        }

        // Phase 2: If DuckDuckGo HTML was challenged or returned nothing, query official APIs.
        if results.is_empty() {
            match self.search_duckduckgo_instant(query, max_results).await {
                Ok(instant_results) => {
                    extend_unique(&mut results, &mut seen, instant_results, max_results);
                }
                Err(err) => last_error = Some(err.to_string()),
            }
        }

        if results.len() < max_results.min(3) {
            match self.search_wikipedia(query, max_results).await {
                Ok(wiki_results) => {
                    extend_unique(&mut results, &mut seen, wiki_results, max_results);
                }
                Err(err) => {
                    if last_error.is_none() {
                        last_error = Some(err.to_string());
                    }
                }
            }
        }

        if results.is_empty()
            && let Some(err) = last_error
        {
            return Err(ResearchError::Network(err));
        }

        Ok(results)
    }

    /// Fetches `url`, validates scheme and host safety, caps the body size, and extracts readable
    /// plain text plus `<title>`.
    ///
    /// # Errors
    /// Returns [`ResearchError::InvalidInput`] for malformed URLs, [`ResearchError::BlockedUrl`]
    /// for disallowed schemes or private/local hosts, or [`ResearchError::Network`] on HTTP or
    /// content errors.
    pub async fn fetch_page(&self, url: &str) -> Result<PageContent, ResearchError> {
        // Phase 1: Validate URL scheme and host before opening any network socket.
        let parsed = validate_url(url)?;

        // Phase 2: Fetch bounded response and verify final redirect target.
        let resp = self
            .transport
            .get(
                parsed.as_str(),
                Some("text/html,text/plain;q=0.9,*/*;q=0.1"),
                Some(MAX_PAGE_BYTES),
            )
            .await?;

        let final_url = resp.final_url;
        let _ = validate_url(&final_url)?;

        if !(200..300).contains(&resp.status) {
            return Err(ResearchError::Network(format!(
                "page `{final_url}` returned HTTP {}",
                resp.status
            )));
        }

        let content_type = resp.content_type.to_ascii_lowercase();
        if !content_type.is_empty()
            && !content_type.contains("text/")
            && !content_type.contains("html")
            && !content_type.contains("xml")
            && !content_type.contains("json")
        {
            return Err(ResearchError::Network(format!(
                "unsupported content type `{content_type}` for `{final_url}`"
            )));
        }

        // Phase 3: Extract title and bounded readable plain text.
        let body = String::from_utf8_lossy(&resp.body);
        let title = extract_title(&body).unwrap_or_else(|| display_host(&final_url));
        let text = if content_type.contains("text/plain") {
            collapse_whitespace(&body)
                .chars()
                .take(MAX_PAGE_CHARS)
                .collect()
        } else {
            extract_readable_text(&body, MAX_PAGE_CHARS)
        };

        if text.trim().is_empty() {
            return Err(ResearchError::Network(format!(
                "no readable text extracted from `{final_url}`"
            )));
        }

        Ok(PageContent {
            url: final_url,
            title,
            text,
        })
    }

    /// Queries the DuckDuckGo HTML endpoint and parses organic results.
    async fn search_duckduckgo_html(
        &self,
        query: &str,
        max_results: usize,
    ) -> Result<Vec<SearchResult>, ResearchError> {
        let mut endpoint = Url::parse(DDG_HTML_ENDPOINT).map_err(|err| {
            ResearchError::InvalidInput(format!("invalid DuckDuckGo HTML endpoint: {err}"))
        })?;
        endpoint.query_pairs_mut().append_pair("q", query);

        let resp = self
            .transport
            .get(endpoint.as_str(), Some("text/html"), None)
            .await?;

        let body = String::from_utf8_lossy(&resp.body);
        if resp.status == 202 || is_duckduckgo_challenge(&body) {
            return Err(ResearchError::Network(
                "DuckDuckGo HTML search requested a human verification challenge".to_string(),
            ));
        }
        if !(200..300).contains(&resp.status) {
            return Err(ResearchError::Network(format!(
                "DuckDuckGo HTML search returned HTTP {}",
                resp.status
            )));
        }

        Ok(parse_duckduckgo_html(&body, max_results))
    }

    /// Queries DuckDuckGo's official Instant Answer JSON API.
    async fn search_duckduckgo_instant(
        &self,
        query: &str,
        max_results: usize,
    ) -> Result<Vec<SearchResult>, ResearchError> {
        let mut endpoint = Url::parse(DDG_INSTANT_ENDPOINT).map_err(|err| {
            ResearchError::InvalidInput(format!("invalid Instant Answer endpoint: {err}"))
        })?;
        endpoint
            .query_pairs_mut()
            .append_pair("q", query)
            .append_pair("format", "json")
            .append_pair("no_html", "1")
            .append_pair("skip_disambig", "1");

        let resp = self.transport.get(endpoint.as_str(), None, None).await?;
        if !(200..300).contains(&resp.status) {
            return Err(ResearchError::Network(format!(
                "DuckDuckGo API returned HTTP {}",
                resp.status
            )));
        }

        let payload: DdgInstantResponse = serde_json::from_slice(&resp.body).map_err(|err| {
            ResearchError::Network(format!("DuckDuckGo API decode failed: {err}"))
        })?;

        let mut out = Vec::new();
        if !payload.abstract_url.trim().is_empty() {
            let title = if !payload.heading.trim().is_empty() {
                payload.heading
            } else if !payload.abstract_source.trim().is_empty() {
                payload.abstract_source
            } else {
                display_host(&payload.abstract_url)
            };
            out.push(SearchResult {
                title,
                url: payload.abstract_url,
                snippet: payload.abstract_text,
            });
        }

        for item in payload.results {
            if out.len() >= max_results {
                break;
            }
            if !item.first_url.trim().is_empty() && !item.text.trim().is_empty() {
                out.push(SearchResult {
                    title: item.text.clone(),
                    url: item.first_url,
                    snippet: item.text,
                });
            }
        }

        for topic in payload.related_topics {
            if out.len() >= max_results {
                break;
            }
            collect_ddg_topic(topic, &mut out, max_results);
        }

        Ok(out)
    }

    /// Queries the public MediaWiki Wikipedia search API as an open-source fallback when
    /// DuckDuckGo HTML is challenged and Instant Answer has few or no matches.
    async fn search_wikipedia(
        &self,
        query: &str,
        max_results: usize,
    ) -> Result<Vec<SearchResult>, ResearchError> {
        let mut endpoint = Url::parse(WIKIPEDIA_ENDPOINT).map_err(|err| {
            ResearchError::InvalidInput(format!("invalid Wikipedia endpoint: {err}"))
        })?;
        let limit = max_results.min(5).to_string();
        endpoint
            .query_pairs_mut()
            .append_pair("action", "query")
            .append_pair("list", "search")
            .append_pair("srsearch", query)
            .append_pair("srlimit", &limit)
            .append_pair("format", "json");

        let resp = self.transport.get(endpoint.as_str(), None, None).await?;
        if !(200..300).contains(&resp.status) {
            return Err(ResearchError::Network(format!(
                "Wikipedia search returned HTTP {}",
                resp.status
            )));
        }

        let payload: WikipediaSearchResponse = serde_json::from_slice(&resp.body)
            .map_err(|err| ResearchError::Network(format!("Wikipedia decode failed: {err}")))?;

        let results = payload
            .query
            .map(|q| q.search)
            .unwrap_or_default()
            .into_iter()
            .take(max_results)
            .map(|hit| {
                let slug = hit.title.replace(' ', "_");
                let url = format!("{WIKIPEDIA_ORIGIN}/wiki/{slug}");
                let snippet = collapse_whitespace(&decode_entities(&strip_tags(&hit.snippet)));
                SearchResult {
                    title: hit.title,
                    url,
                    snippet,
                }
            })
            .collect();

        Ok(results)
    }
}

/// Appends unique [`SearchResult`] items keyed by normalized URL up to `max_total`.
fn extend_unique(
    dest: &mut Vec<SearchResult>,
    seen: &mut HashSet<String>,
    items: Vec<SearchResult>,
    max_total: usize,
) {
    for item in items {
        if dest.len() >= max_total {
            break;
        }
        let key = normalize_url_key(&item.url);
        if seen.insert(key) {
            dest.push(item);
        }
    }
}

/// Extracts a flat or grouped topic entry from DuckDuckGo's `RelatedTopics` array.
fn collect_ddg_topic(topic: DdgRelatedTopic, out: &mut Vec<SearchResult>, max_results: usize) {
    if out.len() >= max_results {
        return;
    }
    if let (Some(url), Some(text)) = (topic.first_url, topic.text)
        && !url.trim().is_empty()
        && !text.trim().is_empty()
    {
        let title = text
            .split(" - ")
            .next()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&text)
            .to_string();
        out.push(SearchResult {
            title,
            url,
            snippet: text,
        });
        return;
    }
    for nested in topic.topics {
        if out.len() >= max_results {
            break;
        }
        collect_ddg_topic(nested, out, max_results);
    }
}

#[derive(Debug, Deserialize)]
struct DdgInstantResponse {
    #[serde(default, rename = "Heading")]
    heading: String,
    #[serde(default, rename = "AbstractText")]
    abstract_text: String,
    #[serde(default, rename = "AbstractSource")]
    abstract_source: String,
    #[serde(default, rename = "AbstractURL")]
    abstract_url: String,
    #[serde(default, rename = "Results")]
    results: Vec<DdgResultItem>,
    #[serde(default, rename = "RelatedTopics")]
    related_topics: Vec<DdgRelatedTopic>,
}

#[derive(Debug, Deserialize)]
struct DdgResultItem {
    #[serde(default, rename = "FirstURL")]
    first_url: String,
    #[serde(default, rename = "Text")]
    text: String,
}

#[derive(Debug, Deserialize)]
struct DdgRelatedTopic {
    #[serde(default, rename = "FirstURL")]
    first_url: Option<String>,
    #[serde(default, rename = "Text")]
    text: Option<String>,
    #[serde(default, rename = "Topics")]
    topics: Vec<DdgRelatedTopic>,
}

#[derive(Debug, Deserialize)]
struct WikipediaSearchResponse {
    query: Option<WikipediaQuery>,
}

#[derive(Debug, Deserialize)]
struct WikipediaQuery {
    #[serde(default)]
    search: Vec<WikipediaSearchHit>,
}

#[derive(Debug, Deserialize)]
struct WikipediaSearchHit {
    title: String,
    #[serde(default)]
    snippet: String,
}
