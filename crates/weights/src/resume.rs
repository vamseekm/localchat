//! Byte-range resume state persisted alongside `.incomplete` blobs so large Xet downloads resume
//! after pause, transient network errors, or restarts without re-downloading completed chunks.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

const RESUME_SUFFIX: &str = ".resume";
const RESUME_TMP_SUFFIX: &str = ".resume.tmp";

/// Optional variant-level metadata persisted inside `.incomplete.resume` so interrupted custom
/// single-file and multi-shard downloads can be rediscovered with identical IDs after restart.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(crate) struct ResumeVariantMeta {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) files: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) display_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) quantization: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) total_size_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) license: Option<String>,
}

/// Persisted sorted, disjoint `[start, end)` byte ranges already written to an `.incomplete` blob.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct ResumeMap {
    #[serde(default)]
    filename: String,
    file_size: u64,
    ranges: Vec<(u64, u64)>,
    #[serde(flatten, default)]
    meta: ResumeVariantMeta,
}

impl ResumeMap {
    /// Creates an empty [`ResumeMap`] for `filename` of `file_size` bytes with `meta`.
    pub(crate) fn new(filename: String, file_size: u64, meta: ResumeVariantMeta) -> Self {
        Self {
            filename,
            file_size,
            ranges: Vec::new(),
            meta,
        }
    }

    /// Returns the repository-relative filename associated with this `.incomplete` blob.
    pub(crate) fn filename(&self) -> &str {
        &self.filename
    }

    /// Returns the expected full byte length of this single blob file.
    pub(crate) fn file_size(&self) -> u64 {
        self.file_size
    }

    /// Returns optional variant-level metadata persisted for startup rediscovery.
    pub(crate) fn meta(&self) -> &ResumeVariantMeta {
        &self.meta
    }

    /// Loads and validates a saved [`ResumeMap`] for `incomplete_path` using its current on-disk
    /// size, returning `None` if the blob or matching `.resume` sidecar is missing or invalid.
    pub(crate) fn load_for_existing(incomplete_path: &Path) -> Option<Self> {
        let meta = std::fs::metadata(incomplete_path).ok()?;
        meta.is_file()
            .then(|| Self::load_if_valid(incomplete_path, meta.len()))?
    }

    /// Loads and validates a saved [`ResumeMap`] for `incomplete_path` when the `.incomplete` blob
    /// exists with exact `expected_size` bytes and its `.resume` sidecar matches `expected_size`.
    pub(crate) fn load_if_valid(incomplete_path: &Path, expected_size: u64) -> Option<Self> {
        if expected_size == 0 {
            return None;
        }
        let meta = std::fs::metadata(incomplete_path).ok()?;
        if !meta.is_file() || meta.len() != expected_size {
            return None;
        }
        let raw = std::fs::read_to_string(resume_path_for(incomplete_path)).ok()?;
        let mut parsed: Self = serde_json::from_str(&raw).ok()?;
        if parsed.file_size != expected_size {
            return None;
        }
        parsed.normalize();
        Some(parsed)
    }

    /// Backfills `filename` and variant metadata when loading a legacy or partial sidecar,
    /// returning `true` when any field changed so callers can persist the upgraded sidecar.
    pub(crate) fn ensure_metadata(&mut self, filename: &str, meta: &ResumeVariantMeta) -> bool {
        let mut changed = false;
        if self.filename.is_empty() && !filename.is_empty() {
            self.filename = filename.to_string();
            changed = true;
        }
        if self.meta.files.is_empty() && !meta.files.is_empty() {
            self.meta.files = meta.files.clone();
            changed = true;
        }
        if self.meta.display_name.is_none() && meta.display_name.is_some() {
            self.meta.display_name = meta.display_name.clone();
            changed = true;
        }
        if self.meta.quantization.is_none() && meta.quantization.is_some() {
            self.meta.quantization = meta.quantization.clone();
            changed = true;
        }
        if self.meta.total_size_bytes.is_none() && meta.total_size_bytes.is_some() {
            self.meta.total_size_bytes = meta.total_size_bytes;
            changed = true;
        }
        if self.meta.license.is_none() && meta.license.is_some() {
            self.meta.license = meta.license.clone();
            changed = true;
        }
        changed
    }

