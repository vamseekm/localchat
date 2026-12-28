//! Safe filesystem inspection and live presence checks for externally linked local `.gguf` files
//! stored outside the Hugging Face Hub cache.

use std::fs::File;
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};

use garde::Validate;
use protocol::{LinkLocalWeightRequest, LinkedLocalWeight};

use crate::{
    error::WeightError,
    hub::{classify_auxiliary_gguf, clean_display_name, extract_quantization, parse_split_shard},
};

const GGUF_MAGIC: &[u8; 4] = b"GGUF";
const GGUF_HEADER_BYTES: usize = 8;
const MIN_GGUF_BYTES: u64 = 24;
const MAX_SPLIT_SHARDS: u32 = 64;

/// Verified metadata for a local `.gguf` checkpoint (single file or complete split-shard set)
/// inspected outside the Hugging Face cache before persistence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InspectedLocalWeight {
    pub name: String,
    pub quantization: String,
    pub entry_path: String,
    pub files: Vec<String>,
    pub size_bytes: u64,
}

/// Validates and inspects a user-supplied local `.gguf` path (single file or any shard of a split
/// set), ensuring every referenced file is a valid GGUF v2/v3 chat checkpoint outside `cache_dir`.
///
/// Canonicalizes the parent directory while preserving the leaf filename so leaf symlinks keep
/// `.gguf` and split-shard naming intact for `llama.cpp`.
///
/// # Errors
/// Returns:
/// - [`WeightError::InvalidInput`] for invalid syntax, relative/`~user` paths, directories,
///   dangling symlinks, non-regular files, truncated/non-GGUF headers, unsupported GGUF versions,
///   auxiliary GGUFs (`mmproj`, `imatrix`, `lora`, `draft`), or incomplete/oversized split sets.
/// - [`WeightError::NotFound`] when the requested file or parent directory does not exist.
/// - [`WeightError::Conflict`] when the file (or its symlink target) resides inside `cache_dir`.
/// - [`WeightError::Internal`] on unexpected filesystem I/O failures.
pub(crate) fn inspect_local_weight(
    cache_dir: &Path,
    raw_path: &str,
) -> Result<InspectedLocalWeight, WeightError> {
    // 1. Validate path syntax with shared garde rules and expand optional `~/` home shorthand.
    let request = LinkLocalWeightRequest {
        path: raw_path.to_string(),
    };
    request
        .validate()
        .map_err(|err| WeightError::InvalidInput(err.to_string()))?;
    let unquoted = request
        .unquoted_path()
        .ok_or_else(|| WeightError::InvalidInput("Path must not be empty.".to_string()))?;
    let expanded = expand_local_path(unquoted)?;

    // 2. Canonicalize parent directory while preserving leaf filename for llama.cpp compatibility.
    let file_name = expanded
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty() && *name != "." && *name != "..")
        .ok_or_else(|| {
            WeightError::InvalidInput(
                "Path must point to a valid UTF-8 .gguf filename.".to_string(),
            )
        })?
        .to_string();
    let parent = expanded
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| {
            WeightError::InvalidInput("Path must include a parent directory.".to_string())
        })?;
    let canonical_parent = std::fs::canonicalize(parent).map_err(|err| match err.kind() {
        ErrorKind::NotFound => WeightError::NotFound("File not found at that path.".to_string()),
        ErrorKind::PermissionDenied => {
            WeightError::InvalidInput("Permission denied reading that directory.".to_string())
        }
        _ => WeightError::Internal(format!("Failed to inspect parent directory: {err}")),
    })?;
    if canonical_parent.to_str().is_none() {
        return Err(WeightError::InvalidInput(
            "Directory path must be valid UTF-8.".to_string(),
        ));
    }

    // 3. Validate the selected file (regular file, outside HF cache, GGUF v2/v3 header, not auxiliary).
    let canonical_cache = std::fs::canonicalize(cache_dir).ok();
    let initial_entry_path = canonical_parent.join(&file_name);
    let initial_size = validate_gguf_file(&initial_entry_path, canonical_cache.as_deref())?;
    if let Some(role) = classify_auxiliary_gguf(&file_name) {
        return Err(WeightError::InvalidInput(format!(
            "Auxiliary GGUF files ({role:?}) cannot be linked as chat weights."
        )));
    }

    // 4. Discover and validate all sibling shards when the file is part of a split GGUF set.
    let (entry_path, files, size_bytes) = if let Some((prefix, _index, total)) =
        parse_split_shard(&file_name)
    {
        if total > MAX_SPLIT_SHARDS {
            return Err(WeightError::InvalidInput(format!(
                "Split GGUF declares {total} shards (maximum supported is {MAX_SPLIT_SHARDS})."
            )));
        }
        let ext = &file_name[file_name.len() - 5..];
        let mut shard_files = Vec::with_capacity(total as usize);
        let mut total_size = 0u64;
        for shard_idx in 1..=total {
            let shard_name = format!("{prefix}-{shard_idx:05}-of-{total:05}{ext}");
            let shard_path = canonical_parent.join(&shard_name);
            let shard_size = validate_gguf_file(&shard_path, canonical_cache.as_deref()).map_err(
                |err| match err {
                    WeightError::NotFound(_) => WeightError::InvalidInput(format!(
                        "Incomplete split GGUF: missing shard {shard_idx} of {total} (`{shard_name}`)."
                    )),
                    other => other,
                },
            )?;
            total_size = total_size.saturating_add(shard_size);
            shard_files.push(shard_name);
        }
        let first_path = canonical_parent.join(&shard_files[0]);
        (first_path, shard_files, total_size)
    } else {
        (initial_entry_path, vec![file_name], initial_size)
    };

    // 5. Derive clean display name and precision label from shard 1 and its parent folder.
    let entry_path_str = entry_path
        .to_str()
        .ok_or_else(|| {
            WeightError::InvalidInput("Resolved file path must be valid UTF-8.".to_string())
        })?
        .to_string();
    let parent_name = canonical_parent.file_name().and_then(|s| s.to_str());
    let quant_hint = match parent_name {
        Some(dir) if !dir.is_empty() => format!("{dir}/{}", files[0]),
        _ => files[0].clone(),
    };
    let quantization = extract_quantization(&quant_hint);
    let name = derive_local_display_name(&files[0], &quantization, parent_name);

    Ok(InspectedLocalWeight {
        name,
        quantization,
        entry_path: entry_path_str,
        files,
        size_bytes,
    })
}

