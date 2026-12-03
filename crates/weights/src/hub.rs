//! Hugging Face Hub GGUF model search, sort, cross-uploader grouping, recursive `.gguf` variant
//! merging, model card fetching/cleaning, and deterministic custom weights ID helpers.

use std::collections::{BTreeMap, HashMap};
use std::sync::OnceLock;
use std::time::Duration;

use futures::stream::{self, StreamExt};
use protocol::{HubWeightCard, HubWeightGroup, HubWeightSearchResponse, HubWeightSort, HubWeightSource};
use serde::Deserialize;

use crate::{error::WeightError, xet::resolve_auth_header};

const USER_AGENT: &str = "lchat/0.1";
const HUB_API_TIMEOUT: Duration = Duration::from_secs(20);
const HUB_README_TIMEOUT: Duration = Duration::from_secs(12);
const MAX_SEARCH_LIMIT: usize = 25;
const MAX_MERGED_SOURCES: usize = 5;
const MAX_CARD_SUMMARY_CHARS: usize = 1_800;

/// Returns a shared pooled HTTP client for Hugging Face Hub metadata, file-tree, and README reads.
fn hub_http_client() -> Result<&'static reqwest::Client, WeightError> {
    static CLIENT: OnceLock<Result<reqwest::Client, String>> = OnceLock::new();
    let result = CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .build()
            .map_err(|err| format!("Failed to build HTTP client: {err}"))
    });
    result
        .as_ref()
        .map_err(|msg| WeightError::Internal(msg.clone()))
}

/// Sends an authenticated (when `HF_TOKEN` is configured) GET request using the pooled Hub client.
async fn send_hub_get(
    url: reqwest::Url,
    timeout: Duration,
    auth: Option<&str>,
) -> Result<reqwest::Response, WeightError> {
    let client = hub_http_client()?;
    let mut req = client.get(url).timeout(timeout);
    if let Some(bearer) = auth {
        req = req.header(reqwest::header::AUTHORIZATION, bearer);
    }
    req.send().await.map_err(|err| {
        WeightError::Upstream(format!("could not reach Hugging Face ({err})"))
    })
}

/// One grouped GGUF variant (single file or complete sorted split-shard set) ready for display or
/// local cache registration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GroupedGguf {
    pub(crate) quantization: String,
    pub(crate) files: Vec<String>,
    pub(crate) size_bytes: u64,
}

/// Raw model search entry returned by `GET {endpoint}/api/models`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawHubModel {
    id: String,
    #[serde(default)]
    downloads: u64,
    #[serde(default)]
    likes: u64,
    #[serde(default, deserialize_with = "deserialize_gated")]
    gated: bool,
    #[serde(default)]
    private: bool,
    #[serde(default)]
    last_modified: Option<String>,
    #[serde(default)]
    tags: Vec<String>,
}

/// Raw file/directory entry returned by `GET {endpoint}/api/models/{owner}/{name}/tree/main`.
#[derive(Debug, Deserialize)]
struct RawTreeEntry {
    #[serde(rename = "type")]
    entry_type: String,
    path: String,
    #[serde(default)]
    size: u64,
    #[serde(default)]
    lfs: Option<RawTreeLfs>,
}

#[derive(Debug, Deserialize)]
struct RawTreeLfs {
    #[serde(default)]
    size: u64,
}

/// Raw model metadata payload returned by `GET {endpoint}/api/models/{owner}/{name}?expand[]=...`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawHubModelDetail {
    #[serde(default)]
    last_modified: Option<String>,
    #[serde(default, alias = "pipeline_tag")]
    pipeline_tag: Option<String>,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    gguf: Option<RawGgufInfo>,
}

#[derive(Debug, Deserialize)]
struct RawGgufInfo {
    #[serde(default)]
    architecture: Option<String>,
    #[serde(default)]
    context_length: Option<u64>,
    #[serde(default)]
    total: Option<u64>,
}

/// Deserializes Hugging Face's polymorphic `gated` field (`false`, `true`, `"auto"`, `"manual"`).
fn deserialize_gated<'de, D>(deserializer: D) -> Result<bool, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(match value {
        serde_json::Value::Bool(flag) => flag,
        serde_json::Value::String(text) => !text.is_empty() && text != "false",
        _ => false,
    })
}