    /// Records the written byte interval `[start, end)`, merges overlapping or adjacent intervals,
    /// and returns the exact count of newly covered bytes.
    pub(crate) fn record(&mut self, start: u64, end: u64) -> u64 {
        let clamped_start = start.min(self.file_size);
        let clamped_end = end.min(self.file_size);
        if clamped_start >= clamped_end {
            return 0;
        }
        let before = self.completed_bytes();
        self.ranges.push((clamped_start, clamped_end));
        self.normalize();
        self.completed_bytes().saturating_sub(before)
    }

    /// Returns the total number of unique completed bytes recorded so far.
    pub(crate) fn completed_bytes(&self) -> u64 {
        self.ranges
            .iter()
            .fold(0u64, |acc, &(start, end)| acc.saturating_add(end - start))
    }

    /// Returns the sorted list of missing byte ranges within `0..file_size`.
    pub(crate) fn missing_ranges(&self) -> Vec<Range<u64>> {
        let mut missing = Vec::new();
        let mut cursor = 0u64;
        for &(start, end) in &self.ranges {
            if start > cursor {
                missing.push(cursor..start);
            }
            cursor = cursor.max(end);
        }
        if cursor < self.file_size {
            missing.push(cursor..self.file_size);
        }
        missing
    }

    /// Atomically persists this resume map alongside `incomplete_path` via a temp file + rename.
    pub(crate) fn save(&self, incomplete_path: &Path) -> std::io::Result<()> {
        let target = resume_path_for(incomplete_path);
        let tmp = append_suffix(incomplete_path, RESUME_TMP_SUFFIX);
        let payload = serde_json::to_vec(self).map_err(std::io::Error::other)?;
        std::fs::write(&tmp, payload)?;
        std::fs::rename(&tmp, &target)
    }

    /// Clamps, sorts, and coalesces overlapping or adjacent intervals in-place.
    fn normalize(&mut self) {
        self.ranges.retain_mut(|(start, end)| {
            *start = (*start).min(self.file_size);
            *end = (*end).min(self.file_size);
            *start < *end
        });
        self.ranges.sort_unstable();
        let mut merged: Vec<(u64, u64)> = Vec::with_capacity(self.ranges.len());
        for (start, end) in self.ranges.drain(..) {
            if let Some(last) = merged.last_mut()
                && start <= last.1
            {
                last.1 = last.1.max(end);
            } else {
                merged.push((start, end));
            }
        }
        self.ranges = merged;
    }
}

/// Scans `blobs_dir` for all valid `.incomplete` + `.incomplete.resume` pairs, returning each
/// `(incomplete_path, ResumeMap)` pair.
fn scan_resumable_blobs(blobs_dir: &Path) -> Vec<(PathBuf, ResumeMap)> {
    let Ok(entries) = std::fs::read_dir(blobs_dir) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for path in entries.flatten().map(|e| e.path()) {
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let Some(incomplete_name) = name.strip_suffix(RESUME_SUFFIX) else {
            continue;
        };
        if !incomplete_name.ends_with(".incomplete") {
            continue;
        }
        let incomplete_path = path.with_file_name(incomplete_name);
        if let Some(map) = ResumeMap::load_for_existing(&incomplete_path) {
            found.push((incomplete_path, map));
        }
    }
    found
}

/// Lists all valid [`ResumeMap`] records in `blobs_dir` for startup discovery.
pub(crate) fn list_resumable_maps(blobs_dir: &Path) -> Vec<ResumeMap> {
    scan_resumable_blobs(blobs_dir)
        .into_iter()
        .map(|(_, map)| map)
        .collect()
}

