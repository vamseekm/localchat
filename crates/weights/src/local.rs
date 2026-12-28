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
const GGUF_HEADER_BYTES: usize = 24;
const MIN_GGUF_BYTES: u64 = 24;
const MAX_SPLIT_SHARDS: u32 = 64;
const MAX_GGUF_METADATA_KV: u64 = 4096;
const MAX_GGUF_METADATA_SCAN_BYTES: u64 = 4 * 1024 * 1024;
const MAX_GGUF_KEY_BYTES: u64 = 1024;
const MAX_GGUF_STRING_READ_BYTES: u64 = 4096;

/// Verified metadata for a local `.gguf` checkpoint (single file or complete split-shard set)
/// inspected outside the Hugging Face cache before persistence, with optional paired local Vision
/// (`mmproj`) projector metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InspectedLocalWeight {
    pub name: String,
    pub quantization: String,
    pub entry_path: String,
    pub files: Vec<String>,
    pub size_bytes: u64,
    pub mmproj_path: Option<String>,
    pub mmproj_size_bytes: Option<u64>,
}

/// Validates and inspects a user-supplied local `.gguf` path (single file or any shard of a split
/// set) plus an optional local Vision (`mmproj`) `.gguf` path, ensuring every referenced file is a
/// valid GGUF v2/v3 file outside `cache_dir`.
///
/// Canonicalizes parent directories while preserving leaf filenames so leaf symlinks keep `.gguf`
/// and split-shard naming intact for `llama.cpp`.
///
/// # Errors
/// Returns:
/// - [`WeightError::InvalidInput`] for invalid syntax, relative/`~user` paths, directories,
///   dangling symlinks, non-regular files, truncated/non-GGUF headers, unsupported GGUF versions,
///   auxiliary GGUFs linked as main weights, non-vision GGUFs linked as `mmproj_path`, or
///   incomplete/oversized split sets.
/// - [`WeightError::NotFound`] when the requested file or parent directory does not exist.
/// - [`WeightError::Conflict`] when a file (or its symlink target) resides inside `cache_dir`.
/// - [`WeightError::Internal`] on unexpected filesystem I/O failures.
pub(crate) fn inspect_local_weight(
    cache_dir: &Path,
    raw_path: &str,
    raw_mmproj_path: Option<&str>,
) -> Result<InspectedLocalWeight, WeightError> {
    // 1. Validate path syntax with shared garde rules and expand optional `~/` home shorthand.
    let clean_mmproj = raw_mmproj_path
        .map(str::trim)
        .filter(|path| !path.is_empty())
        .map(str::to_string);
    let request = LinkLocalWeightRequest {
        path: raw_path.to_string(),
        mmproj_path: clean_mmproj,
    };
    request
        .validate()
        .map_err(|err| WeightError::InvalidInput(err.to_string()))?;
    let unquoted = request
        .unquoted_path()
        .ok_or_else(|| WeightError::InvalidInput("Path must not be empty.".to_string()))?;
    let expanded = expand_local_path(unquoted)?;

    // 2. Canonicalize parent directory while preserving leaf filename for llama.cpp compatibility.
    let (canonical_parent, file_name) = resolve_local_leaf(&expanded)?;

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

    // 5. Inspect optional local Vision (`mmproj`) projector file when supplied.
    let (mmproj_path, mmproj_size_bytes) =
        if let Some(unquoted_mmproj) = request.unquoted_mmproj_path() {
            let mmproj_expanded = expand_local_path(unquoted_mmproj)?;
            let (mmproj_parent, mmproj_leaf) = resolve_local_leaf(&mmproj_expanded)?;
            let mmproj_full = mmproj_parent.join(&mmproj_leaf);
            if mmproj_full == entry_path {
                return Err(WeightError::InvalidInput(
                    "Vision file path must be different from the chat weights file.".to_string(),
                ));
            }
            let mmproj_size = validate_mmproj_gguf_file(&mmproj_full, canonical_cache.as_deref())?;
            let mmproj_str = mmproj_full
                .to_str()
                .ok_or_else(|| {
                    WeightError::InvalidInput(
                        "Resolved Vision file path must be valid UTF-8.".to_string(),
                    )
                })?
                .to_string();
            (Some(mmproj_str), Some(mmproj_size))
        } else {
            (None, None)
        };

    // 6. Derive clean display name and precision label from shard 1 and its parent folder.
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
        mmproj_path,
        mmproj_size_bytes,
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

/// Re-stats the optional linked local Vision (`mmproj`) file on disk, returning `Some(size_bytes)`
/// when present and readable or `None` when unset or missing.
pub(crate) fn live_local_mmproj_size(entry: &LinkedLocalWeight) -> Option<u64> {
    let path = entry.mmproj_path.as_deref()?;
    let meta = std::fs::metadata(path).ok()?;
    (meta.is_file() && meta.len() >= MIN_GGUF_BYTES).then_some(meta.len())
}

/// Resolves an expanded local file path into `(canonical_parent_dir, leaf_file_name)` while
/// preserving leaf symlinks so `.gguf` and split-shard names stay intact.
fn resolve_local_leaf(expanded: &Path) -> Result<(PathBuf, String), WeightError> {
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
    Ok((canonical_parent, file_name))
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
    let mut header = [0u8; 8];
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

/// Validates a local Vision (`mmproj`) `.gguf` candidate on disk: runs all standard GGUF v2/v3
/// file safety checks, then parses bounded GGUF metadata headers to confirm `clip` / vision
/// projector metadata and reject audio-only projectors or plain chat weight files.
fn validate_mmproj_gguf_file(
    path: &Path,
    canonical_cache: Option<&Path>,
) -> Result<u64, WeightError> {
    let size = validate_gguf_file(path, canonical_cache)?;
    let mut file = File::open(path).map_err(|err| match err.kind() {
        ErrorKind::PermissionDenied => {
            WeightError::InvalidInput("Permission denied opening Vision file.".to_string())
        }
        _ => WeightError::Internal(format!("Failed to open Vision file: {err}")),
    })?;
    let mut reader = std::io::BufReader::new(file.by_ref().take(MAX_GGUF_METADATA_SCAN_BYTES));
    let mut header = [0u8; GGUF_HEADER_BYTES];
    reader.read_exact(&mut header).map_err(|err| {
        WeightError::InvalidInput(format!(
            "Failed to read GGUF header from Vision file: {err}"
        ))
    })?;
    let kv_count = u64::from_le_bytes(header[16..24].try_into().unwrap_or([0; 8]));

    let mut is_clip_arch = false;
    let mut has_vision_key = false;
    let mut explicit_has_vision: Option<bool> = None;

    for _ in 0..kv_count.min(MAX_GGUF_METADATA_KV) {
        let Some(key) = read_gguf_key(&mut reader)? else {
            break;
        };
        let Some(value_type) = read_u32_le(&mut reader)? else {
            break;
        };
        if key == "general.architecture" && value_type == 8 {
            if let Some(arch) = read_gguf_string(&mut reader)?
                && arch.trim().eq_ignore_ascii_case("clip")
            {
                is_clip_arch = true;
            }
        } else if key == "clip.has_vision_encoder" && value_type == 7 {
            if let Some(flag) = read_gguf_bool(&mut reader)? {
                explicit_has_vision = Some(flag);
                if flag {
                    has_vision_key = true;
                }
            }
        } else {
            if key.starts_with("clip.vision.") {
                has_vision_key = true;
            }
            if !skip_gguf_value(&mut reader, value_type, 0)? {
                break;
            }
        }
        if explicit_has_vision == Some(false) {
            return Err(WeightError::InvalidInput(
                "Selected Vision file does not contain a vision encoder.".to_string(),
            ));
        }
    }

    if explicit_has_vision == Some(false) {
        return Err(WeightError::InvalidInput(
            "Selected Vision file does not contain a vision encoder.".to_string(),
        ));
    }
    if !is_clip_arch && !has_vision_key {
        return Err(WeightError::InvalidInput(
            "Selected Vision file is not a valid GGUF vision projector (missing clip/vision metadata)."
                .to_string(),
        ));
    }
    Ok(size)
}

/// Reads a bounded UTF-8 GGUF metadata key string, returning `Ok(None)` if the bounded scan window
/// hits EOF cleanly.
fn read_gguf_key(reader: &mut impl Read) -> Result<Option<String>, WeightError> {
    let Some(len) = read_u64_le(reader)? else {
        return Ok(None);
    };
    if len > MAX_GGUF_KEY_BYTES {
        return Err(WeightError::InvalidInput(
            "Vision GGUF metadata contains an oversized key.".to_string(),
        ));
    }
    let mut buf = vec![0u8; len as usize];
    if !read_exact_or_eof(reader, &mut buf)? {
        return Ok(None);
    }
    let key = String::from_utf8(buf).map_err(|_| {
        WeightError::InvalidInput("Vision GGUF metadata contains a non-UTF-8 key.".to_string())
    })?;
    Ok(Some(key))
}

/// Reads a bounded GGUF string value (skipping bytes beyond [`MAX_GGUF_STRING_READ_BYTES`]).
fn read_gguf_string(reader: &mut impl Read) -> Result<Option<String>, WeightError> {
    let Some(len) = read_u64_le(reader)? else {
        return Ok(None);
    };
    if len > MAX_GGUF_STRING_READ_BYTES {
        skip_exact(reader, len)?;
        return Ok(None);
    }
    let mut buf = vec![0u8; len as usize];
    if !read_exact_or_eof(reader, &mut buf)? {
        return Ok(None);
    }
    Ok(String::from_utf8(buf).ok())
}

/// Reads a single GGUF boolean byte.
fn read_gguf_bool(reader: &mut impl Read) -> Result<Option<bool>, WeightError> {
    let mut byte = [0u8; 1];
    if !read_exact_or_eof(reader, &mut byte)? {
        return Ok(None);
    }
    Ok(Some(byte[0] != 0))
}

/// Skips one GGUF metadata value of `value_type` within bounded recursion depth.
fn skip_gguf_value(
    reader: &mut impl Read,
    value_type: u32,
    depth: u8,
) -> Result<bool, WeightError> {
    if depth > 4 {
        return Ok(false);
    }
    if let Some(size) = gguf_scalar_byte_size(value_type) {
        return skip_exact(reader, size);
    }
    match value_type {
        8 => {
            let Some(len) = read_u64_le(reader)? else {
                return Ok(false);
            };
            skip_exact(reader, len)
        }
        9 => {
            let Some(elem_type) = read_u32_le(reader)? else {
                return Ok(false);
            };
            let Some(count) = read_u64_le(reader)? else {
                return Ok(false);
            };
            if let Some(fixed_size) = gguf_scalar_byte_size(elem_type) {
                let total = count.saturating_mul(fixed_size);
                return skip_exact(reader, total);
            }
            for _ in 0..count {
                if !skip_gguf_value(reader, elem_type, depth + 1)? {
                    return Ok(false);
                }
            }
            Ok(true)
        }
        _ => Ok(false),
    }
}

/// Returns the fixed byte width of scalar GGUF metadata value types, or `None` for strings/arrays.
fn gguf_scalar_byte_size(value_type: u32) -> Option<u64> {
    match value_type {
        0 | 1 | 7 => Some(1),
        2 | 3 => Some(2),
        4..=6 => Some(4),
        10..=12 => Some(8),
        _ => None,
    }
}

/// Reads a little-endian `u32`, returning `Ok(None)` when the bounded reader reaches EOF.
fn read_u32_le(reader: &mut impl Read) -> Result<Option<u32>, WeightError> {
    let mut buf = [0u8; 4];
    if !read_exact_or_eof(reader, &mut buf)? {
        return Ok(None);
    }
    Ok(Some(u32::from_le_bytes(buf)))
}

/// Reads a little-endian `u64`, returning `Ok(None)` when the bounded reader reaches EOF.
fn read_u64_le(reader: &mut impl Read) -> Result<Option<u64>, WeightError> {
    let mut buf = [0u8; 8];
    if !read_exact_or_eof(reader, &mut buf)? {
        return Ok(None);
    }
    Ok(Some(u64::from_le_bytes(buf)))
}

/// Reads exactly `buf.len()` bytes, returning `Ok(false)` on unexpected EOF inside the scan cap.
fn read_exact_or_eof(reader: &mut impl Read, buf: &mut [u8]) -> Result<bool, WeightError> {
    let mut offset = 0;
    while offset < buf.len() {
        match reader.read(&mut buf[offset..]) {
            Ok(0) => return Ok(false),
            Ok(n) => offset += n,
            Err(err) if err.kind() == ErrorKind::Interrupted => continue,
            Err(err) => {
                return Err(WeightError::InvalidInput(format!(
                    "Failed to read Vision GGUF metadata: {err}"
                )));
            }
        }
    }
    Ok(true)
}

/// Discards `count` bytes from `reader`, returning `Ok(false)` if EOF is reached early.
fn skip_exact(reader: &mut impl Read, mut count: u64) -> Result<bool, WeightError> {
    let mut sink = [0u8; 4096];
    while count > 0 {
        let to_read = usize::try_from(count.min(sink.len() as u64)).unwrap_or(sink.len());
        if !read_exact_or_eof(reader, &mut sink[..to_read])? {
            return Ok(false);
        }
        count -= to_read as u64;
    }
    Ok(true)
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
