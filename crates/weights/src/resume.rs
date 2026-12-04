//! Byte-range resume state persisted alongside `.incomplete` blobs so large Xet downloads resume
//! after pause, transient network errors, or restarts without re-downloading completed chunks.

use std::ops::Range;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

const RESUME_SUFFIX: &str = ".resume";
const RESUME_TMP_SUFFIX: &str = ".resume.tmp";

/// Persisted sorted, disjoint `[start, end)` byte ranges already written to an `.incomplete` blob.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct ResumeMap {
    #[serde(default)]
    filename: String,
    file_size: u64,
    ranges: Vec<(u64, u64)>,
}

impl ResumeMap {
    /// Creates an empty [`ResumeMap`] for `filename` of `file_size` bytes.
    pub(crate) fn new(filename: String, file_size: u64) -> Self {
        Self {
            filename,
            file_size,
            ranges: Vec::new(),
        }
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

    /// Backfills `filename` when loading a legacy sidecar that omitted it.
    pub(crate) fn ensure_filename(&mut self, filename: &str) {
        if self.filename.is_empty() {
            self.filename = filename.to_string();
        }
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

/// Scans `blobs_dir` for valid `.incomplete` + `.incomplete.resume` pairs matching any filename in
/// `files`, returning `(completed_bytes, total_bytes)` when at least one resumable file is present.
pub(crate) fn resumable_progress_for_files(
    blobs_dir: &Path,
    files: &[String],
) -> Option<(u64, u64)> {
    let entries = std::fs::read_dir(blobs_dir).ok()?;
    let mut completed = 0u64;
    let mut total = 0u64;
    let mut matched = false;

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
        let Some(map) = ResumeMap::load_for_existing(&incomplete_path) else {
            continue;
        };
        if !map.filename.is_empty() && files.iter().any(|f| f == &map.filename) {
            matched = true;
            completed = completed.saturating_add(map.completed_bytes());
            total = total.saturating_add(map.file_size);
        }
    }

    matched.then_some((completed, total))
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
