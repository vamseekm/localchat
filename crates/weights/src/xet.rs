//! Direct high-performance `hf-xet` streaming batch downloader using an isolated owned
//! [`XetSession`] per download job so cancellation tears down the Xet runtime and all in-flight
//! sockets immediately via [`XetSession::sigint_abort`].

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};
use std::time::{Duration, Instant};

use futures::future::try_join_all;
use futures::stream::{self, StreamExt};
use reqwest::redirect::Policy;
use serde::Deserialize;
use xet::xet_session::{
    HeaderMap, HeaderValue, XetConfig, XetDownloadStreamGroup, XetFileInfo, XetSession,
    XetSessionBuilder, header,
};

use crate::{
    catalog::CatalogWeight,
    store::{WeightStore, repo_cache_dir},
};

const USER_AGENT: &str = "lchat/0.1";
const MAX_RELATIVE_REDIRECTS: usize = 10;
const METADATA_CONCURRENCY: usize = 8;
const PROGRESS_POLL_INTERVAL: Duration = Duration::from_millis(100);
const SPEED_WINDOW: Duration = Duration::from_secs(10);

/// Builds a fresh isolated [`XetSession`] in `Owned` runtime mode on a plain OS thread (outside
/// any Tokio runtime context) so [`XetSession::sigint_abort`] can tear down its runtime and kill
/// every in-flight HTTP range transfer immediately without affecting the host server or siblings.
async fn create_owned_xet_session() -> Result<XetSession, String> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || {
        // Start from high-performance bands (up to 124 concurrent streams, larger buffers),
        // with a 6-stream initial window and 64 MB minimum fetch size so first chunks arrive
        // within a few seconds while still scaling up automatically on fast links.
        let config = XetConfig::new().with_high_performance();
        let config = config
            .clone()
            .with_config("client.ac_initial_download_concurrency", "6")
            .unwrap_or(config);
        let config = config
            .clone()
            .with_config("reconstruction.min_reconstruction_fetch_size", "64mb")
            .unwrap_or(config);
        let res = XetSessionBuilder::new_with_config(config)
            .build()
            .map_err(|err| format!("Xet session initialization failed: {err}"));
        let _ = tx.send(res);
    });
    rx.await
        .map_err(|_| "Xet session builder thread exited unexpectedly".to_string())?
}

/// Immediately aborts an owned [`XetSession`] and shuts down its Tokio runtime on a plain OS
/// thread (dropping a Tokio runtime inside an async Tokio worker would panic).
pub(crate) fn abort_xet_session_async(session: XetSession) {
    std::thread::spawn(move || {
        let _ = session.sigint_abort();
        drop(session);
    });
}

/// Drops a completed owned [`XetSession`] cleanly on a plain OS thread so its owned Tokio runtime
/// shuts down outside any async worker context.
fn drop_xet_session_async(session: XetSession) {
    std::thread::spawn(move || {
        drop(session);
    });
}

/// RAII guard that calls [`abort_xet_session_async`] on drop unless disarmed after completion,
/// guaranteeing zero leaked Xet sockets or background threads on cancel, error, or panic.
struct OwnedXetSessionGuard {
    session: Option<XetSession>,
}

impl OwnedXetSessionGuard {
    fn new(session: XetSession) -> Self {
        Self {
            session: Some(session),
        }
    }

    fn finish_and_drop(mut self) {
        if let Some(session) = self.session.take() {
            drop_xet_session_async(session);
        }
    }
}

impl Drop for OwnedXetSessionGuard {
    fn drop(&mut self) {
        if let Some(session) = self.session.take() {
            abort_xet_session_async(session);
        }
    }
}

/// Probed Hugging Face Hub metadata for one file in a catalog entry.
pub(crate) struct RemoteFileMeta {
    pub(crate) filename: String,
    pub(crate) etag: String,
    pub(crate) commit_hash: String,
    pub(crate) xet_hash: Option<String>,
    pub(crate) file_size: u64,
}

