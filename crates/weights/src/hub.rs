//! Hugging Face Hub GGUF model search, sort, cross-uploader grouping, recursive `.gguf` variant
//! merging, model card fetching/cleaning, and deterministic custom weights ID helpers.

use std::collections::{BTreeMap, HashMap};
use std::sync::OnceLock;
use std::time::Duration;

use futures::stream::{self, StreamExt};
use protocol::{
    HubWeightCard, HubWeightGroup, HubWeightSearchResponse, HubWeightSort, HubWeightSource,
};
use serde::Deserialize;

use crate::error::WeightError;

pub(crate) const USER_AGENT: &str = "lchat/0.1";
const HUB_API_TIMEOUT: Duration = Duration::from_secs(20);
const HUB_README_TIMEOUT: Duration = Duration::from_secs(12);
const MAX_SEARCH_LIMIT: usize = 25;
const MAX_MERGED_SOURCES: usize = 5;
const MAX_CARD_SUMMARY_CHARS: usize = 1_800;

/// Returns a shared pooled HTTP client for Hugging Face Hub metadata, file-tree, and README reads.
///
/// # Errors
/// Returns [`WeightError::Internal`] if building the underlying `reqwest::Client` fails.
pub(crate) fn hub_http_client() -> Result<&'static reqwest::Client, WeightError> {
    static CLIENT: OnceLock<Result<reqwest::Client, String>> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            reqwest::Client::builder()
                .user_agent(USER_AGENT)
                .build()
                .map_err(|err| format!("Failed to build HTTP client: {err}"))
        })
        .as_ref()
        .map_err(|msg| WeightError::Internal(msg.clone()))
}

/// Sends an authenticated (when `HF_TOKEN` is configured) GET request using the pooled Hub client.
async fn send_hub_get(
    url: reqwest::Url,
    timeout: Duration,
    auth: Option<&str>,
) -> Result<reqwest::Response, WeightError> {
    let mut req = hub_http_client()?.get(url).timeout(timeout);
    if let Some(bearer) = auth {
        req = req.header(reqwest::header::AUTHORIZATION, bearer);
    }
    req.send()
        .await
        .map_err(|err| WeightError::Upstream(format!("could not reach Hugging Face ({err})")))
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
#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct RawHubModel {
    id: String,
    downloads: u64,
    likes: u64,
    #[serde(deserialize_with = "deserialize_gated")]
    gated: bool,
    private: bool,
    last_modified: Option<String>,
    tags: Vec<String>,
}

/// Raw file/directory entry returned by `GET {endpoint}/api/models/{owner}/{name}/tree/main`.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct RawTreeEntry {
    #[serde(rename = "type")]
    entry_type: String,
    path: String,
    size: u64,
    lfs: Option<RawTreeLfs>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct RawTreeLfs {
    size: u64,
}

/// Raw model metadata payload returned by `GET {endpoint}/api/models/{owner}/{name}?expand[]=...`.
#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct RawHubModelDetail {
    last_modified: Option<String>,
    #[serde(alias = "pipeline_tag")]
    pipeline_tag: Option<String>,
    tags: Vec<String>,
    gguf: Option<RawGgufInfo>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct RawGgufInfo {
    architecture: Option<String>,
    context_length: Option<u64>,
    total: Option<u64>,
}