/// Searches Hugging Face Hub for GGUF repositories matching `raw_query`, grouping duplicate
/// uploaders into clean model names sorted according to `sort`.
///
/// # Errors
/// Returns [`WeightError::InvalidInput`] if `raw_query` is blank, or [`WeightError::Upstream`]
/// if Hugging Face Hub cannot be reached or returns an error response.
pub(crate) async fn search_hub_models(
    endpoint: &str,
    raw_query: &str,
    sort: HubWeightSort,
    limit: usize,
) -> Result<HubWeightSearchResponse, WeightError> {
    let normalized = normalize_hub_query(raw_query);
    if normalized.is_empty() {
        return Err(WeightError::InvalidInput(
            "Search query must not be empty.".to_string(),
        ));
    }

    let group_limit = limit.clamp(1, MAX_SEARCH_LIMIT);
    // Fetch extra raw repos so cross-uploader merging still yields up to `group_limit` unique models.
    let raw_limit = (group_limit * 4).clamp(20, 80);
    let hf_sort = match sort {
        HubWeightSort::Downloads => "downloads",
        HubWeightSort::Trending => "trendingScore",
        HubWeightSort::Likes => "likes",
        HubWeightSort::Recent => "lastModified",
    };

    let base = endpoint.trim_end_matches('/');
    let mut url = reqwest::Url::parse(&format!("{base}/api/models")).map_err(|err| {
        WeightError::Internal(format!("Invalid Hugging Face search endpoint: {err}"))
    })?;
    {
        let mut pairs = url.query_pairs_mut();
        pairs.append_pair("search", &normalized);
        pairs.append_pair("filter", "gguf");
        pairs.append_pair("sort", hf_sort);
        pairs.append_pair("direction", "-1");
        pairs.append_pair("limit", &raw_limit.to_string());
        for field in [
            "downloads",
            "likes",
            "lastModified",
            "gated",
            "private",
            "tags",
        ] {
            pairs.append_pair("expand[]", field);
        }
    }

    let models: Vec<RawHubModel> = fetch_hub_json(url, "Hugging Face search").await?;
    let mut grouped = group_search_results(models, sort);
    grouped.truncate(group_limit);

    Ok(HubWeightSearchResponse {
        query: normalized,
        results: grouped,
    })
}

/// Concurrently fetches `.gguf` variants across up to [`MAX_MERGED_SOURCES`] repositories for a
/// merged model, returning `(repo, variants)` pairs in source priority order.
///
/// Individual failing sources are skipped if at least one source succeeds; returns the first error
/// only when every requested repository fails.
///
/// # Errors
/// Returns [`WeightError::InvalidInput`] if `repos` is empty or contains an invalid `owner/name`
/// identifier, or [`WeightError::NotFound`] / [`WeightError::Upstream`] if all repositories fail.
pub(crate) async fn fetch_merged_repo_gguf_variants(
    endpoint: &str,
    repos: &[String],
) -> Result<Vec<(String, Vec<GroupedGguf>)>, WeightError> {
    if repos.is_empty() {
        return Err(WeightError::InvalidInput(
            "At least one repository must be specified.".to_string(),
        ));
    }

    let mut clean_repos = Vec::new();
    for raw in repos.iter().take(MAX_MERGED_SOURCES) {
        let trimmed = raw.trim();
        validate_repo_pair(trimmed)?;
        if !clean_repos.iter().any(|existing| existing == trimmed) {
            clean_repos.push(trimmed.to_string());
        }
    }

    // Fetch recursive GGUF trees concurrently while preserving source priority order.
    let results: Vec<(String, Result<Vec<GroupedGguf>, WeightError>)> =
        stream::iter(clean_repos.into_iter())
            .map(|repo| {
                let endpoint = endpoint.to_string();
                async move {
                    let res = fetch_repo_gguf_variants(&endpoint, &repo).await;
                    (repo, res)
                }
            })
            .buffered(4)
            .collect()
            .await;

    let mut merged = Vec::new();
    let mut first_err: Option<WeightError> = None;
    for (repo, res) in results {
        match res {
            Ok(variants) => merged.push((repo, variants)),
            Err(err) => {
                if first_err.is_none() {
                    first_err = Some(err);
                }
            }
        }
    }

    if merged.is_empty()
        && let Some(err) = first_err
    {
        return Err(err);
    }
    Ok(merged)
}

