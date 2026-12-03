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
    catalog::CatalogVariant,
    hub::{USER_AGENT, hub_http_client, non_empty_trimmed},
    store::{WeightStore, repo_cache_dir},
};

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
        // Start from high-performance bands (up to 124 concurrent streams, larger buffers) with
        // a 6-stream initial window and 64 MB minimum fetch size so first chunks arrive quickly.
        let mut config = XetConfig::new().with_high_performance();
        for (key, value) in [
            ("client.ac_initial_download_concurrency", "6"),
            ("reconstruction.min_reconstruction_fetch_size", "64mb"),
        ] {
            if let Ok(updated) = config.clone().with_config(key, value) {
                config = updated;
            }
        }
        let res = XetSessionBuilder::new_with_config(config)
            .build()
            .map_err(|err| format!("Xet session initialization failed: {err}"));
        let _ = tx.send(res);
    });
    rx.await
        .map_err(|_| "Xet session builder thread exited unexpectedly".to_string())?
}

/// Shuts down an owned [`XetSession`] on a plain OS thread (dropping a Tokio runtime inside an
/// async Tokio worker would panic), aborting in-flight transfers immediately when `abort` is `true`.
pub(crate) fn shutdown_xet_session_async(session: XetSession, abort: bool) {
    std::thread::spawn(move || {
        if abort {
            let _ = session.sigint_abort();
        }
        drop(session);
    });
}

/// RAII guard that aborts an owned [`XetSession`] on drop unless disarmed after completion,
/// guaranteeing zero leaked Xet sockets or background threads on cancel, error, or panic.
struct OwnedXetSessionGuard(Option<XetSession>);

impl OwnedXetSessionGuard {
    /// Disarms the abort guard and shuts down the completed [`XetSession`] cleanly.
    fn finish_and_drop(mut self) {
        if let Some(session) = self.0.take() {
            shutdown_xet_session_async(session, false);
        }
    }
}