/// Scans `blobs_dir` for valid `.incomplete` + `.incomplete.resume` pairs matching any filename in
/// `files`, returning `(completed_bytes, total_bytes, matched_filenames)` when at least one
/// resumable file is present (deduplicating repeated filenames by keeping the highest progress).
pub(crate) fn resumable_progress_for_files(
    blobs_dir: &Path,
    files: &[String],
) -> Option<(u64, u64, HashSet<String>)> {
    let mut per_file: HashMap<String, (u64, u64)> = HashMap::new();
    for (_, map) in scan_resumable_blobs(blobs_dir) {
        if !map.filename.is_empty() && files.iter().any(|f| f == &map.filename) {
            let done = map.completed_bytes();
            let size = map.file_size;
            per_file
                .entry(map.filename)
                .and_modify(|prev| {
                    if done > prev.0 || (done == prev.0 && size > prev.1) {
                        *prev = (done, size);
                    }
                })
                .or_insert((done, size));
        }
    }

    if per_file.is_empty() {
        return None;
    }

    let mut completed = 0u64;
    let mut total = 0u64;
    let mut matched = HashSet::with_capacity(per_file.len());
    for (filename, (done, size)) in per_file {
        matched.insert(filename);
        completed = completed.saturating_add(done);
        total = total.saturating_add(size);
    }
    Some((completed, total, matched))
}

/// Removes `.incomplete` blobs and `.resume` sidecars inside `blobs_dir` belonging to `files`
/// without disturbing sibling downloads in the same repository.
pub(crate) fn remove_resumable_for_files(blobs_dir: &Path, files: &[String]) {
    for (incomplete_path, map) in scan_resumable_blobs(blobs_dir) {
        let matches_file = !map.filename.is_empty() && files.iter().any(|f| f == &map.filename);
        let matches_group =
            !map.meta.files.is_empty() && map.meta.files.iter().any(|f| files.contains(f));
        if matches_file || matches_group {
            remove_sidecar(&incomplete_path);
            let _ = std::fs::remove_file(&incomplete_path);
        }
    }
}

/// Removes bare unresumable `.incomplete` files, stale `.resume.tmp` files, and legacy unnamed
/// `.incomplete` + `.resume` pairs inside `blobs_dir` while preserving named resumable downloads
/// belonging to other variants.
pub(crate) fn cleanup_unmatched_incomplete(blobs_dir: &Path) {
    let Ok(entries) = std::fs::read_dir(blobs_dir) else {
        return;
    };
    for path in entries.flatten().map(|e| e.path()) {
        let Some(name) = path.is_file().then(|| path.file_name()?.to_str()).flatten() else {
            continue;
        };
        if name.ends_with(RESUME_TMP_SUFFIX) && name.contains(".incomplete") {
            let _ = std::fs::remove_file(&path);
            continue;
        }
        let incomplete_path = if let Some(incomplete_name) = name.strip_suffix(RESUME_SUFFIX)
            && incomplete_name.ends_with(".incomplete")
        {
            path.with_file_name(incomplete_name)
        } else if name.ends_with(".incomplete") {
            path
        } else {
            continue;
        };
        let keep = ResumeMap::load_for_existing(&incomplete_path)
            .is_some_and(|map| !map.filename.is_empty());
        if !keep {
            remove_sidecar(&incomplete_path);
            let _ = std::fs::remove_file(&incomplete_path);
        }
    }
}

/// Appends `suffix` to `path` without altering existing file extensions.
fn append_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(suffix);
    PathBuf::from(os)
}

/// Returns the `.incomplete.resume` sidecar path for `incomplete_path`.
pub(crate) fn resume_path_for(incomplete_path: &Path) -> PathBuf {
    append_suffix(incomplete_path, RESUME_SUFFIX)
}

/// Removes the `.resume` and `.resume.tmp` sidecar files for `incomplete_path`, ignoring errors.
pub(crate) fn remove_sidecar(incomplete_path: &Path) {
    let _ = std::fs::remove_file(resume_path_for(incomplete_path));
    let _ = std::fs::remove_file(append_suffix(incomplete_path, RESUME_TMP_SUFFIX));
}

/// Returns `true` when `incomplete_path` has a valid matching `.resume` sidecar on disk.
pub(crate) fn has_valid_resume_sidecar(incomplete_path: &Path) -> bool {
    ResumeMap::load_for_existing(incomplete_path).is_some()
}