/// Fetches a cleaned [`HubWeightCard`] combining structured GGUF metadata from `primary_repo` with
/// the stripped `README.md` from `base_repo` (falling back to `primary_repo` when gated/missing).
pub(crate) async fn fetch_hub_model_card(
    endpoint: &str,
    primary_repo: &str,
    base_repo: Option<&str>,
) -> Option<HubWeightCard> {
    let base = endpoint.trim_end_matches('/');
    let trimmed_primary = primary_repo.trim();
    validate_repo_pair(trimmed_primary).ok()?;

    let detail_url = reqwest::Url::parse(&format!(
        "{base}/api/models/{trimmed_primary}?expand[]=gguf&expand[]=tags&expand[]=lastModified&expand[]=pipeline_tag"
    ))
    .ok();

    let (detail, readme) = futures::future::join(
        async {
            match detail_url {
                Some(url) => fetch_hub_json::<RawHubModelDetail>(url, "Model card metadata")
                    .await
                    .ok(),
                None => None,
            }
        },
        fetch_readme_with_fallback(base, trimmed_primary, base_repo),
    )
    .await;

    let (readme_repo, raw_readme) = match readme {
        Some((repo, text)) => (repo, text),
        None => (
            base_repo
                .map(str::trim)
                .filter(|r| !r.is_empty())
                .unwrap_or(trimmed_primary)
                .to_string(),
            String::new(),
        ),
    };
    let summary = clean_model_card_markdown(&raw_readme);

    let gguf = detail.as_ref().and_then(|info| info.gguf.as_ref());
    let architecture = gguf.and_then(|g| g.architecture.clone());
    let parameters = gguf.and_then(|g| g.total).map(format_parameter_count);
    let context_length = gguf.and_then(|g| g.context_length);
    let license = detail.as_ref().and_then(|info| extract_license(&info.tags));
    let pipeline_tag = detail.as_ref().and_then(|info| info.pipeline_tag.clone());
    let last_modified = detail.as_ref().and_then(|info| info.last_modified.clone());

    if summary.is_empty()
        && architecture.is_none()
        && parameters.is_none()
        && context_length.is_none()
        && license.is_none()
    {
        return None;
    }

    Some(HubWeightCard {
        summary,
        architecture,
        parameters,
        context_length,
        license,
        pipeline_tag,
        last_modified,
        source_url: format!("https://huggingface.co/{readme_repo}"),
    })
}

/// Lists all loadable GGUF precision variants inside one `repo`, sorted ascending by total byte size.
async fn fetch_repo_gguf_variants(
    endpoint: &str,
    repo: &str,
) -> Result<Vec<GroupedGguf>, WeightError> {
    let (owner, name) = validate_repo_pair(repo)?;

    let base = endpoint.trim_end_matches('/');
    let mut url =
        reqwest::Url::parse(&format!("{base}/api/models/{owner}/{name}/tree/main")).map_err(
            |err| WeightError::Internal(format!("Invalid Hugging Face tree endpoint: {err}")),
        )?;
    url.query_pairs_mut().append_pair("recursive", "true");

    let entries: Vec<RawTreeEntry> = fetch_hub_json(url, "Hugging Face file list").await?;
    let raw_files = entries
        .into_iter()
        .filter(|entry| entry.entry_type == "file")
        .map(|entry| {
            let size = entry
                .lfs
                .as_ref()
                .map(|lfs| lfs.size)
                .filter(|size| *size > 0)
                .unwrap_or(entry.size);
            (entry.path, size)
        })
        .collect();

    Ok(group_gguf_entries(raw_files))
}

/// Validates a strict `owner/name` repository string and returns `(owner, name)`.
fn validate_repo_pair(repo: &str) -> Result<(&str, &str), WeightError> {
    let trimmed = repo.trim();
    let Some((owner, name)) = trimmed.split_once('/') else {
        return Err(WeightError::InvalidInput(
            "Repository must be in owner/name format.".to_string(),
        ));
    };
    if owner.is_empty() || name.is_empty() || name.contains('/') || owner.contains("--") {
        return Err(WeightError::InvalidInput(
            "Repository must be in owner/name format.".to_string(),
        ));
    }
    Ok((owner, name))
}

/// Fetches raw `README.md` from `base_repo` first when available, falling back to `primary_repo`
/// when the base repository is gated (`401`/`403`) or missing (`404`).
async fn fetch_readme_with_fallback(
    base_endpoint: &str,
    primary_repo: &str,
    base_repo: Option<&str>,
) -> Option<(String, String)> {
    let mut candidates = Vec::new();
    if let Some(base_id) = base_repo.map(str::trim).filter(|r| !r.is_empty())
        && validate_repo_pair(base_id).is_ok()
    {
        candidates.push(base_id.to_string());
    }
    if !candidates.iter().any(|c| c == primary_repo) {
        candidates.push(primary_repo.to_string());
    }

    let auth = resolve_auth_header();

    for repo in candidates {
        let Ok(url) = reqwest::Url::parse(&format!("{base_endpoint}/{repo}/raw/main/README.md"))
        else {
            continue;
        };
        let Ok(resp) = send_hub_get(url, HUB_README_TIMEOUT, auth.as_deref()).await else {
            continue;
        };
        if !resp.status().is_success() {
            continue;
        }
        if let Ok(text) = resp.text().await
            && !text.trim().is_empty()
        {
            return Some((repo, text));
        }
    }
    None
}