impl Drop for OwnedXetSessionGuard {
    /// Aborts any still-owned [`XetSession`] off the async worker thread when dropped early.
    fn drop(&mut self) {
        if let Some(session) = self.0.take() {
            shutdown_xet_session_async(session, true);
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

/// Concurrently probes Hugging Face Hub `HEAD` metadata for all files in `files`, stopping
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
    let auth = resolve_auth_header();
    let auth_ref = auth.as_deref();
    let results: Vec<Result<ProbedFile, String>> = stream::iter(0..files.len())
        .map(|idx| probe_one_file(&client, endpoint, repo, &files[idx], auth_ref))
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

    // Follow only same-origin relative redirects; stop before external CDN redirects.
    let mut response = None;
    for _ in 0..=MAX_RELATIVE_REDIRECTS {
        let mut req = client.head(url.clone());
        if let Some(bearer) = auth {
            req = req.header(reqwest::header::AUTHORIZATION, bearer);
        }
        let resp = req.send().await.map_err(|err| {
            format!("Hugging Face metadata request failed for `{filename}`: {err}")
        })?;
        if resp.status().is_redirection()
            && let Some(loc) = header_str(resp.headers(), "location")
            && is_relative_location(loc)
        {
            url = url
                .join(loc)
                .map_err(|err| format!("Invalid redirect URL for `{filename}`: {err}"))?;
            continue;
        }
        response = Some(resp);
        break;
    }
    let response = response.ok_or_else(|| format!("Too many redirects probing `{filename}`"))?;

    let status = response.status();
    if !status.is_success() && !status.is_redirection() {
        return Err(format!(
            "Hugging Face metadata request failed for `{filename}`: HTTP {status}"
        ));
    }

    let headers = response.headers();
    let file_size = header_str(headers, "x-linked-size")
        .or_else(|| header_str(headers, "content-length"))
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(0);

    match (extract_etag(headers), header_str(headers, "x-repo-commit")) {
        (Some(etag), Some(commit_hash)) => Ok(ProbedFile::Meta(RemoteFileMeta {
            filename: filename.to_string(),
            etag,
            commit_hash: commit_hash.to_string(),
            xet_hash: header_str(headers, "x-xet-hash").map(str::to_string),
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
    entry: &CatalogVariant,
    generation: u64,
    xet_files: &[RemoteFileMeta],
    base_bytes: u64,
    total_bytes: u64,
    started: Instant,
) -> Result<(), String> {
    if xet_files.is_empty() {
        return Ok(());
    }

    // Fetch one short-lived Xet CAS read token for the resolved commit (auto-refreshed by hf-xet).
    let token_url = format!(
        "{}/api/models/{}/xet-read-token/{}",
        store.endpoint_base().trim_end_matches('/'),
        entry.repo,
        xet_files[0].commit_hash,
    );
    let token_info = fetch_xet_read_token(&token_url).await?;

    // Create an isolated owned XetSession so Cancel can tear down its runtime and sockets at once.
    let session = create_owned_xet_session().await?;
    let session_guard = OwnedXetSessionGuard(Some(session.clone()));
    if !store.attach_xet_session(&entry.id, generation, session.clone()) {
        return Err("Download cancelled.".to_string());
    }

    let group = session
        .new_download_stream_group()
        .map_err(|err| format!("Xet download group setup failed: {err}"))?
        .with_endpoint(token_info.cas_url)
        .with_token_info(token_info.access_token, token_info.exp)
        .with_token_refresh_url(token_url, build_xet_auth_headers())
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
            let incomplete_path = blobs_dir.join(format!("{}.incomplete", file.etag));
            let blob_path = blobs_dir.join(&file.etag);
            (file, incomplete_path, blob_path)
        })
        .collect();

    // Stream all Xet shards concurrently using out-of-order positional writes while polling speed.
    let batch_written = Arc::new(AtomicU64::new(0));
    let batch_fut = try_join_all(staged_paths.iter().map(|(file, incomplete_path, _)| {
        download_one_xet_stream(
            group.clone(),
            file,
            incomplete_path.clone(),
            Arc::clone(&batch_written),
        )
    }));
    tokio::pin!(batch_fut);

    let transfer_started = Instant::now();
    let mut speed_samples = VecDeque::from([(transfer_started, 0)]);
    let mut ticker = tokio::time::interval(PROGRESS_POLL_INTERVAL);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    loop {
        tokio::select! {
            res = &mut batch_fut => {
                res?;
                break;
            }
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
    }

    // Finalize the Xet group and shut down the owned session off the Tokio thread, then promote blobs.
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
        let actual_len = finalize_cached_blob(store.cache_dir(), &entry.repo, file)?;
        batch_bytes = batch_bytes.saturating_add(actual_len);
    }

    let final_downloaded = base_bytes.saturating_add(batch_bytes);
    let elapsed_secs = started.elapsed().as_secs_f64().max(0.001);
    store.update_progress(
        &entry.id,
        generation,
        final_downloaded,
        Some(total_bytes.max(final_downloaded)),
        (final_downloaded as f64 / elapsed_secs) as u64,
    );
    Ok(())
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
    let expected_size = file.file_size;
    let filename = file.filename.clone();
    let out_file = tokio::task::spawn_blocking(move || -> Result<Arc<std::fs::File>, String> {
        let f = std::fs::File::create(&incomplete_path)
            .map_err(|err| format!("Failed to create `{}`: {err}", incomplete_path.display()))?;
        if expected_size > 0 {
            f.set_len(expected_size)
                .map_err(|err| format!("Failed to size `{filename}`: {err}"))?;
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
        let name = file.filename.clone();
        tokio::task::spawn_blocking(move || write_all_at(&file_ref, &chunk, offset))
            .await
            .map_err(|err| format!("Disk write worker panicked for `{name}`: {err}"))?
            .map_err(|err| format!("Disk write failed for `{name}`: {err}"))?;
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
    let (base_ts, base_bytes) = samples
        .front()
        .copied()
        .filter(|(ts, _)| now.saturating_duration_since(*ts).as_secs_f64() >= 0.25)
        .unwrap_or((started, 0));
    let elapsed = now
        .saturating_duration_since(base_ts)
        .as_secs_f64()
        .max(0.001);
    (written.saturating_sub(base_bytes) as f64 / elapsed) as u64
}

/// Writes `refs/main`, creates the Hugging Face snapshot symlink pointing to `blobs/<etag>`, and
/// returns the actual on-disk blob byte length (falling back to `file.file_size`).
pub(crate) fn finalize_cached_blob(
    cache_dir: &Path,
    repo: &str,
    file: &RemoteFileMeta,
) -> Result<u64, String> {
    let repo_dir = repo_cache_dir(cache_dir, repo);
    let refs_dir = repo_dir.join("refs");
    std::fs::create_dir_all(&refs_dir)
        .map_err(|err| format!("Failed to create Hugging Face refs directory: {err}"))?;
    std::fs::write(refs_dir.join("main"), &file.commit_hash)
        .map_err(|err| format!("Failed to write Hugging Face ref `main`: {err}"))?;

    let pointer = repo_dir
        .join("snapshots")
        .join(&file.commit_hash)
        .join(&file.filename);
    if let Some(parent) = pointer.parent() {
        std::fs::create_dir_all(parent).map_err(|err| {
            format!(
                "Failed to create snapshot directory for `{}`: {err}",
                file.filename
            )
        })?;
    }
    let _ = std::fs::remove_file(&pointer);

    // Compute relative path from snapshot pointer parent back to `blobs/<etag>`.
    let depth = Path::new(&file.filename)
        .parent()
        .map_or(0, |p| p.components().count());
    let mut rel_blob: PathBuf = (0..(depth + 2)).map(|_| "..").collect();
    rel_blob.push("blobs");
    rel_blob.push(&file.etag);

    let blob_path = repo_dir.join("blobs").join(&file.etag);
    #[cfg(unix)]
    std::os::unix::fs::symlink(&rel_blob, &pointer)
        .map_err(|err| format!("Failed to link cached snapshot `{}`: {err}", file.filename))?;
    #[cfg(windows)]
    std::fs::copy(&blob_path, &pointer)
        .map_err(|err| format!("Failed to copy cached snapshot `{}`: {err}", file.filename))?;

    Ok(std::fs::metadata(&blob_path)
        .map(|m| m.len())
        .unwrap_or(file.file_size))
}

/// Requests a short-lived Xet CAS read token and endpoint URL from Hugging Face Hub.
async fn fetch_xet_read_token(token_url: &str) -> Result<XetTokenResponse, String> {
    let client = hub_http_client().map_err(|err| err.to_string())?;
    let mut req = client.get(token_url);
    if let Some(bearer) = resolve_auth_header() {
        req = req.header(reqwest::header::AUTHORIZATION, bearer);
    }
    let resp = req
        .send()
        .await
        .map_err(|err| format!("Xet read token request failed: {err}"))?;
    if !resp.status().is_success() {
        return Err(format!(
            "Xet read token request failed: HTTP {}",
            resp.status()
        ));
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
    non_empty_trimmed(Some(&token)).map(|trimmed| format!("Bearer {trimmed}"))
}

/// Extracts and normalizes `X-Linked-Etag` (preferred) or `ETag`, stripping `W/` and quotes.
fn extract_etag(headers: &reqwest::header::HeaderMap) -> Option<String> {
    let raw = header_str(headers, "x-linked-etag").or_else(|| header_str(headers, "etag"))?;
    let normalized = raw.strip_prefix("W/").unwrap_or(raw).trim_matches('"');
    (!normalized.is_empty()).then(|| normalized.to_string())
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
