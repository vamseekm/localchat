//! Lightweight GGUF header inspection for architecture-based inference routing.

use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;

const GGUF_MAGIC: &[u8; 4] = b"GGUF";
const MAX_KV_SCAN: u64 = 128;
const MAX_KEY_BYTES: u64 = 256;
const MAX_ARCH_BYTES: u64 = 128;
const MAX_STRING_ARRAY_SCAN: u64 = 1024;

const GGUF_TYPE_UINT8: u32 = 0;
const GGUF_TYPE_INT8: u32 = 1;
const GGUF_TYPE_UINT16: u32 = 2;
const GGUF_TYPE_INT16: u32 = 3;
const GGUF_TYPE_UINT32: u32 = 4;
const GGUF_TYPE_INT32: u32 = 5;
const GGUF_TYPE_FLOAT32: u32 = 6;
const GGUF_TYPE_BOOL: u32 = 7;
const GGUF_TYPE_STRING: u32 = 8;
const GGUF_TYPE_ARRAY: u32 = 9;
const GGUF_TYPE_UINT64: u32 = 10;
const GGUF_TYPE_INT64: u32 = 11;
const GGUF_TYPE_FLOAT64: u32 = 12;

/// Returns `true` when the GGUF file at `path` declares an architecture supported by `oxinfer`
/// that `llama-cpp-2` cannot load yet (`inkling2` or `inkling2_loop`).
pub(crate) fn requires_oxinfer_gguf(path: &Path) -> bool {
    matches!(
        read_gguf_architecture(path).as_deref(),
        Some("inkling2" | "inkling2_loop")
    )
}

/// Reads `general.architecture` from a local GGUF v2/v3 header, returning `None` for invalid,
/// truncated, or unreadable files so callers can fall back cleanly.
fn read_gguf_architecture(path: &Path) -> Option<String> {
    let file = File::open(path).ok()?;
    let mut reader = BufReader::new(file);

    let mut magic = [0u8; 4];
    reader.read_exact(&mut magic).ok()?;
    if &magic != GGUF_MAGIC {
        return None;
    }

    let version = read_u32(&mut reader)?;
    if version != 2 && version != 3 {
        return None;
    }
    let _tensor_count = read_u64(&mut reader)?;
    let kv_count = read_u64(&mut reader)?;

    // Scan leading KV metadata entries until `general.architecture` is found.
    for _ in 0..kv_count.min(MAX_KV_SCAN) {
        let key = read_bounded_string(&mut reader, MAX_KEY_BYTES)?;
        let value_type = read_u32(&mut reader)?;

        if key == "general.architecture" && value_type == GGUF_TYPE_STRING {
            return read_bounded_string(&mut reader, MAX_ARCH_BYTES);
        }

        skip_value(&mut reader, value_type)?;
    }
    None
}

/// Reads a little-endian `u32` from `reader`.
fn read_u32(reader: &mut impl Read) -> Option<u32> {
    let mut buf = [0u8; 4];
    reader.read_exact(&mut buf).ok()?;
    Some(u32::from_le_bytes(buf))
}

/// Reads a little-endian `u64` from `reader`.
fn read_u64(reader: &mut impl Read) -> Option<u64> {
    let mut buf = [0u8; 8];
    reader.read_exact(&mut buf).ok()?;
    Some(u64::from_le_bytes(buf))
}

/// Reads a length-prefixed UTF-8 GGUF string up to `max_bytes`.
fn read_bounded_string(reader: &mut impl Read, max_bytes: u64) -> Option<String> {
    let len = read_u64(reader)?;
    if len > max_bytes {
        return None;
    }
    let mut bytes = vec![0u8; len as usize];
    reader.read_exact(&mut bytes).ok()?;
    String::from_utf8(bytes).ok()
}

/// Returns the fixed byte width of a scalar GGUF metadata type, or `None` for variable-width types.
fn fixed_scalar_width(value_type: u32) -> Option<u64> {
    match value_type {
        GGUF_TYPE_UINT8 | GGUF_TYPE_INT8 | GGUF_TYPE_BOOL => Some(1),
        GGUF_TYPE_UINT16 | GGUF_TYPE_INT16 => Some(2),
        GGUF_TYPE_UINT32 | GGUF_TYPE_INT32 | GGUF_TYPE_FLOAT32 => Some(4),
        GGUF_TYPE_UINT64 | GGUF_TYPE_INT64 | GGUF_TYPE_FLOAT64 => Some(8),
        _ => None,
    }
}

/// Seeks past one GGUF metadata value of `value_type` without allocating large payloads.
fn skip_value<R: Read + Seek>(reader: &mut R, value_type: u32) -> Option<()> {
    if let Some(width) = fixed_scalar_width(value_type) {
        skip_bytes(reader, width)?;
        return Some(());
    }

    match value_type {
        GGUF_TYPE_STRING => {
            let len = read_u64(reader)?;
            skip_bytes(reader, len)
        }
        GGUF_TYPE_ARRAY => {
            let elem_type = read_u32(reader)?;
            let count = read_u64(reader)?;
            if let Some(width) = fixed_scalar_width(elem_type) {
                let total = count.checked_mul(width)?;
                return skip_bytes(reader, total);
            }
            if elem_type == GGUF_TYPE_STRING && count <= MAX_STRING_ARRAY_SCAN {
                for _ in 0..count {
                    let len = read_u64(reader)?;
                    skip_bytes(reader, len)?;
                }
                return Some(());
            }
            None
        }
        _ => None,
    }
}

/// Advances `reader` by `count` bytes, rejecting offsets that exceed `i64::MAX`.
fn skip_bytes<R: Seek>(reader: &mut R, count: u64) -> Option<()> {
    let offset = i64::try_from(count).ok()?;
    reader.seek(SeekFrom::Current(offset)).ok()?;
    Some(())
}