/// Probed classification for one catalog file: full Hub metadata (eligible for Xet or cache reuse)
/// or fallback to `hf-hub`'s standard HTTP downloader.
pub(crate) enum ProbedFile {
    Meta(RemoteFileMeta),
    HttpFallback(String),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct XetTokenResponse {
    access_token: String,
    cas_url: String,
    exp: u64,
}

/// Concurrently probes Hugging Face Hub `HEAD` metadata for all files in `entry.files`, stopping
/// before external CDN redirects so `X-Xet-Hash`, `X-Linked-Etag`, `X-Linked-Size`, and
/// `X-Repo-Commit` headers are preserved.
pub(crate) async fn probe_files_metadata(
    endpoint: &str,
    repo: &str,
    files: &[String],
) -> Result<Vec<ProbedFile>, String> {
    let client = reqwest::Client::builder()
        .redirect(Policy::none())
        .user_agent(USER_AGENT)
        .build()
        .map_err(|err| format!("Failed to build HTTP metadata client: {err}"))?;
    let auth_header = resolve_auth_header();

    let results: Vec<Result<ProbedFile, String>> = stream::iter(files.iter().cloned())
        .map(|filename| {
            let client = client.clone();
            let endpoint = endpoint.to_string();
            let repo = repo.to_string();
            let auth = auth_header.clone();
            async move { probe_one_file(&client, &endpoint, &repo, &filename, auth.as_deref()).await }
        })
        .buffered(METADATA_CONCURRENCY)
        .collect()
        .await;

    results.into_iter().collect()
}

/// Issues a `HEAD` request for `filename`, following only relative `Location` redirects so Hub
/// Xet and linked-LFS headers on 302 redirects to external CDNs remain visible.
async fn probe_one_file(
    client: &reqwest::Client,
    endpoint: &str,
    repo: &str,
    filename: &str,
    auth: Option<&str>,
) -> Result<ProbedFile, String> {
    let base = endpoint.trim_end_matches('/');
    let mut url = reqwest::Url::parse(&format!("{base}/{repo}/resolve/main/{filename}"))
        .map_err(|err| format!("Invalid Hugging Face URL for `{filename}`: {err}"))?;

    let response = {
        let mut final_resp = None;
        for _ in 0..=MAX_RELATIVE_REDIRECTS {
            let mut req = client.head(url.clone());
            if let Some(bearer) = auth {
                req = req.header(reqwest::header::AUTHORIZATION, bearer);
            }
            let resp = req
                .send()
                .await
                .map_err(|err| format!("Hugging Face metadata request failed for `{filename}`: {err}"))?;

            if resp.status().is_redirection()
                && let Some(location) = resp
                    .headers()
                    .get(reqwest::header::LOCATION)
                    .and_then(|v| v.to_str().ok())
                && is_relative_location(location)
            {
                url = url
                    .join(location)
                    .map_err(|err| format!("Invalid redirect URL for `{filename}`: {err}"))?;
                continue;
            }
            final_resp = Some(resp);
            break;
        }
        final_resp.ok_or_else(|| format!("Too many redirects probing `{filename}`"))?
    };

    let status = response.status();
    if !status.is_success() && !status.is_redirection() {
        return Err(format!(
            "Hugging Face metadata request failed for `{filename}`: HTTP {status}"
        ));
    }

    let headers = response.headers();
    let etag = extract_etag(headers);
    let commit_hash = header_str(headers, "x-repo-commit").map(str::to_string);
    let xet_hash = header_str(headers, "x-xet-hash").map(str::to_string);
    let file_size = header_str(headers, "x-linked-size")
        .or_else(|| header_str(headers, "content-length"))
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(0);

    match (etag, commit_hash) {
        (Some(etag), Some(commit_hash)) => Ok(ProbedFile::Meta(RemoteFileMeta {
            filename: filename.to_string(),
            etag,
            commit_hash,
            xet_hash,
            file_size,
        })),
        _ => Ok(ProbedFile::HttpFallback(filename.to_string())),
    }
}

/// Downloads all `xet_files` concurrently inside one isolated high-performance owned
/// [`XetSession`] using unordered streams so chunks flush to disk as they arrive, reports smooth
/// rolling transfer speed into `store`, tears down the Xet runtime immediately on cancel, and
/// finalizes blobs plus standard Hugging Face cache symlinks on success.
pub(crate) async fn download_xet_batch(
    store: &Arc<WeightStore>,
    entry: &CatalogWeight,
    generation: u64,
    xet_files: &[RemoteFileMeta],
    base_bytes: u64,
    total_bytes: u64,
    started: Instant,
) -> Result<u64, String> {
    if xet_files.is_empty() {
        return Ok(0);
    }

    // Fetch one short-lived Xet CAS read token for the resolved commit (auto-refreshed by hf-xet).
    let endpoint = store.endpoint_base();
    let commit_hash = &xet_files[0].commit_hash;
    let token_url = format!(
        "{}/api/models/{}/xet-read-token/{commit_hash}",
        endpoint.trim_end_matches('/'),
        entry.repo
    );
    let token_info = fetch_xet_read_token(&token_url).await?;
    let refresh_headers = build_xet_auth_headers();

    // Create an isolated owned XetSession so Cancel can tear down its runtime and sockets at once.
    let session = create_owned_xet_session().await?;
    let session_guard = OwnedXetSessionGuard::new(session.clone());
    if !store.attach_xet_session(&entry.id, generation, session.clone()) {
        return Err("Download cancelled.".to_string());
    }

    let group = session
        .new_download_stream_group()
        .map_err(|err| format!("Xet download group setup failed: {err}"))?
        .with_endpoint(token_info.cas_url)
        .with_token_info(token_info.access_token, token_info.exp)
        .with_token_refresh_url(token_url, refresh_headers)
        .build()
        .await
        .map_err(|err| format!("Xet download group build failed: {err}"))?;

    let blobs_dir = repo_cache_dir(store.cache_dir(), &entry.repo).join("blobs");
    std::fs::create_dir_all(&blobs_dir)
        .map_err(|err| format!("Failed to create Hugging Face blobs directory: {err}"))?;

    let staged_paths: Vec<(&RemoteFileMeta, PathBuf, PathBuf)> = xet_files
        .iter()
        .filter(|file| file.xet_hash.is_some())
        .map(|file| {
            let blob_path = blobs_dir.join(&file.etag);
            let incomplete_path = PathBuf::from(format!("{}.incomplete", blob_path.display()));
            (file, incomplete_path, blob_path)
        })
        .collect();

    // Stream all Xet shards concurrently using out-of-order chunk writes to avoid head-of-line
    // stalls while reporting smooth real-time progress.
    let batch_written = Arc::new(AtomicU64::new(0));
    let download_futs = staged_paths.iter().map(|(file, incomplete_path, _)| {
        download_one_xet_stream(
            group.clone(),
            file,
            incomplete_path.clone(),
            Arc::clone(&batch_written),
        )
    });
    let batch_fut = try_join_all(download_futs);
    tokio::pin!(batch_fut);

    let transfer_started = Instant::now();
    let mut speed_samples: VecDeque<(Instant, u64)> = VecDeque::new();
    speed_samples.push_back((transfer_started, 0));
    let mut ticker = tokio::time::interval(PROGRESS_POLL_INTERVAL);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    let batch_result = loop {
        tokio::select! {
            res = &mut batch_fut => break res,
            _ = ticker.tick() => {
                let now = Instant::now();
                let written = batch_written.load(Ordering::Relaxed);
                let downloaded = base_bytes.saturating_add(written);
                let speed = rolling_speed(&mut speed_samples, now, written, transfer_started);
                store.update_progress(
                    &entry.id,
                    generation,
                    downloaded,
                    Some(total_bytes.max(downloaded)),
                    speed,
                );
            }
        }
    };

    if let Err(message) = batch_result {
        return Err(message);
    }

    // Finalize the Xet group and cleanly shut down the owned session off the Tokio thread,
    // then atomically promote blobs and symlinks.
    group.finish().await;
    drop(group);
    drop(session);
    session_guard.finish_and_drop();

    let mut batch_bytes = 0u64;
    for (file, incomplete_path, blob_path) in staged_paths {
        std::fs::rename(&incomplete_path, &blob_path).map_err(|err| {
            format!(
                "Failed to finalize downloaded blob for `{}`: {err}",
                file.filename
            )
        })?;
        finalize_cached_blob(
            store.cache_dir(),
            &entry.repo,
            &file.commit_hash,
            &file.filename,
            &file.etag,
        )?;
        let actual_len = std::fs::metadata(&blob_path)
            .map(|m| m.len())
            .unwrap_or(file.file_size);
        batch_bytes = batch_bytes.saturating_add(actual_len);
    }

    let final_downloaded = base_bytes.saturating_add(batch_bytes);
    let final_total = total_bytes.max(final_downloaded);
    let elapsed_secs = started.elapsed().as_secs_f64().max(0.001);
    let final_speed = (final_downloaded as f64 / elapsed_secs) as u64;
    store.update_progress(
        &entry.id,
        generation,
        final_downloaded,
        Some(final_total),
        final_speed,
    );

    Ok(batch_bytes)
}

/// Streams one Xet file via [`XetDownloadStreamGroup::download_unordered_stream`] directly to
/// `incomplete_path` at each chunk's exact byte offset, updating `batch_written` immediately.
async fn download_one_xet_stream(
    group: XetDownloadStreamGroup,
    file: &RemoteFileMeta,
    incomplete_path: PathBuf,
    batch_written: Arc<AtomicU64>,
) -> Result<(), String> {
    let xet_hash = file
        .xet_hash
        .as_deref()
        .ok_or_else(|| format!("Missing Xet hash for `{}`", file.filename))?;

    // Pre-create and size the `.incomplete` file so out-of-order positional writes land cleanly.
    let path_for_create = incomplete_path.clone();
    let expected_size = file.file_size;
    let filename_for_err = file.filename.clone();
    let out_file = tokio::task::spawn_blocking(move || -> Result<Arc<std::fs::File>, String> {
        let f = std::fs::File::create(&path_for_create)
            .map_err(|err| format!("Failed to create `{}`: {err}", path_for_create.display()))?;
        if expected_size > 0 {
            f.set_len(expected_size)
                .map_err(|err| format!("Failed to size `{filename_for_err}`: {err}"))?;
        }
        Ok(Arc::new(f))
    })
    .await
    .map_err(|err| format!("File setup worker panicked for `{}`: {err}", file.filename))??;

    let info = XetFileInfo::new(xet_hash.to_string(), file.file_size);
    let mut stream = group
        .download_unordered_stream(info, None)
        .await
        .map_err(|err| format!("Xet stream start failed for `{}`: {err}", file.filename))?;

    while let Some((offset, chunk)) = stream
        .next()
        .await
        .map_err(|err| format!("Xet download failed for `{}`: {err}", file.filename))?
    {
        let len = chunk.len() as u64;
        let file_ref = Arc::clone(&out_file);
        let name_for_err = file.filename.clone();
        tokio::task::spawn_blocking(move || write_all_at(&file_ref, &chunk, offset))
            .await
            .map_err(|err| format!("Disk write worker panicked for `{name_for_err}`: {err}"))?
            .map_err(|err| format!("Disk write failed for `{name_for_err}`: {err}"))?;
        batch_written.fetch_add(len, Ordering::Relaxed);
    }

    Ok(())
}

/// Writes `bytes` at `offset` in `file` without mutating a shared seek cursor on Unix.
fn write_all_at(file: &std::fs::File, bytes: &[u8], offset: u64) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileExt;
        file.write_all_at(bytes, offset)
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::FileExt;
        let mut written = 0usize;
        while written < bytes.len() {
            let n = file.seek_write(&bytes[written..], offset + written as u64)?;
            if n == 0 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::WriteZero,
                    "failed to write whole buffer",
                ));
            }
            written += n;
        }
        Ok(())
    }
}