/// Re-stats all files of a linked local weight live on disk, returning their summed byte size when
/// every shard exists as a readable regular GGUF-sized file or `None` when any shard is missing.
pub(crate) fn live_local_size(entry: &LinkedLocalWeight) -> Option<u64> {
    if entry.files.is_empty() {
        return None;
    }
    let parent = Path::new(&entry.entry_path).parent()?;
    entry.files.iter().try_fold(0u64, |total, file| {
        let meta = std::fs::metadata(parent.join(file)).ok()?;
        (meta.is_file() && meta.len() >= MIN_GGUF_BYTES).then(|| total.saturating_add(meta.len()))
    })
}

/// Expands a validated unquoted local path, resolving leading `~/` via [`dirs::home_dir`] and
/// requiring an absolute path otherwise.
///
/// # Errors
/// Returns [`WeightError::InvalidInput`] if the home directory cannot be resolved or the resulting
/// path is not absolute.
fn expand_local_path(path: &str) -> Result<PathBuf, WeightError> {
    if let Some(rest) = path.strip_prefix("~/").or_else(|| path.strip_prefix("~\\")) {
        let home = dirs::home_dir().ok_or_else(|| {
            WeightError::InvalidInput(
                "Could not determine home directory to expand ~/.".to_string(),
            )
        })?;
        return Ok(home.join(rest));
    }
    let expanded = PathBuf::from(path);
    if !expanded.is_absolute() {
        return Err(WeightError::InvalidInput(
            "Path must be an absolute path or start with ~/.".to_string(),
        ));
    }
    Ok(expanded)
}

