//! Direct high-performance `xet-data` streaming batch downloader using an isolated owned
//! [`XetRuntime`] per download job so pause or cancellation tears down the Xet runtime and all
//! in-flight sockets immediately via [`XetRuntime::perform_sigint_shutdown`], while polling
//! packet-level transfer progress from [`FileDownloadSession::report`].

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};
use std::time::{Duration, Instant};

use futures::stream::{self, StreamExt};
use reqwest::header::{AUTHORIZATION, HeaderMap, HeaderValue, USER_AGENT as USER_AGENT_HEADER};
use reqwest::redirect::Policy;
use serde::Deserialize;
use xet_client::cas_client::auth::{AuthConfig, DirectRefreshRouteTokenRefresher, TokenRefresher};
use xet_client::common::http_client::build_http_client;
use xet_data::processing::configurations::{SessionContext, TranslatorConfig};
use xet_data::processing::{FileDownloadSession, XetFileInfo};
use xet_runtime::config::XetConfig;
use xet_runtime::core::{XetContext, XetRuntime};
use xet_runtime::utils::UniqueId;

use crate::{
    catalog::VariantEntry,
    hub::{USER_AGENT, hub_http_client, non_empty_trimmed},
    resume::{ResumeMap, ResumeVariantMeta, remove_sidecar},
    store::{WeightStore, repo_cache_dir},
};

const MAX_RELATIVE_REDIRECTS: usize = 10;
const METADATA_CONCURRENCY: usize = 8;
const PROGRESS_POLL_INTERVAL: Duration = Duration::from_millis(100);
const SPEED_WINDOW: Duration = Duration::from_secs(10);
const SPEED_STALE_AFTER: Duration = Duration::from_secs(10);
const STALL_WATCHDOG_TIMEOUT: Duration = Duration::from_secs(60);
const MAX_STALL_RETRIES: usize = 4;
const MAX_TOTAL_RESUME_ATTEMPTS: usize = 32;

/// Builds a fresh isolated [`XetRuntime`] + tuned [`XetConfig`] on a plain OS thread (outside any
/// Tokio runtime context) so pause/cancel can tear down every in-flight range socket immediately
/// without affecting the host server or sibling downloads.
async fn create_owned_xet_runtime() -> Result<(Arc<XetRuntime>, XetConfig), String> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || {
        // Keep per-stream throughput high enough to finish 16-64 MB Xorbs without read-timeout
        // resets on slower links (2..16 adaptive streams starting at 4, 128-256 MB buffer) while
        // capping internal retry sleeps at 20s so transient drops never freeze for minutes.
        let mut config = XetConfig::new().with_high_performance();
        for (key, value) in [
            ("client.connect_timeout", "15s"),
            ("client.read_timeout", "45s"),
            ("client.retry_max_attempts", "4"),
            ("client.retry_base_delay", "1000ms"),
            ("client.retry_max_duration", "20s"),
            ("client.ac_min_download_concurrency", "2"),
            ("client.ac_initial_download_concurrency", "4"),
            ("client.ac_max_download_concurrency", "16"),
            ("reconstruction.min_reconstruction_fetch_size", "16mb"),
            ("reconstruction.min_prefetch_buffer", "64mb"),
            ("reconstruction.download_buffer_size", "128mb"),
            ("reconstruction.download_buffer_perfile_size", "64mb"),
            ("reconstruction.download_buffer_limit", "256mb"),
        ] {
            if let Ok(updated) = config.clone().with_config(key, value) {
                config = updated;
            }
        }
        let res = XetRuntime::new(&config)
            .map(|rt| (rt, config))
            .map_err(|err| format!("Xet runtime initialization failed: {err}"));
        let _ = tx.send(res);
    });
    rx.await
        .map_err(|_| "Xet runtime builder thread exited unexpectedly".to_string())?
}

/// Shuts down an owned [`XetRuntime`] on a plain OS thread (dropping a Tokio runtime inside an
/// async Tokio worker would panic), aborting in-flight transfers immediately when `abort` is `true`.
pub(crate) fn shutdown_xet_runtime_async(runtime: Arc<XetRuntime>, abort: bool) {
    std::thread::spawn(move || {
        if abort {
            runtime.perform_sigint_shutdown();
        }
        drop(runtime);
    });
}

