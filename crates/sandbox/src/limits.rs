//! Execution guardrails controlling wall-clock time, recursion depth, and captured output size.

use std::time::Duration;

use protocol::{SANDBOX_DEFAULT_TIMEOUT_MS, SANDBOX_MAX_TIMEOUT_MS, SANDBOX_MIN_TIMEOUT_MS};

/// Default maximum Python call-stack depth allowed inside the embedded sandbox.
const DEFAULT_MAX_RECURSION_DEPTH: usize = 200;

/// Default maximum total UTF-8 bytes captured across stdout and stderr (`32 KiB`).
const DEFAULT_MAX_OUTPUT_BYTES: usize = 32 * 1024;

/// Resource limits enforced on every embedded sandbox execution.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SandboxLimits {
    pub default_timeout_ms: u64,
    pub max_timeout_ms: u64,
    pub max_recursion_depth: usize,
    pub max_output_bytes: usize,
}

impl Default for SandboxLimits {
    /// Returns conservative execution limits (`5 s` default timeout, `15 s` max timeout, `200`
    /// recursion depth, `32 KiB` output cap).
    fn default() -> Self {
        Self {
            default_timeout_ms: SANDBOX_DEFAULT_TIMEOUT_MS,
            max_timeout_ms: SANDBOX_MAX_TIMEOUT_MS,
            max_recursion_depth: DEFAULT_MAX_RECURSION_DEPTH,
            max_output_bytes: DEFAULT_MAX_OUTPUT_BYTES,
        }
    }
}

impl SandboxLimits {
    /// Resolves the effective timeout duration for a request, clamping to configured bounds.
    pub(crate) fn effective_timeout(self, requested_ms: Option<u64>) -> Duration {
        let clamped_max = self
            .max_timeout_ms
            .clamp(SANDBOX_MIN_TIMEOUT_MS, SANDBOX_MAX_TIMEOUT_MS);
        let fallback = self
            .default_timeout_ms
            .clamp(SANDBOX_MIN_TIMEOUT_MS, clamped_max);
        let ms = requested_ms
            .unwrap_or(fallback)
            .clamp(SANDBOX_MIN_TIMEOUT_MS, clamped_max);
        Duration::from_millis(ms)
    }
}