/// Deserializes Hugging Face's polymorphic `gated` field (`false`, `true`, `"auto"`, `"manual"`).
fn deserialize_gated<'de, D>(deserializer: D) -> Result<bool, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(match serde_json::Value::deserialize(deserializer)? {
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
    auth: Option<&str>,
) -> Result<HubWeightSearchResponse, WeightError> {
    let normalized = normalize_hub_query(raw_query);
    if normalized.is_empty() {
        return Err(WeightError::InvalidInput(
            "Search query must not be empty.".to_string(),
        ));
    }

    // Fetch extra raw repos so cross-uploader merging still yields up to `group_limit` unique models.
    let group_limit = limit.clamp(1, MAX_SEARCH_LIMIT);
    let raw_limit = (group_limit * 4).clamp(20, 80).to_string();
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
    url.query_pairs_mut().extend_pairs([
        ("search", normalized.as_str()),
        ("filter", "gguf"),
        ("sort", hf_sort),
        ("direction", "-1"),
        ("limit", &raw_limit),
        ("expand[]", "downloads"),
        ("expand[]", "likes"),
        ("expand[]", "lastModified"),
        ("expand[]", "gated"),
        ("expand[]", "private"),
        ("expand[]", "tags"),
    ]);

    let models: Vec<RawHubModel> = fetch_hub_json(url, "Hugging Face search", auth).await?;
    let mut results = group_search_results(models, sort);
    results.truncate(group_limit);
    Ok(HubWeightSearchResponse {
        query: normalized,
        results,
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
    auth: Option<&str>,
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
    let results: Vec<_> = stream::iter(clean_repos)
        .map(|repo| async move {
            let res = fetch_repo_gguf_variants(endpoint, &repo, auth).await;
            (repo, res)
        })
        .buffered(4)
        .collect()
        .await;

    let mut merged = Vec::new();
    let mut first_err = None;
    for (repo, res) in results {
        match res {
            Ok(variants) => merged.push((repo, variants)),
            Err(err) => {
                first_err.get_or_insert(err);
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
    auth: Option<&str>,
) -> Option<HubWeightCard> {
    let base = endpoint.trim_end_matches('/');
    let primary = primary_repo.trim();
    validate_repo_pair(primary).ok()?;

    // Fetch structured model detail metadata and raw README in parallel.
    let detail_fut = async {
        let url = reqwest::Url::parse(&format!(
            "{base}/api/models/{primary}?expand[]=gguf&expand[]=tags&expand[]=lastModified&expand[]=pipeline_tag"
        ))
        .ok()?;
        fetch_hub_json::<RawHubModelDetail>(url, "Model card metadata", auth)
            .await
            .ok()
    };
    let (detail, readme) = futures::future::join(
        detail_fut,
        fetch_readme_with_fallback(base, primary, base_repo, auth),
    )
    .await;

    let (readme_repo, raw_readme) = readme.unwrap_or_else(|| {
        (
            non_empty_trimmed(base_repo).unwrap_or(primary).to_string(),
            String::new(),
        )
    });
    let summary = clean_model_card_markdown(&raw_readme);

    let detail = detail.unwrap_or_default();
    let gguf = detail.gguf.unwrap_or_default();
    let parameters = gguf.total.map(format_parameter_count);
    let license = extract_license(&detail.tags);
    if summary.is_empty()
        && gguf.architecture.is_none()
        && parameters.is_none()
        && gguf.context_length.is_none()
        && license.is_none()
    {
        return None;
    }

    Some(HubWeightCard {
        summary,
        architecture: gguf.architecture,
        parameters,
        context_length: gguf.context_length,
        license,
        pipeline_tag: detail.pipeline_tag,
        last_modified: detail.last_modified,
        source_url: format!("https://huggingface.co/{readme_repo}"),
    })
}

/// Lists all loadable GGUF precision variants inside one `repo`, sorted ascending by total byte size.
async fn fetch_repo_gguf_variants(
    endpoint: &str,
    repo: &str,
    auth: Option<&str>,
) -> Result<Vec<GroupedGguf>, WeightError> {
    let (owner, name) = validate_repo_pair(repo)?;
    let base = endpoint.trim_end_matches('/');
    let mut url = reqwest::Url::parse(&format!("{base}/api/models/{owner}/{name}/tree/main"))
        .map_err(|err| {
            WeightError::Internal(format!("Invalid Hugging Face tree endpoint: {err}"))
        })?;
    url.query_pairs_mut().append_pair("recursive", "true");

    let entries: Vec<RawTreeEntry> = fetch_hub_json(url, "Hugging Face file list", auth).await?;
    let raw_files = entries
        .into_iter()
        .filter(|entry| entry.entry_type == "file")
        .map(|entry| {
            let size = entry
                .lfs
                .map(|lfs| lfs.size)
                .filter(|&size| size > 0)
                .unwrap_or(entry.size);
            (entry.path, size)
        })
        .collect();
    Ok(group_gguf_entries(raw_files))
}

/// Validates a strict `owner/name` repository string and returns `(owner, name)`.
fn validate_repo_pair(repo: &str) -> Result<(&str, &str), WeightError> {
    repo.trim()
        .split_once('/')
        .filter(|(owner, name)| {
            !owner.is_empty() && !name.is_empty() && !name.contains('/') && !owner.contains("--")
        })
        .ok_or_else(|| {
            WeightError::InvalidInput("Repository must be in owner/name format.".to_string())
        })
}

/// Fetches raw `README.md` from `base_repo` first when available, falling back to `primary_repo`
/// when the base repository is gated (`401`/`403`) or missing (`404`).
async fn fetch_readme_with_fallback(
    base_endpoint: &str,
    primary_repo: &str,
    base_repo: Option<&str>,
    auth: Option<&str>,
) -> Option<(String, String)> {
    let base_candidate = base_repo
        .map(str::trim)
        .filter(|repo| *repo != primary_repo && validate_repo_pair(repo).is_ok());

    for repo in base_candidate
        .into_iter()
        .chain(std::iter::once(primary_repo))
    {
        let Ok(url) = reqwest::Url::parse(&format!("{base_endpoint}/{repo}/raw/main/README.md"))
        else {
            continue;
        };
        let Ok(resp) = send_hub_get(url, HUB_README_TIMEOUT, auth).await else {
            continue;
        };
        if resp.status().is_success()
            && let Ok(text) = resp.text().await
            && !text.trim().is_empty()
        {
            return Some((repo.to_string(), text));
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
    let decoded = decode_basic_entities(&strip_html_tags(&strip_delimited_blocks(
        strip_yaml_frontmatter(raw),
        "<!--",
        "-->",
    )));

    let mut lines: Vec<String> = Vec::new();
    let mut in_code_fence = false;
    let mut total_chars = 0usize;
    let mut truncated = false;

    // Filter code fences, tables, reference definitions, and inline markup up to the summary cap.
    for raw_line in decoded.lines() {
        let trimmed = raw_line.trim();
        if trimmed.starts_with("```") {
            in_code_fence = !in_code_fence;
            continue;
        }
        if in_code_fence {
            continue;
        }
        if trimmed.is_empty() {
            if lines.last().is_some_and(|prev| !prev.is_empty()) {
                lines.push(String::new());
            }
            continue;
        }
        if trimmed.starts_with('|')
            || is_markdown_ref_def(trimmed)
            || trimmed
                .chars()
                .all(|c| matches!(c, '-' | '*' | '_' | '=' | ' '))
        {
            continue;
        }

        let cleaned = clean_markdown_inline(trimmed);
        if cleaned.is_empty() {
            continue;
        }
        if total_chars + cleaned.len() > MAX_CARD_SUMMARY_CHARS {
            truncated = true;
            break;
        }
        total_chars += cleaned.len() + 1;
        lines.push(cleaned);
    }

    while lines.last().is_some_and(String::is_empty) {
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
    let Some(body) = trimmed
        .strip_prefix("---\r\n")
        .or_else(|| trimmed.strip_prefix("---\n"))
    else {
        return trimmed;
    };
    let mut offset = 0usize;
    for line in body.split_inclusive('\n') {
        offset += line.len();
        if line.trim() == "---" {
            return &body[offset..];
        }
    }
    trimmed
}

/// Strips all occurrences of `start ... end` blocks (such as `<!-- ... -->`).
fn strip_delimited_blocks(input: &str, start: &str, end: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some((before, after_open)) = rest.split_once(start) {
        out.push_str(before);
        let Some((_, after_close)) = after_open.split_once(end) else {
            return out;
        };
        rest = after_close;
    }
    out.push_str(rest);
    out
}

/// Strips HTML tags while inserting newlines on block-level tags so paragraphs stay separated.
fn strip_html_tags(input: &str) -> String {
    const BLOCK_TAGS: &[&str] = &[
        "p", "div", "br", "li", "h1", "h2", "h3", "h4", "h5", "h6", "tr",
    ];
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(open) = rest.find('<') {
        out.push_str(&rest[..open]);
        let after_open = &rest[open + 1..];
        let Some(close) = after_open.find('>') else {
            out.push_str(&rest[open..]);
            return out;
        };
        let tag_name = after_open[..close]
            .trim()
            .trim_start_matches('/')
            .split_whitespace()
            .next()
            .unwrap_or("");
        if BLOCK_TAGS.iter().any(|t| tag_name.eq_ignore_ascii_case(t)) {
            out.push('\n');
        }
        rest = &after_open[close + 1..];
    }
    out.push_str(rest);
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
    let stripped = line
        .trim_start_matches('#')
        .trim_start()
        .trim_start_matches('>')
        .trim_start();
    // Skip GitHub-style alert markers like `[!Note]`.
    if stripped.starts_with("[!") && stripped.ends_with(']') {
        return String::new();
    }
    let plain = flatten_markdown_links(&strip_markdown_images(stripped))
        .replace("**", "")
        .replace("__", "")
        .replace('`', "");
    plain.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Removes `[![...](...)](...)` badges and `![...](...)` markdown images from `input`.
fn strip_markdown_images(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(pos) = rest.find("![") {
        let is_badge = pos > 0 && rest.as_bytes()[pos - 1] == b'[';
        if let Some((_, after_img)) = rest[pos..]
            .split_once("](")
            .and_then(|(_, s)| s.split_once(')'))
        {
            if is_badge
                && let Some((_, after_badge)) =
                    after_img.strip_prefix("](").and_then(|s| s.split_once(')'))
            {
                out.push_str(&rest[..pos - 1]);
                rest = after_badge;
                continue;
            }
            out.push_str(&rest[..pos]);
            rest = after_img;
            continue;
        }
        out.push_str(&rest[..pos + 2]);
        rest = &rest[pos + 2..];
    }
    out.push_str(rest);
    out
}

/// Replaces `[label](url)` and `[label][ref]` markdown links with plain `label`.
fn flatten_markdown_links(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some((before, after_open)) = rest.split_once('[') {
        out.push_str(before);
        if let Some((label, after_label)) = after_open.split_once(']')
            && let Some(after_link) = [('(', ')'), ('[', ']')].into_iter().find_map(|(l, r)| {
                after_label
                    .strip_prefix(l)?
                    .split_once(r)
                    .map(|(_, tail)| tail)
            })
        {
            out.push_str(label);
            rest = after_link;
            continue;
        }
        out.push('[');
        rest = after_open;
    }
    out.push_str(rest);
    out
}

/// Returns `true` for standalone markdown reference-link definition lines (`[id]: https://...`).
fn is_markdown_ref_def(line: &str) -> bool {
    line.strip_prefix('[')
        .and_then(|rest| rest.split_once("]:"))
        .is_some_and(|(_, target)| {
            let target = target.trim();
            target.starts_with("http://")
                || target.starts_with("https://")
                || target.starts_with('/')
        })
}

/// Executes a GET request against Hugging Face Hub with optional `HF_TOKEN` auth and maps
/// network, auth, and HTTP status failures into user-actionable [`WeightError::Upstream`] errors.
async fn fetch_hub_json<T: serde::de::DeserializeOwned>(
    url: reqwest::Url,
    context: &str,
    auth: Option<&str>,
) -> Result<T, WeightError> {
    let resp = send_hub_get(url, HUB_API_TIMEOUT, auth)
        .await
        .map_err(|err| match err {
            WeightError::Upstream(msg) => WeightError::Upstream(format!("{context} failed: {msg}")),
            other => other,
        })?;

    match resp.status() {
        reqwest::StatusCode::UNAUTHORIZED | reqwest::StatusCode::FORBIDDEN => {
            return Err(WeightError::Upstream(
                "Hugging Face rejected access (HTTP 401/403). Set HF_TOKEN to access gated or private repositories."
                    .to_string(),
            ));
        }
        reqwest::StatusCode::NOT_FOUND => {
            return Err(WeightError::NotFound(
                "Repository was not found on Hugging Face.".to_string(),
            ));
        }
        status if !status.is_success() => {
            return Err(WeightError::Upstream(format!(
                "{context} failed: Hugging Face returned HTTP {status}."
            )));
        }
        _ => {}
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
    .into_iter()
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

    // Merge repositories by normalized display name while preserving earliest search rank.
    for (rank, model) in models.into_iter().enumerate() {
        let Some((author, _)) = model.id.split_once('/') else {
            continue;
        };
        let base_repo = extract_base_repo(&model.tags);
        let display_name = clean_display_name(base_repo.as_deref().unwrap_or(&model.id));
        if display_name.is_empty() {
            continue;
        }
        let group_key = display_name.to_ascii_lowercase();
        let source = HubWeightSource {
            repo: model.id.clone(),
            author: author.to_string(),
            downloads: model.downloads,
            likes: model.likes,
            gated: model.gated,
            private: model.private,
            license: extract_license(&model.tags),
            last_modified: model.last_modified,
        };

        let (_, entry) = groups.entry(group_key.clone()).or_insert_with(|| {
            (
                rank,
                HubWeightGroup {
                    id: group_key,
                    display_name,
                    base_repo: None,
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
        if source.last_modified > entry.last_modified {
            entry.last_modified = source.last_modified.clone();
        }
        if !entry
            .sources
            .iter()
            .any(|existing| existing.repo == source.repo)
        {
            entry.sources.push(source);
        }
    }

    // Order uploader sources within each group and sort groups by the requested Hub sort key.
    let mut ordered: Vec<(usize, HubWeightGroup)> = groups.into_values().collect();
    for (_, group) in &mut ordered {
        group.sources.sort_by(|a, b| {
            b.downloads
                .cmp(&a.downloads)
                .then_with(|| a.repo.cmp(&b.repo))
        });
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
        .map_or(repo_or_base, |(_, name)| name);
    let lower = raw_name.to_ascii_lowercase();
    let trimmed =
        if lower.ends_with("-gguf") || lower.ends_with("_gguf") || lower.ends_with(".gguf") {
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
            && let Some((_, candidate)) = rest.split_once(':')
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
        (!value.is_empty() && !value.eq_ignore_ascii_case("other")).then(|| value.to_string())
    })
}

/// Filters auxiliary `.gguf` files (`mmproj`, `imatrix`, `mtp`), groups complete split-shard sets
/// into sorted multi-file entries, extracts precision codes, and sorts ascending by total size.
pub(crate) fn group_gguf_entries(raw_files: Vec<(String, u64)>) -> Vec<GroupedGguf> {
    let mut singles = Vec::new();
    // Map split prefix -> (expected total shards, shard index -> (path, size)).
    let mut shards = BTreeMap::new();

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
            singles.push(GroupedGguf {
                quantization: extract_quantization(&path),
                files: vec![path],
                size_bytes: size,
            });
        }
    }

    // Keep only complete shard sets (1..=total) sorted in ascending shard index order.
    for (_, (total, parts)) in shards {
        if parts.len() as u32 != total || !parts.keys().copied().eq(1..=total) {
            continue;
        }
        let size_bytes = parts
            .values()
            .fold(0u64, |acc, (_, size)| acc.saturating_add(*size));
        let files: Vec<String> = parts.into_values().map(|(path, _)| path).collect();
        if let Some(first) = files.first() {
            singles.push(GroupedGguf {
                quantization: extract_quantization(first),
                files,
                size_bytes,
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

/// Returns `true` for non-chat auxiliary GGUF files (vision projectors, imatrix calibration data,
/// and multi-token prediction draft sidecars).
fn is_auxiliary_gguf(path: &str) -> bool {
    let mut segments = path.rsplit('/');
    let filename = segments.next().unwrap_or(path).to_ascii_lowercase();
    let in_mtp_dir = segments.any(|seg| seg.eq_ignore_ascii_case("mtp"));
    in_mtp_dir
        || filename.contains("mmproj")
        || filename.starts_with("imatrix")
        || filename
            .split(['-', '_', '.'])
            .any(|token| matches!(token, "imatrix" | "mtp"))
}

/// Parses a `llama.cpp` split-shard filename (`<prefix>-00001-of-00002.gguf`) into
/// `(prefix, shard_index, shard_total)`.
fn parse_split_shard(path: &str) -> Option<(String, u32, u32)> {
    let stem = strip_gguf_ext(path)?;
    // Expect `-NNNNN-of-MMMMM` (15 ASCII bytes) at the end of `stem`.
    let split_at = stem
        .len()
        .checked_sub(15)
        .filter(|&idx| idx > 0 && stem.is_char_boundary(idx))?;
    let (prefix, suffix) = stem.split_at(split_at);
    let (idx_str, total_str) = suffix.strip_prefix('-')?.split_once("-of-")?;
    if idx_str.len() != 5
        || total_str.len() != 5
        || !idx_str.bytes().all(|b| b.is_ascii_digit())
        || !total_str.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let (index, total): (u32, u32) = (idx_str.parse().ok()?, total_str.parse().ok()?);
    (total >= 2 && (1..=total).contains(&index)).then(|| (prefix.to_string(), index, total))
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

    // Check hyphen-delimited tokens first (handling `UD-<quant>`), then dot-delimited names.
    for sep in ['-', '.'] {
        let parts: Vec<&str> = filename_stem.split(sep).collect();
        if let Some(found) = find_precision_in_tokens(&parts) {
            return found;
        }
    }

    // Fall back to the immediate parent folder if it names the precision (e.g. `BF16/model.gguf`).
    if let Some((parent, _)) = path.rsplit_once('/') {
        let upper = parent
            .rsplit('/')
            .next()
            .unwrap_or(parent)
            .to_ascii_uppercase();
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
            return Some(if idx > 0 && tokens[idx - 1].eq_ignore_ascii_case("ud") {
                format!("UD-{upper}")
            } else {
                upper
            });
        }
    }
    None
}

/// Returns `true` when `upper` matches a known GGUF quantization or floating-point precision code.
fn is_precision_token(upper: &str) -> bool {
    matches!(
        upper,
        "BF16" | "F16" | "F32" | "FP16" | "FP32" | "FP8" | "INT4" | "INT8"
    ) || upper.starts_with("MXFP")
        || ["IQ", "TQ", "Q"].into_iter().any(|prefix| {
            upper.strip_prefix(prefix).is_some_and(|rest| {
                rest.as_bytes().first().is_some_and(u8::is_ascii_digit) && rest.contains('_')
            })
        })
}

/// Strips a case-insensitive `.gguf` extension from `path`.
fn strip_gguf_ext(path: &str) -> Option<&str> {
    let split_at = path.len().checked_sub(5)?;
    (path.is_char_boundary(split_at) && path[split_at..].eq_ignore_ascii_case(".gguf"))
        .then(|| &path[..split_at])
}

/// Converts `text` into a lowercase ASCII hyphen-delimited slug capped at `max_len` bytes.
pub(crate) fn ascii_slug(text: &str, max_len: usize) -> String {
    let mut slug = String::new();
    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
        if slug.len() >= max_len {
            break;
        }
    }
    slug.trim_matches('-').to_string()
}

/// Derives a deterministic, URL-safe custom weights ID (`hf--<slug>--<hash8>`) from `(repo, files)`
/// so custom downloads stay stable across app restarts and startup auto-restore.
pub(crate) fn deterministic_weight_id(repo: &str, files: &[String], quantization: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut mix = |bytes: &[u8]| {
        for &byte in bytes {
            hash = (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
        }
    };
    mix(repo.as_bytes());
    for file in files {
        mix(&[0xff]);
        mix(file.as_bytes());
    }

    let slug = ascii_slug(&format!("{repo}-{quantization}"), 48);
    format!("hf--{slug}--{:08x}", (hash ^ (hash >> 32)) as u32)
}

/// Returns the trimmed string slice when `value` is present and non-empty.
pub(crate) fn non_empty_trimmed(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|s| !s.is_empty())
}

/// Builds a unique, readable display name for a custom Hugging Face GGUF entry, keeping uploader
/// and precision distinct so `active_weights_name` matching never collides across repos.
pub(crate) fn custom_entry_display_name(
    repo: &str,
    display_name: Option<&str>,
    quantization: &str,
) -> String {
    let base = non_empty_trimmed(display_name)
        .map(str::to_string)
        .unwrap_or_else(|| clean_display_name(repo));
    let author = repo.split('/').next().unwrap_or(repo);
    format!("{base} · {quantization} ({author})")
}