/// Computes a smooth transfer rate over the last `SPEED_WINDOW`, falling back to cumulative speed
/// before the window fills.
fn rolling_speed(
    samples: &mut VecDeque<(Instant, u64)>,
    now: Instant,
    written: u64,
    started: Instant,
) -> u64 {
    samples.push_back((now, written));
    while samples.len() > 2
        && samples
            .front()
            .is_some_and(|(ts, _)| now.saturating_duration_since(*ts) > SPEED_WINDOW)
    {
        samples.pop_front();
    }
    if let Some(&(oldest_ts, oldest_bytes)) = samples.front() {
        let dt = now.saturating_duration_since(oldest_ts).as_secs_f64();
        if dt >= 0.25 {
            return (written.saturating_sub(oldest_bytes) as f64 / dt) as u64;
        }
    }
    let elapsed = now.saturating_duration_since(started).as_secs_f64().max(0.001);
    (written as f64 / elapsed) as u64
}

/// Writes `refs/main` and creates the Hugging Face snapshot symlink pointing to `blobs/<etag>`.
pub(crate) fn finalize_cached_blob(
    cache_dir: &Path,
    repo: &str,
    commit_hash: &str,
    filename: &str,
    etag: &str,
) -> Result<(), String> {
    let repo_dir = repo_cache_dir(cache_dir, repo);
    let refs_dir = repo_dir.join("refs");
    std::fs::create_dir_all(&refs_dir)
        .map_err(|err| format!("Failed to create Hugging Face refs directory: {err}"))?;
    std::fs::write(refs_dir.join("main"), commit_hash)
        .map_err(|err| format!("Failed to write Hugging Face ref `main`: {err}"))?;

    let pointer = repo_dir.join("snapshots").join(commit_hash).join(filename);
    if let Some(parent) = pointer.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|err| format!("Failed to create snapshot directory for `{filename}`: {err}"))?;
    }
    let _ = std::fs::remove_file(&pointer);

    // Compute relative path from snapshot pointer parent back to `blobs/<etag>`.
    let depth = Path::new(filename)
        .parent()
        .map(|p| p.components().count())
        .unwrap_or(0);
    let mut rel_blob = PathBuf::new();
    for _ in 0..(depth + 2) {
        rel_blob.push("..");
    }
    rel_blob.push("blobs");
    rel_blob.push(etag);

    #[cfg(unix)]
    std::os::unix::fs::symlink(&rel_blob, &pointer)
        .map_err(|err| format!("Failed to link cached snapshot `{filename}`: {err}"))?;
    #[cfg(windows)]
    {
        let blob_path = repo_dir.join("blobs").join(etag);
        std::fs::copy(&blob_path, &pointer)
            .map_err(|err| format!("Failed to copy cached snapshot `{filename}`: {err}"))?;
    }
    Ok(())
}