/// Formats a raw GGUF parameter count into a compact label (`3.9B`, `1.0B`, `800M`, `35.0B`).
fn format_parameter_count(total: u64) -> String {
    if total >= 999_500_000 {
        format!("{:.1}B", total as f64 / 1_000_000_000.0)
    } else if total >= 1_000_000 {
        format!("{:.0}M", total as f64 / 1_000_000.0)
    } else {
        total.to_string()
    }
}

/// Cleans a Hugging Face `README.md` model card into readable plain-text paragraphs by removing
/// YAML frontmatter, HTML comments/tags, markdown badges/images, code fences, and table noise.
pub(crate) fn clean_model_card_markdown(raw: &str) -> String {
    let without_frontmatter = strip_yaml_frontmatter(raw);
    let without_comments = strip_delimited_blocks(without_frontmatter, "<!--", "-->");
    let without_html = strip_html_tags(&without_comments);
    let decoded = decode_basic_entities(&without_html);

    let mut lines: Vec<String> = Vec::new();
    let mut in_code_fence = false;
    let mut total_chars = 0usize;
    let mut truncated = false;

    for raw_line in decoded.lines() {
        let trimmed = raw_line.trim();
        if trimmed.starts_with("```") {
            in_code_fence = !in_code_fence;
            continue;
        }
        if in_code_fence {
            continue;
        }
        // Skip markdown table rows, rules, and pure badge/image lines.
        if trimmed.is_empty() {
            if lines.last().is_some_and(|prev| !prev.is_empty()) {
                lines.push(String::new());
            }
            continue;
        }
        if trimmed.starts_with('|')
            || is_markdown_ref_def(trimmed)
            || trimmed.chars().all(|c| matches!(c, '-' | '*' | '_' | '=' | ' '))
        {
            continue;
        }

        let cleaned = clean_markdown_inline(trimmed);
        let cleaned = cleaned.trim();
        if cleaned.is_empty() {
            continue;
        }

        if total_chars + cleaned.len() > MAX_CARD_SUMMARY_CHARS {
            truncated = true;
            break;
        }
        total_chars += cleaned.len() + 1;
        lines.push(cleaned.to_string());
    }

    while lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    let mut out = lines.join("\n");
    if truncated && !out.is_empty() {
        out.push_str("\n...");
    }
    out
}

/// Strips leading `---\n...\n---` YAML frontmatter from a Hugging Face README.
fn strip_yaml_frontmatter(raw: &str) -> &str {
    let trimmed = raw.trim_start_matches('\u{feff}');
    let Some(after_open) = trimmed.strip_prefix("---") else {
        return trimmed;
    };
    let Some(after_newline) = after_open
        .strip_prefix("\r\n")
        .or_else(|| after_open.strip_prefix('\n'))
    else {
        return trimmed;
    };
    let mut offset = 0usize;
    for line in after_newline.split_inclusive('\n') {
        offset += line.len();
        if line.trim() == "---" {
            return &after_newline[offset..];
        }
    }
    trimmed
}

/// Strips all occurrences of `start ... end` blocks (such as `<!-- ... -->`).
fn strip_delimited_blocks(input: &str, start: &str, end: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(open_idx) = rest.find(start) {
        out.push_str(&rest[..open_idx]);
        let after_open = &rest[open_idx + start.len()..];
        if let Some(close_idx) = after_open.find(end) {
            rest = &after_open[close_idx + end.len()..];
        } else {
            return out;
        }
    }
    out.push_str(rest);
    out
}

/// Strips HTML tags while inserting newlines on block-level tags so paragraphs stay separated.
fn strip_html_tags(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '<' {
            let mut tag = String::new();
            let mut closed = false;
            for inner in chars.by_ref() {
                if inner == '>' {
                    closed = true;
                    break;
                }
                if tag.len() < 32 {
                    tag.push(inner);
                }
            }
            if !closed {
                out.push('<');
                out.push_str(&tag);
                break;
            }
            let tag_lower = tag.trim().to_ascii_lowercase();
            let tag_name = tag_lower
                .trim_start_matches('/')
                .split_whitespace()
                .next()
                .unwrap_or("");
            if matches!(
                tag_name,
                "p" | "div" | "br" | "li" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "tr"
            ) {
                out.push('\n');
            }
        } else {
            out.push(ch);
        }
    }
    out
}

/// Decodes common HTML character entities into plain text.
fn decode_basic_entities(input: &str) -> String {
    input
        .replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
}