/// Validates a single local `.gguf` candidate file on disk: checks symlink target existence,
/// regular-file type, exclusion from `canonical_cache`, minimum size, and GGUF v2/v3 header.
///
/// # Errors
/// Returns [`WeightError::NotFound`], [`WeightError::Conflict`], [`WeightError::InvalidInput`], or
/// [`WeightError::Internal`] when any check fails.
fn validate_gguf_file(path: &Path, canonical_cache: Option<&Path>) -> Result<u64, WeightError> {
    // Distinguish dangling symlinks from missing files before following links.
    let link_meta = std::fs::symlink_metadata(path).map_err(|err| match err.kind() {
        ErrorKind::NotFound => WeightError::NotFound("File not found at that path.".to_string()),
        ErrorKind::PermissionDenied => {
            WeightError::InvalidInput("Permission denied reading that file.".to_string())
        }
        _ => WeightError::Internal(format!("Failed to inspect file: {err}")),
    })?;
    let resolved = std::fs::canonicalize(path).map_err(|err| match err.kind() {
        ErrorKind::NotFound if link_meta.file_type().is_symlink() => {
            WeightError::InvalidInput("Symlink target does not exist.".to_string())
        }
        ErrorKind::NotFound => WeightError::NotFound("File not found at that path.".to_string()),
        ErrorKind::PermissionDenied => {
            WeightError::InvalidInput("Permission denied reading that file.".to_string())
        }
        _ => WeightError::Internal(format!("Failed to resolve file path: {err}")),
    })?;

    // Reject directories and special files (FIFOs, sockets, device nodes).
    let meta = std::fs::metadata(&resolved).map_err(|err| match err.kind() {
        ErrorKind::PermissionDenied => {
            WeightError::InvalidInput("Permission denied reading that file.".to_string())
        }
        _ => WeightError::Internal(format!("Failed to read file metadata: {err}")),
    })?;
    if meta.is_dir() {
        return Err(WeightError::InvalidInput(
            "Path points to a directory, not a .gguf file.".to_string(),
        ));
    }
    if !meta.is_file() {
        return Err(WeightError::InvalidInput(
            "Path must point to a regular .gguf file.".to_string(),
        ));
    }

    // Refuse files inside (or symlinking into) the managed Hugging Face cache directory.
    if let Some(cache_root) = canonical_cache
        && (path.starts_with(cache_root) || resolved.starts_with(cache_root))
    {
        return Err(WeightError::Conflict(
            "This file is already inside the Hugging Face cache. Use the Weights list directly."
                .to_string(),
        ));
    }

    // Verify minimum GGUF header length, magic bytes, and supported format version (v2 or v3).
    if meta.len() < MIN_GGUF_BYTES {
        return Err(WeightError::InvalidInput(
            "File is too small to be a valid GGUF checkpoint.".to_string(),
        ));
    }
    let mut header = [0u8; GGUF_HEADER_BYTES];
    let mut file = File::open(&resolved).map_err(|err| match err.kind() {
        ErrorKind::PermissionDenied => {
            WeightError::InvalidInput("Permission denied opening that file.".to_string())
        }
        _ => WeightError::Internal(format!("Failed to open file: {err}")),
    })?;
    file.read_exact(&mut header).map_err(|err| {
        WeightError::InvalidInput(format!("Failed to read GGUF header from file: {err}"))
    })?;
    if &header[0..4] != GGUF_MAGIC {
        return Err(WeightError::InvalidInput(
            "File is not a valid GGUF checkpoint (missing GGUF magic header).".to_string(),
        ));
    }
    let version = u32::from_le_bytes([header[4], header[5], header[6], header[7]]);
    if version != 2 && version != 3 {
        return Err(WeightError::InvalidInput(format!(
            "Unsupported GGUF version {version} (expected v2 or v3)."
        )));
    }
    Ok(meta.len())
}

/// Derives a readable model display name from a local GGUF filename by stripping split-shard and
/// trailing quantization markers, falling back to `parent_name` when the filename only encodes a
/// precision code (such as `UD-Q4_K_XL.gguf`).
fn derive_local_display_name(
    file_name: &str,
    quantization: &str,
    parent_name: Option<&str>,
) -> String {
    let base_stem = parse_split_shard(file_name)
        .map(|(prefix, _, _)| prefix)
        .unwrap_or_else(|| {
            let split_at = file_name.len().saturating_sub(5);
            if file_name.len() > 5
                && file_name.is_char_boundary(split_at)
                && file_name[split_at..].eq_ignore_ascii_case(".gguf")
            {
                file_name[..split_at].to_string()
            } else {
                file_name.to_string()
            }
        });

    let without_quant = strip_trailing_quantization(&base_stem, quantization);
    let cleaned = clean_display_name(without_quant);
    if !cleaned.is_empty() {
        return cleaned;
    }
    if let Some(dir) = parent_name {
        let from_parent = clean_display_name(dir);
        if !from_parent.is_empty() {
            return from_parent;
        }
    }
    "Local GGUF".to_string()
}

/// Strips a trailing `quantization` token (plus its preceding separator `-`, `_`, `.`, or space)
/// case-insensitively from `stem`.
fn strip_trailing_quantization<'a>(stem: &'a str, quantization: &str) -> &'a str {
    let trimmed = stem.trim_end_matches(['-', '_', '.', ' ']);
    if quantization.is_empty() || quantization.eq_ignore_ascii_case("GGUF") {
        return trimmed;
    }
    if trimmed.eq_ignore_ascii_case(quantization) {
        return "";
    }
    if trimmed.len() > quantization.len() {
        let split_at = trimmed.len() - quantization.len();
        if trimmed.is_char_boundary(split_at)
            && trimmed[split_at..].eq_ignore_ascii_case(quantization)
        {
            let before = &trimmed[..split_at];
            if before.ends_with(['-', '_', '.', ' ']) {
                return before.trim_end_matches(['-', '_', '.', ' ']);
            }
        }
    }
    trimmed
}