/// Requests a short-lived Xet CAS read token and endpoint URL from Hugging Face Hub.
async fn fetch_xet_read_token(token_url: &str) -> Result<XetTokenResponse, String> {
    let client = reqwest::Client::builder()
        .user_agent(USER_AGENT)
        .build()
        .map_err(|err| format!("Failed to build Xet token client: {err}"))?;
    let mut req = client.get(token_url);
    if let Some(bearer) = resolve_auth_header() {
        req = req.header(reqwest::header::AUTHORIZATION, bearer);
    }
    let resp = req
        .send()
        .await
        .map_err(|err| format!("Xet read token request failed: {err}"))?;
    let status = resp.status();
    if !status.is_success() {
        return Err(format!("Xet read token request failed: HTTP {status}"));
    }
    resp.json::<XetTokenResponse>()
        .await
        .map_err(|err| format!("Invalid Xet read token response: {err}"))
}

/// Builds `http::HeaderMap` carrying user-agent and optional bearer token for `hf-xet` refresh calls.
fn build_xet_auth_headers() -> HeaderMap {
    let mut headers = HeaderMap::new();
    if let Ok(ua) = HeaderValue::from_str(USER_AGENT) {
        headers.insert(header::USER_AGENT, ua);
    }
    if let Some(bearer) = resolve_auth_header()
        && let Ok(val) = HeaderValue::from_str(&bearer)
    {
        headers.insert(header::AUTHORIZATION, val);
    }
    headers
}