/// Cleans one markdown line: removes images/badges, converts `[label](url)` links to `label`,
/// strips heading `#`, blockquote `>`, and inline emphasis markers.
fn clean_markdown_inline(line: &str) -> String {
    let mut text = line
        .trim_start_matches('#')
        .trim_start()
        .trim_start_matches('>')
        .trim_start()
        .to_string();
    // Skip GitHub-style alert markers like `[!Note]`.
    if text.starts_with("[!") && text.ends_with(']') {
        return String::new();
    }

    // Remove linked badges `[![alt](img)](link)` and standalone images `![alt](img)`.
    text = strip_markdown_images(&text);
    // Replace remaining `[label](url)` with plain `label`.
    text = flatten_markdown_links(&text);
    // Strip inline bold/code markers and collapse multiple spaces.
    text = text.replace("**", "").replace("__", "").replace('`', "");
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Removes `[![...](...)](...)` badges and `![...](...)` markdown images from `input`.
fn strip_markdown_images(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        // Linked badge `[![...](...)](...)`
        if input[i..].starts_with("[![")
            && let Some(end) = skip_bracket_paren(&input[i + 1..])
        {
            let after_inner = i + 1 + end;
            if input[after_inner..].starts_with("](")
                && let Some(close_outer) = input[after_inner + 2..].find(')')
            {
                i = after_inner + 2 + close_outer + 1;
                continue;
            }
        }
        // Standalone image `![...](...)`
        if input[i..].starts_with("![")
            && let Some(end) = skip_bracket_paren(&input[i..])
        {
            i += end;
            continue;
        }
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Skips `![alt](url)` starting at index 0 of `slice`, returning the byte length consumed.
fn skip_bracket_paren(slice: &str) -> Option<usize> {
    let close_bracket = slice.find("](")?;
    let after = &slice[close_bracket + 2..];
    let close_paren = after.find(')')?;
    Some(close_bracket + 2 + close_paren + 1)
}

/// Replaces `[label](url)` and `[label][ref]` markdown links with plain `label`.
fn flatten_markdown_links(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(open) = rest.find('[') {
        out.push_str(&rest[..open]);
        let after_open = &rest[open + 1..];
        if let Some(close_label) = after_open.find(']') {
            let label = &after_open[..close_label];
            let after_label = &after_open[close_label + 1..];
            if let Some(after_paren) = after_label.strip_prefix('(')
                && let Some(close) = after_paren.find(')')
            {
                out.push_str(label);
                rest = &after_paren[close + 1..];
                continue;
            }
            if let Some(after_ref) = after_label.strip_prefix('[')
                && let Some(close) = after_ref.find(']')
            {
                out.push_str(label);
                rest = &after_ref[close + 1..];
                continue;
            }
        }
        out.push('[');
        rest = after_open;
    }
    out.push_str(rest);
    out
}

/// Returns `true` for standalone markdown reference-link definition lines (`[id]: https://...`).
fn is_markdown_ref_def(line: &str) -> bool {
    let Some(rest) = line.strip_prefix('[') else {
        return false;
    };
    let Some(close) = rest.find("]:") else {
        return false;
    };
    let target = rest[close + 2..].trim();
    target.starts_with("http://") || target.starts_with("https://") || target.starts_with('/')
}

/// Executes a GET request against Hugging Face Hub with optional `HF_TOKEN` auth and maps
/// network, auth, and HTTP status failures into user-actionable [`WeightError::Upstream`] errors.
async fn fetch_hub_json<T: serde::de::DeserializeOwned>(
    url: reqwest::Url,
    context: &str,
) -> Result<T, WeightError> {
    let auth = resolve_auth_header();
    let resp = send_hub_get(url, HUB_API_TIMEOUT, auth.as_deref())
        .await
        .map_err(|err| match err {
            WeightError::Upstream(msg) => WeightError::Upstream(format!("{context} failed: {msg}")),
            other => other,
        })?;

    let status = resp.status();
    if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
        return Err(WeightError::Upstream(
            "Hugging Face rejected access (HTTP 401/403). Set HF_TOKEN to access gated or private repositories."
                .to_string(),
        ));
    }
    if status == reqwest::StatusCode::NOT_FOUND {
        return Err(WeightError::NotFound(
            "Repository was not found on Hugging Face.".to_string(),
        ));
    }
    if !status.is_success() {
        return Err(WeightError::Upstream(format!(
            "{context} failed: Hugging Face returned HTTP {status}."
        )));
    }

    resp.json::<T>().await.map_err(|err| {
        WeightError::Upstream(format!("{context} returned an unexpected response: {err}"))
    })
}

/// Normalizes a raw user search string, stripping pasted `https://huggingface.co/...` prefixes
/// and trailing `/tree/...` or `/blob/...` segments down to `owner/name`.
pub(crate) fn normalize_hub_query(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }

    let lower = trimmed.to_ascii_lowercase();
    let Some(stripped) = [
        "https://huggingface.co/",
        "http://huggingface.co/",
        "huggingface.co/",
    ]
    .iter()
    .find_map(|prefix| {
        lower
            .strip_prefix(prefix)
            .map(|rest| &trimmed[trimmed.len() - rest.len()..])
    }) else {
        return trimmed.to_string();
    };

    let clean = stripped.split(['?', '#']).next().unwrap_or("");
    let mut parts = clean.split('/').filter(|part| !part.is_empty());
    match (parts.next(), parts.next()) {
        (Some(owner), Some(name)) => format!("{owner}/{name}"),
        (Some(single), None) => single.to_string(),
        _ => String::new(),
    }
}