/// RAII guard that aborts an owned [`XetRuntime`] on drop unless disarmed after completion,
/// guaranteeing zero leaked Xet sockets or background threads on pause, cancel, error, or panic.
struct OwnedXetRuntimeGuard(Option<Arc<XetRuntime>>);

impl OwnedXetRuntimeGuard {
    /// Returns a borrowed handle to the guarded [`XetRuntime`].
    fn runtime(&self) -> &Arc<XetRuntime> {
        self.0
            .as_ref()
            .expect("OwnedXetRuntimeGuard accessed after disarming")
    }

    /// Disarms the abort guard and shuts down the completed [`XetRuntime`] cleanly.
    fn finish_and_drop(mut self) {
        if let Some(runtime) = self.0.take() {
            shutdown_xet_runtime_async(runtime, false);
        }
    }
}

impl Drop for OwnedXetRuntimeGuard {
    /// Aborts any still-owned [`XetRuntime`] off the async worker thread when dropped early.
    fn drop(&mut self) {
        if let Some(runtime) = self.0.take() {
            shutdown_xet_runtime_async(runtime, true);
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
    auth: Option<&str>,
) -> Result<Vec<ProbedFile>, String> {
    let client = reqwest::Client::builder()
        .redirect(Policy::none())
        .user_agent(USER_AGENT)
        .build()
        .map_err(|err| format!("Failed to build HTTP metadata client: {err}"))?;
    let results: Vec<Result<ProbedFile, String>> = stream::iter(0..files.len())
        .map(|idx| probe_one_file(&client, endpoint, repo, &files[idx], auth))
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
            req = req.header(AUTHORIZATION, bearer);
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

/// Builds a [`FileDownloadSession`] on `runtime` configured with `token_info` and automatic token
/// refresh at `token_url`.
async fn build_download_session(
    runtime: &Arc<XetRuntime>,
    config: XetConfig,
    token_info: XetTokenResponse,
    token_url: String,
    auth: Option<String>,
) -> Result<Arc<FileDownloadSession>, String> {
    let ctx = XetContext::new(config, Arc::clone(runtime));
    let session_id = UniqueId::new().to_string();
    let refresh_headers = build_xet_auth_headers(auth.as_deref());

    runtime
        .bridge_async("build_xet_download_session", async move {
            let refresh_client =
                build_http_client(&ctx, &session_id, None, Some(Arc::new(refresh_headers)))
                    .map_err(|err| format!("Xet token refresh client setup failed: {err}"))?;
            let refresher: Arc<dyn TokenRefresher> = Arc::new(
                DirectRefreshRouteTokenRefresher::new(ctx.clone(), token_url, refresh_client, None),
            );
            let session_context = SessionContext {
                endpoint: token_info.cas_url,
                auth: AuthConfig::maybe_new(
                    Some(token_info.access_token),
                    Some(token_info.exp),
                    Some(refresher),
                ),
                custom_headers: None,
                repo_paths: vec!["".into()],
                session_id: Some(session_id),
                cache_root: None,
            };
            let translator_config = TranslatorConfig::new(&ctx, session_context)
                .map_err(|err| format!("Xet translator config failed: {err}"))?;
            FileDownloadSession::new(Arc::new(translator_config), None)
                .await
                .map_err(|err| format!("Xet download session build failed: {err}"))
        })
        .await
        .map_err(|err| format!("Xet runtime bridge failed: {err}"))?
}

/// Downloads all `xet_files` concurrently inside an isolated owned [`XetRuntime`] using unordered
/// range streams with immediate `.incomplete.resume` persistence, polls live packet-level progress
/// from [`FileDownloadSession::report`], automatically resumes missing ranges after transient
/// mid-stream errors, and finalizes blobs + symlinks on success.
pub(crate) async fn download_xet_batch(
    store: &Arc<WeightStore>,
    entry: &VariantEntry,
    generation: u64,
    xet_files: &[RemoteFileMeta],
    base_bytes: u64,
    total_bytes: u64,
    started: Instant,
) -> Result<(), String> {
    if xet_files.is_empty() {
        return Ok(());
    }

    let variant = &entry.variant;
    let variant_meta = ResumeVariantMeta {
        files: variant.files.clone(),
        display_name: (!entry.model_name.is_empty()).then(|| entry.model_name.clone()),
        quantization: (!variant.quantization.is_empty()).then(|| variant.quantization.clone()),
        total_size_bytes: (total_bytes > 0).then_some(total_bytes),
        license: (!entry.license.is_empty()).then(|| entry.license.clone()),
    };

    let blobs_dir = repo_cache_dir(store.cache_dir(), &variant.repo).join("blobs");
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

    let batch_target_bytes = staged_paths
        .iter()
        .fold(0u64, |acc, (file, _, _)| acc.saturating_add(file.file_size));

    // Seed progress from saved resume sidecars in a single pass and detect already-complete blobs.
    let mut resumed_bytes = 0u64;
    let mut all_already_complete = true;
    for (file, incomplete_path, _) in &staged_paths {
        match ResumeMap::load_if_valid(incomplete_path, file.file_size) {
            Some(map) => {
                resumed_bytes = resumed_bytes.saturating_add(map.completed_bytes());
                if !map.missing_ranges().is_empty() {
                    all_already_complete = false;
                }
            }
            None => all_already_complete = false,
        }
    }
    let batch_written = Arc::new(AtomicU64::new(resumed_bytes));
    if resumed_bytes > 0 {
        let downloaded = base_bytes.saturating_add(resumed_bytes);
        store.update_progress(
            &variant.id,
            generation,
            downloaded,
            Some(total_bytes.max(downloaded)),
            0,
        );
    }

    if !all_already_complete {
        let auth = store.auth_header();
        let token_url = format!(
            "{}/api/models/{}/xet-read-token/{}",
            store.endpoint_base().trim_end_matches('/'),
            variant.repo,
            xet_files[0].commit_hash,
        );
        let transfer_started = Instant::now();
        let mut speed_samples = VecDeque::from([(transfer_started, 0)]);
        let mut peak_written = resumed_bytes;
        let mut stalls_without_progress = 0usize;
        let mut total_attempts = 0usize;

        loop {
            // Fetch a fresh short-lived Xet CAS read token (fail fast on initial attempt; back off
            // and retry transient network failures during automatic in-job resume).
            let token_info = match fetch_xet_read_token(&token_url, auth.as_deref()).await {
                Ok(info) => info,
                Err(err) => {
                    if total_attempts == 0 {
                        return Err(err);
                    }
                    wait_retry_backoff(
                        store,
                        &variant.id,
                        generation,
                        false,
                        &mut stalls_without_progress,
                        &mut total_attempts,
                        err,
                    )
                    .await?;
                    continue;
                }
            };

            // Create an isolated owned XetRuntime wrapped immediately in an RAII guard so every
            // inner handle drops before the final Arc is moved onto a plain OS thread.
            let (runtime, config) = create_owned_xet_runtime().await?;
            let runtime_guard = OwnedXetRuntimeGuard(Some(runtime));
            if !store.attach_xet_runtime(
                &variant.id,
                generation,
                Arc::clone(runtime_guard.runtime()),
            ) {
                return Err("Download cancelled.".to_string());
            }

            let download_session = build_download_session(
                runtime_guard.runtime(),
                config,
                token_info,
                token_url.clone(),
                auth.clone(),
            )
            .await?;

            // Download shards sequentially so each shard gets full link bandwidth and buffer
            // capacity, finishing Xorbs and flushing `.incomplete.resume` much faster. Scope
            // `batch_fut` tightly so it drops before `download_session` and `runtime_guard`.
            let before_attempt = batch_written.load(Ordering::Relaxed);
            let attempt_res = {
                let batch_fut = async {
                    for (file, incomplete_path, _) in &staged_paths {
                        download_one_xet_stream(
                            Arc::clone(runtime_guard.runtime()),
                            Arc::clone(&download_session),
                            file,
                            incomplete_path.clone(),
                            variant_meta.clone(),
                            Arc::clone(&batch_written),
                        )
                        .await?;
                    }
                    Ok::<(), String>(())
                };
                tokio::pin!(batch_fut);

                let mut ticker = tokio::time::interval(PROGRESS_POLL_INTERVAL);
                ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                let mut last_attempt_wire = 0u64;
                let mut last_attempt_disk = before_attempt;
                let mut last_progress_at = Instant::now();

                loop {
                    tokio::select! {
                        res = &mut batch_fut => break res,
                        _ = ticker.tick() => {
                            let now = Instant::now();
                            let disk_written = batch_written.load(Ordering::Relaxed);
                            let report = download_session.report();
                            // Combine packet-level network transfer bytes with confirmed disk writes so
                            // progress, speed, and ETA update smoothly between Xorb block flushes.
                            let disk_delta = disk_written.saturating_sub(before_attempt);
                            let wire_delta = report
                                .total_transfer_bytes_completed
                                .max(report.total_bytes_completed);
                            if wire_delta > last_attempt_wire || disk_written > last_attempt_disk {
                                last_attempt_wire = last_attempt_wire.max(wire_delta);
                                last_attempt_disk = last_attempt_disk.max(disk_written);
                                last_progress_at = now;
                            } else if now.saturating_duration_since(last_progress_at)
                                >= STALL_WATCHDOG_TIMEOUT
                            {
                                break Err(format!(
                                    "Xet download stalled for {}s; reconnecting.",
                                    STALL_WATCHDOG_TIMEOUT.as_secs()
                                ));
                            }

                            let attempt_progress = before_attempt
                                .saturating_add(disk_delta.max(wire_delta))
                                .min(batch_target_bytes);
                            peak_written = peak_written.max(attempt_progress);

                            let newly_transferred = peak_written.saturating_sub(resumed_bytes);
                            let downloaded = base_bytes.saturating_add(peak_written);
                            let rolling = rolling_speed(
                                &mut speed_samples,
                                now,
                                newly_transferred,
                                transfer_started,
                            );
                            let speed = if now.saturating_duration_since(last_progress_at)
                                >= SPEED_STALE_AFTER
                            {
                                0
                            } else {
                                report
                                    .total_transfer_bytes_completion_rate
                                    .filter(|rate| rate.is_finite() && *rate > 0.0)
                                    .map(|rate| rate as u64)
                                    .unwrap_or(rolling)
                            };
                            store.update_progress(
                                &variant.id,
                                generation,
                                downloaded,
                                Some(total_bytes.max(downloaded)),
                                speed,
                            );
                        }
                    }
                }
            };

            match attempt_res {
                Ok(_) => {
                    let session_for_fin = Arc::clone(&download_session);
                    let _ = runtime_guard
                        .runtime()
                        .bridge_async("finalize_xet_download_session", async move {
                            let _ = session_for_fin.finalize().await;
                        })
                        .await;
                    drop(download_session);
                    runtime_guard.finish_and_drop();
                    break;
                }
                Err(err) => {
                    download_session.abort_active_streams();
                    drop(download_session);
                    drop(runtime_guard);

                    let made_disk_progress = batch_written.load(Ordering::Relaxed) > before_attempt;
                    wait_retry_backoff(
                        store,
                        &variant.id,
                        generation,
                        made_disk_progress,
                        &mut stalls_without_progress,
                        &mut total_attempts,
                        err,
                    )
                    .await?;
                }
            }
        }
    }

    let mut batch_bytes = 0u64;
    for (file, incomplete_path, blob_path) in staged_paths {
        remove_sidecar(&incomplete_path);
        std::fs::rename(&incomplete_path, &blob_path).map_err(|err| {
            format!(
                "Failed to finalize downloaded blob for `{}`: {err}",
                file.filename
            )
        })?;
        let actual_len = finalize_cached_blob(store.cache_dir(), &variant.repo, file)?;
        batch_bytes = batch_bytes.saturating_add(actual_len);
    }

    let final_downloaded = base_bytes.saturating_add(batch_bytes);
    let newly_downloaded = final_downloaded.saturating_sub(resumed_bytes);
    let elapsed_secs = started.elapsed().as_secs_f64().max(0.001);
    store.update_progress(
        &variant.id,
        generation,
        final_downloaded,
        Some(total_bytes.max(final_downloaded)),
        (newly_downloaded as f64 / elapsed_secs) as u64,
    );
    Ok(())
}

/// Streams all missing byte ranges for one Xet file via
/// [`FileDownloadSession::download_unordered_stream`] directly to `incomplete_path` at exact file
/// offsets, persisting `.incomplete.resume` immediately after setup and every written chunk so
/// pausing, restarting, or retrying never loses resumable state or completed blocks.
async fn download_one_xet_stream(
    runtime: Arc<XetRuntime>,
    download_session: Arc<FileDownloadSession>,
    file: &RemoteFileMeta,
    incomplete_path: PathBuf,
    variant_meta: ResumeVariantMeta,
    batch_written: Arc<AtomicU64>,
) -> Result<(), String> {
    let xet_hash = file
        .xet_hash
        .as_deref()
        .ok_or_else(|| format!("Missing Xet hash for `{}`", file.filename))?;

    let expected_size = file.file_size;
    let filename = file.filename.clone();
    let setup_path = incomplete_path.clone();
    let (out_file, mut resume) =
        tokio::task::spawn_blocking(move || -> Result<(Arc<std::fs::File>, ResumeMap), String> {
            if let Some(mut existing) = ResumeMap::load_if_valid(&setup_path, expected_size) {
                if existing.ensure_metadata(&filename, &variant_meta) {
                    let _ = existing.save(&setup_path);
                }
                let f = std::fs::OpenOptions::new()
                    .read(true)
                    .write(true)
                    .open(&setup_path)
                    .map_err(|err| format!("Failed to open `{}`: {err}", setup_path.display()))?;
                return Ok((Arc::new(f), existing));
            }
            remove_sidecar(&setup_path);
            let f = std::fs::File::create(&setup_path)
                .map_err(|err| format!("Failed to create `{}`: {err}", setup_path.display()))?;
            if expected_size > 0 {
                f.set_len(expected_size)
                    .map_err(|err| format!("Failed to size `{filename}`: {err}"))?;
            }
            let resume = ResumeMap::new(filename, expected_size, variant_meta);
            if expected_size > 0 {
                let _ = resume.save(&setup_path);
            }
            Ok((Arc::new(f), resume))
        })
        .await
        .map_err(|err| format!("File setup worker panicked for `{}`: {err}", file.filename))??;

    let request_ranges: Vec<Option<std::ops::Range<u64>>> = if expected_size == 0 {
        vec![None]
    } else {
        resume
            .missing_ranges()
            .into_iter()
            .map(|range| (range.start != 0 || range.end != expected_size).then_some(range))
            .collect()
    };
    if request_ranges.is_empty() {
        return Ok(());
    }

    let info = XetFileInfo::new(xet_hash.to_string(), file.file_size);

    for request_range in request_ranges {
        let range_start = request_range.as_ref().map_or(0, |r| r.start);
        let session_for_stream = Arc::clone(&download_session);
        let info_for_stream = info.clone();
        let (_, mut stream) = runtime
            .bridge_async("start_xet_unordered_stream", async move {
                session_for_stream
                    .download_unordered_stream(&info_for_stream, request_range)
                    .await
            })
            .await
            .map_err(|err| format!("Xet stream bridge failed for `{}`: {err}", file.filename))?
            .map_err(|err| format!("Xet stream start failed for `{}`: {err}", file.filename))?;

        while let Some((rel_offset, chunk)) = stream
            .next()
            .await
            .map_err(|err| format!("Xet download failed for `{}`: {err}", file.filename))?
        {
            let abs_offset = range_start.saturating_add(rel_offset);
            let len = chunk.len() as u64;
            let file_ref = Arc::clone(&out_file);
            let name = file.filename.clone();
            tokio::task::spawn_blocking(move || write_all_at(&file_ref, &chunk, abs_offset))
                .await
                .map_err(|err| format!("Disk write worker panicked for `{name}`: {err}"))?
                .map_err(|err| format!("Disk write failed for `{name}`: {err}"))?;

            let added = resume.record(abs_offset, abs_offset.saturating_add(len));
            batch_written.fetch_add(added, Ordering::Relaxed);
            // Persist resume state immediately after every chunk so pause/restart never
            // loses completed blocks.
            let _ = resume.save(&incomplete_path);
        }
    }

    if expected_size > 0 && !resume.missing_ranges().is_empty() {
        return Err(format!(
            "Xet download ended early for `{}` ({} of {} bytes written)",
            file.filename,
            resume.completed_bytes(),
            expected_size
        ));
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
async fn fetch_xet_read_token(
    token_url: &str,
    auth: Option<&str>,
) -> Result<XetTokenResponse, String> {
    let client = hub_http_client().map_err(|err| err.to_string())?;
    let mut req = client.get(token_url);
    if let Some(bearer) = auth {
        req = req.header(AUTHORIZATION, bearer);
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

/// Builds `HeaderMap` carrying user-agent and optional bearer token for `xet-client` refresh calls.
fn build_xet_auth_headers(auth: Option<&str>) -> HeaderMap {
    let mut headers = HeaderMap::new();
    if let Ok(ua) = HeaderValue::from_str(USER_AGENT) {
        headers.insert(USER_AGENT_HEADER, ua);
    }
    if let Some(bearer) = auth
        && let Ok(val) = HeaderValue::from_str(bearer)
    {
        headers.insert(AUTHORIZATION, val);
    }
    headers
}

/// Updates retry counters after a transient error and waits before retrying, returning `Err`
/// immediately if the job was stopped or retry limits are exhausted.
async fn wait_retry_backoff(
    store: &WeightStore,
    weight_id: &str,
    generation: u64,
    made_progress: bool,
    stalls_without_progress: &mut usize,
    total_attempts: &mut usize,
    err: String,
) -> Result<(), String> {
    if !store.is_job_active(weight_id, generation) {
        return Err("Download cancelled.".to_string());
    }
    *stalls_without_progress = if made_progress {
        0
    } else {
        *stalls_without_progress + 1
    };
    *total_attempts += 1;
    if *stalls_without_progress >= MAX_STALL_RETRIES || *total_attempts >= MAX_TOTAL_RESUME_ATTEMPTS
    {
        return Err(err);
    }
    let delay = Duration::from_secs((2 * (*stalls_without_progress).max(1)) as u64);
    tokio::time::sleep(delay).await;
    if !store.is_job_active(weight_id, generation) {
        return Err("Download cancelled.".to_string());
    }
    Ok(())
}

/// Resolves a Hugging Face Hub authentication token from an explicit `hf_home_override`, env vars
/// (`HF_TOKEN`, `HUGGING_FACE_HUB_TOKEN`, `HF_TOKEN_PATH`), or the saved `$HF_HOME/token` file.
pub(crate) fn resolve_auth_token(hf_home_override: Option<&Path>) -> Option<String> {
    if let Some(hf_home) = hf_home_override {
        return read_token_file(&hf_home.join("token"));
    }
    if env_non_empty("HF_HUB_DISABLE_IMPLICIT_TOKEN").is_some() {
        return None;
    }
    for var in ["HF_TOKEN", "HUGGING_FACE_HUB_TOKEN"] {
        if let Some(token) = env_non_empty(var) {
            return Some(token);
        }
    }
    if let Some(path) = env_non_empty("HF_TOKEN_PATH")
        && let Some(token) = read_token_file(Path::new(&path))
    {
        return Some(token);
    }
    read_token_file(&resolve_hf_home().join("token"))
}

/// Resolves an optional `Bearer <token>` header from [`resolve_auth_token`].
pub(crate) fn resolve_auth_header(hf_home_override: Option<&Path>) -> Option<String> {
    resolve_auth_token(hf_home_override).map(|trimmed| format!("Bearer {trimmed}"))
}

/// Reads a trimmed non-empty environment variable value.
fn env_non_empty(name: &str) -> Option<String> {
    let raw = std::env::var(name).ok()?;
    non_empty_trimmed(Some(&raw)).map(str::to_string)
}

/// Reads and trims a Hugging Face token file, returning `None` if unreadable or empty.
fn read_token_file(path: &Path) -> Option<String> {
    let raw = std::fs::read_to_string(path).ok()?;
    non_empty_trimmed(Some(&raw)).map(str::to_string)
}

/// Resolves the Hugging Face home directory (`HF_HOME`, `XDG_CACHE_HOME/huggingface`, or parent of
/// the resolved HF Hub cache directory).
fn resolve_hf_home() -> PathBuf {
    if let Some(path) = env_non_empty("HF_HOME") {
        return PathBuf::from(path);
    }
    if let Some(xdg) = env_non_empty("XDG_CACHE_HOME") {
        return PathBuf::from(xdg).join("huggingface");
    }
    hf_hub::resolve_cache_dir()
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from(".cache/huggingface"))
}

/// Extracts and normalizes `X-Linked-Etag` (preferred) or `ETag`, stripping `W/` and quotes.
fn extract_etag(headers: &HeaderMap) -> Option<String> {
    let raw = header_str(headers, "x-linked-etag").or_else(|| header_str(headers, "etag"))?;
    let normalized = raw.strip_prefix("W/").unwrap_or(raw).trim_matches('"');
    (!normalized.is_empty()).then(|| normalized.to_string())
}

/// Reads an ASCII header value by lowercase name.
fn header_str<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name).and_then(|v| v.to_str().ok())
}

/// Returns `true` when `location` is a relative URL path rather than a cross-host redirect.
fn is_relative_location(location: &str) -> bool {
    !location.starts_with("http://")
        && !location.starts_with("https://")
        && !location.starts_with("//")
}