/// Resolves an optional `Bearer <token>` header from `HF_TOKEN` or `HUGGING_FACE_HUB_TOKEN`.
pub(crate) fn resolve_auth_header() -> Option<String> {
    let token = std::env::var("HF_TOKEN")
        .ok()
        .or_else(|| std::env::var("HUGGING_FACE_HUB_TOKEN").ok())?;
    let trimmed = token.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(format!("Bearer {trimmed}"))
    }
}

/// Extracts and normalizes `X-Linked-Etag` (preferred) or `ETag`, stripping `W/` and quotes.
fn extract_etag(headers: &reqwest::header::HeaderMap) -> Option<String> {
    let raw = header_str(headers, "x-linked-etag").or_else(|| header_str(headers, "etag"))?;
    let normalized = raw.strip_prefix("W/").unwrap_or(raw).trim_matches('"');
    if normalized.is_empty() {
        None
    } else {
        Some(normalized.to_string())
    }
}

/// Reads an ASCII header value by lowercase name.
fn header_str<'a>(headers: &'a reqwest::header::HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name).and_then(|v| v.to_str().ok())
}

/// Returns `true` when `location` is a relative URL path rather than a cross-host redirect.
fn is_relative_location(location: &str) -> bool {
    !location.starts_with("http://")
        && !location.starts_with("https://")
        && !location.starts_with("//")
}