/// Groups raw Hugging Face GGUF repositories across uploaders (by canonical cleaned model name so
/// repos with or without `base_model:` tags merge into one entry) and orders them by `sort`.
fn group_search_results(models: Vec<RawHubModel>, sort: HubWeightSort) -> Vec<HubWeightGroup> {
    let mut groups: HashMap<String, (usize, HubWeightGroup)> = HashMap::new();

    for (rank, model) in models.into_iter().enumerate() {
        let Some((author, _repo_name)) = model.id.split_once('/') else {
            continue;
        };
        let base_repo = extract_base_repo(&model.tags);
        let display_source = base_repo.as_deref().unwrap_or(&model.id);
        let display_name = clean_display_name(display_source);
        if display_name.is_empty() {
            continue;
        }
        // Key by normalized lowercase model name so uploaders without `base_model` tags still merge.
        let group_key = display_name.to_ascii_lowercase();
        let license = extract_license(&model.tags);

        let source = HubWeightSource {
            repo: model.id.clone(),
            author: author.to_string(),
            downloads: model.downloads,
            likes: model.likes,
            gated: model.gated,
            private: model.private,
            license,
            last_modified: model.last_modified,
        };

        let (_, entry) = groups.entry(group_key.clone()).or_insert_with(|| {
            (
                rank,
                HubWeightGroup {
                    id: base_repo.clone().unwrap_or_else(|| group_key.clone()),
                    display_name,
                    base_repo: base_repo.clone(),
                    total_downloads: 0,
                    max_likes: 0,
                    last_modified: None,
                    sources: Vec::new(),
                },
            )
        });
        if entry.base_repo.is_none()
            && let Some(found_base) = base_repo
        {
            entry.id = found_base.clone();
            entry.base_repo = Some(found_base);
        }
        entry.total_downloads = entry.total_downloads.saturating_add(source.downloads);
        entry.max_likes = entry.max_likes.max(source.likes);
        if let Some(mod_ts) = &source.last_modified
            && entry
                .last_modified
                .as_deref()
                .is_none_or(|current| mod_ts.as_str() > current)
        {
            entry.last_modified = Some(mod_ts.clone());
        }
        if !entry.sources.iter().any(|existing| existing.repo == source.repo) {
            entry.sources.push(source);
        }
    }

    let mut ordered: Vec<(usize, HubWeightGroup)> = groups.into_values().collect();
    for (_, group) in &mut ordered {
        group
            .sources
            .sort_by(|a, b| b.downloads.cmp(&a.downloads).then_with(|| a.repo.cmp(&b.repo)));
    }
    ordered.sort_by(|(rank_a, a), (rank_b, b)| match sort {
        HubWeightSort::Downloads => b
            .total_downloads
            .cmp(&a.total_downloads)
            .then_with(|| a.display_name.cmp(&b.display_name)),
        HubWeightSort::Likes => b
            .max_likes
            .cmp(&a.max_likes)
            .then_with(|| b.total_downloads.cmp(&a.total_downloads)),
        HubWeightSort::Recent => b
            .last_modified
            .cmp(&a.last_modified)
            .then_with(|| b.total_downloads.cmp(&a.total_downloads)),
        HubWeightSort::Trending => rank_a
            .cmp(rank_b)
            .then_with(|| b.total_downloads.cmp(&a.total_downloads)),
    });
    ordered.into_iter().map(|(_, group)| group).collect()
}

/// Converts a repository or base-model identifier into a clean display name by stripping the
/// owner prefix, trailing `-GGUF` / `_GGUF` marker, and separator characters.
pub(crate) fn clean_display_name(repo_or_base: &str) -> String {
    let raw_name = repo_or_base
        .rsplit_once('/')
        .map(|(_, name)| name)
        .unwrap_or(repo_or_base);
    let lower = raw_name.to_ascii_lowercase();
    let trimmed = if lower.ends_with("-gguf") || lower.ends_with("_gguf") || lower.ends_with(".gguf")
    {
        &raw_name[..raw_name.len() - 5]
    } else {
        raw_name
    };
    trimmed
        .replace(['-', '_'], " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Extracts the canonical `owner/name` base repository from Hugging Face `base_model:*` tags.
fn extract_base_repo(tags: &[String]) -> Option<String> {
    let mut fallback = None;
    for tag in tags {
        let Some(rest) = tag.strip_prefix("base_model:") else {
            continue;
        };
        if !rest.contains(':') && validate_repo_pair(rest).is_ok() {
            return Some(rest.to_string());
        }
        if fallback.is_none()
            && let Some((_relation, candidate)) = rest.split_once(':')
            && validate_repo_pair(candidate).is_ok()
        {
            fallback = Some(candidate.to_string());
        }
    }
    fallback
}

/// Extracts a license label from Hugging Face `license:*` tags, ignoring generic `"other"`.
fn extract_license(tags: &[String]) -> Option<String> {
    tags.iter().find_map(|tag| {
        let value = tag.strip_prefix("license:")?.trim();
        if value.is_empty() || value.eq_ignore_ascii_case("other") {
            None
        } else {
            Some(value.to_string())
        }
    })
}

/// Filters auxiliary `.gguf` files (`mmproj`, `imatrix`), groups complete split-shard sets into
/// sorted multi-file entries, extracts precision codes, and sorts ascending by total size.
pub(crate) fn group_gguf_entries(raw_files: Vec<(String, u64)>) -> Vec<GroupedGguf> {
    let mut singles: Vec<GroupedGguf> = Vec::new();
    // Map split prefix -> (expected total shards, shard index -> (path, size)).
    let mut shards: BTreeMap<String, (u32, BTreeMap<u32, (String, u64)>)> = BTreeMap::new();

    for (path, size) in raw_files {
        if !path.to_ascii_lowercase().ends_with(".gguf") || is_auxiliary_gguf(&path) {
            continue;
        }
        if let Some((prefix, index, total)) = parse_split_shard(&path) {
            let entry = shards
                .entry(prefix)
                .or_insert_with(|| (total, BTreeMap::new()));
            if entry.0 == total {
                entry.1.insert(index, (path, size));
            }
        } else {
            let quantization = extract_quantization(&path);
            singles.push(GroupedGguf {
                quantization,
                files: vec![path],
                size_bytes: size,
            });
        }
    }

    // Keep only complete shard sets (1..=total) sorted in ascending shard index order.
    for (_prefix, (total, parts)) in shards {
        if parts.len() as u32 != total || !(1..=total).all(|idx| parts.contains_key(&idx)) {
            continue;
        }
        let mut files = Vec::with_capacity(parts.len());
        let mut total_size = 0u64;
        for (_idx, (path, size)) in parts {
            files.push(path);
            total_size = total_size.saturating_add(size);
        }
        if let Some(first) = files.first() {
            let quantization = extract_quantization(first);
            singles.push(GroupedGguf {
                quantization,
                files,
                size_bytes: total_size,
            });
        }
    }

    singles.sort_by(|a, b| {
        a.size_bytes
            .cmp(&b.size_bytes)
            .then_with(|| a.quantization.cmp(&b.quantization))
            .then_with(|| a.files.cmp(&b.files))
    });
    singles
}

/// Returns `true` for non-chat auxiliary GGUF files (vision projectors and imatrix calibration data).
fn is_auxiliary_gguf(path: &str) -> bool {
    let filename = path.rsplit('/').next().unwrap_or(path).to_ascii_lowercase();
    filename.contains("mmproj")
        || filename.starts_with("imatrix")
        || filename.contains("imatrix_")
        || filename.contains("-imatrix")
        || filename.contains(".imatrix")
}

/// Parses a `llama.cpp` split-shard filename (`<prefix>-00001-of-00002.gguf`) into
/// `(prefix, shard_index, shard_total)`.
fn parse_split_shard(path: &str) -> Option<(String, u32, u32)> {
    let stem = strip_gguf_ext(path)?;
    // Expect `-NNNNN-of-MMMMM` (15 ASCII bytes) at the end of `stem`.
    if stem.len() <= 15 {
        return None;
    }
    let split_at = stem.len() - 15;
    if !stem.is_char_boundary(split_at) {
        return None;
    }
    let suffix = &stem[split_at..];
    let bytes = suffix.as_bytes();
    if bytes[0] != b'-' || &bytes[6..10] != b"-of-" {
        return None;
    }
    let idx_str = &suffix[1..6];
    let total_str = &suffix[10..15];
    if !idx_str.bytes().all(|b| b.is_ascii_digit())
        || !total_str.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let index: u32 = idx_str.parse().ok()?;
    let total: u32 = total_str.parse().ok()?;
    if total < 2 || index == 0 || index > total {
        return None;
    }
    Some((stem[..split_at].to_string(), index, total))
}

/// Extracts the uppercase GGUF precision label (such as `Q4_K_M`, `UD-Q4_K_XL`, `IQ4_XS`,
/// `MXFP4_MOE`, `BF16`, `F16`, or `F32`) from a single or split `.gguf` file path.
pub(crate) fn extract_quantization(path: &str) -> String {
    let stem_without_shard = parse_split_shard(path)
        .map(|(prefix, _, _)| prefix)
        .or_else(|| strip_gguf_ext(path).map(str::to_string))
        .unwrap_or_else(|| path.to_string());
    let filename_stem = stem_without_shard
        .rsplit('/')
        .next()
        .unwrap_or(&stem_without_shard);

    // Check hyphen-delimited tokens first (handling `UD-<quant>` prefixes).
    let dash_parts: Vec<&str> = filename_stem.split('-').collect();
    if let Some(found) = find_precision_in_tokens(&dash_parts) {
        return found;
    }

    // Fall back to dot-delimited names (for example `model.Q4_K_M.gguf`).
    let dot_parts: Vec<&str> = filename_stem.split('.').collect();
    if let Some(found) = find_precision_in_tokens(&dot_parts) {
        return found;
    }

    // Fall back to the immediate parent folder if it names the precision (e.g. `BF16/model.gguf`).
    if let Some((parent, _)) = path.rsplit_once('/') {
        let dir = parent.rsplit('/').next().unwrap_or(parent);
        let upper = dir.to_ascii_uppercase();
        if is_precision_token(&upper) {
            return upper;
        }
    }

    "GGUF".to_string()
}

/// Finds the right-most precision token in `tokens`, preserving a leading `UD-` qualifier.
fn find_precision_in_tokens(tokens: &[&str]) -> Option<String> {
    for idx in (0..tokens.len()).rev() {
        let upper = tokens[idx].to_ascii_uppercase();
        if is_precision_token(&upper) {
            if idx > 0 && tokens[idx - 1].eq_ignore_ascii_case("ud") {
                return Some(format!("UD-{upper}"));
            }
            return Some(upper);
        }
    }
    None
}

/// Returns `true` when `upper` matches a known GGUF quantization or floating-point precision code.
fn is_precision_token(upper: &str) -> bool {
    if matches!(
        upper,
        "BF16" | "F16" | "F32" | "FP16" | "FP32" | "FP8" | "INT4" | "INT8"
    ) {
        return true;
    }
    if upper.starts_with("MXFP") {
        return true;
    }
    for prefix in ["IQ", "TQ", "Q"] {
        if let Some(rest) = upper.strip_prefix(prefix)
            && let Some(first) = rest.chars().next()
            && first.is_ascii_digit()
            && rest.contains('_')
        {
            return true;
        }
    }
    false
}

/// Strips a case-insensitive `.gguf` extension from `path`.
fn strip_gguf_ext(path: &str) -> Option<&str> {
    let split_at = path.len().checked_sub(5)?;
    if path.is_char_boundary(split_at) && path[split_at..].eq_ignore_ascii_case(".gguf") {
        Some(&path[..split_at])
    } else {
        None
    }
}

/// Derives a deterministic, URL-safe custom weights ID (`hf--<slug>--<hash8>`) from `(repo, files)`
/// so custom downloads stay stable across app restarts and startup auto-restore.
pub(crate) fn deterministic_weight_id(repo: &str, files: &[String], quantization: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut mix = |byte: u8| {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    };
    for &byte in repo.as_bytes() {
        mix(byte);
    }
    for file in files {
        mix(0xff);
        for &byte in file.as_bytes() {
            mix(byte);
        }
    }

    let slug_raw = format!("{repo}-{quantization}");
    let mut slug = String::new();
    let mut last_dash = false;
    for ch in slug_raw.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            last_dash = false;
        } else if !last_dash && !slug.is_empty() {
            slug.push('-');
            last_dash = true;
        }
        if slug.len() >= 48 {
            break;
        }
    }
    let slug = slug.trim_matches('-');
    let short_hash = (hash ^ (hash >> 32)) as u32;
    format!("hf--{slug}--{short_hash:08x}")
}

/// Builds a unique, readable display name for a custom Hugging Face GGUF entry, keeping uploader
/// and precision distinct so `active_weights_name` matching never collides across repos.
pub(crate) fn custom_entry_display_name(
    repo: &str,
    display_name: Option<&str>,
    quantization: &str,
) -> String {
    let base = display_name
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| clean_display_name(repo));
    let author = repo.split('/').next().unwrap_or(repo);
    format!("{base} · {quantization} ({author})")
}
