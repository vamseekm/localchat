//! Pure-Rust Python sandbox implementation backed by `monty` with zero ambient host access.

use std::borrow::Cow;
use std::time::{Duration, Instant};

use garde::Validate;
use monty::{MontyRun, RunProgress};
use monty_types::{
    CompileOptions, ExcType, MontyException, MontyObject, OsPolicy, PrintWriter,
    PrintWriterCallback, ResourceLimits, ResourceTracker, SleepMode,
};
use protocol::{
    ATTACHMENT_SANDBOX_DIR, SandboxLanguage, SandboxRunRequest, SandboxRunResponse,
    SandboxRunStatus,
};

use crate::{
    error::SandboxError,
    interface::{BoxFuture, SandboxFile, SandboxRunner},
    limits::SandboxLimits,
    vfs::ReadOnlyAttachmentsFs,
};

/// Grace period added to the outer async timeout so `monty`'s internal wall-clock check reports
/// `TimeoutError` cleanly before the async guard intervenes.
const OUTER_TIMEOUT_GRACE: Duration = Duration::from_millis(250);

/// Maximum number of host OS-call suspensions allowed during one sandbox run (`1,024`).
const MAX_OS_CALLS: usize = 1_024;

/// Embedded pure-Rust Python sandbox executing scripts through `monty` with wall-clock, recursion,
/// sleep, and output caps.
#[derive(Debug, Clone, Default)]
pub struct MontySandbox {
    limits: SandboxLimits,
}

impl MontySandbox {
    /// Creates a [`MontySandbox`] with the default conservative [`SandboxLimits`].
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates a [`MontySandbox`] enforcing custom [`SandboxLimits`].
    pub fn with_limits(limits: SandboxLimits) -> Self {
        Self { limits }
    }
}

impl SandboxRunner for MontySandbox {
    /// Validates `request` via `garde`, runs the Python script on a blocking worker thread inside
    /// `monty` with deny-by-default host isolation, and returns captured output and status.
    ///
    /// # Errors
    /// Returns [`SandboxError::InvalidInput`] if `request` fails `garde` validation, or
    /// [`SandboxError::Internal`] if the blocking worker panics.
    fn run(
        &self,
        request: SandboxRunRequest,
        files: Vec<SandboxFile>,
    ) -> BoxFuture<'_, Result<SandboxRunResponse, SandboxError>> {
        let limits = self.limits;
        Box::pin(async move {
            // Enforce declarative garde constraints at the domain entry point.
            request
                .validate()
                .map_err(|report| SandboxError::InvalidInput(report.to_string()))?;

            let SandboxLanguage::Python = request.language;
            let timeout = limits.effective_timeout(request.timeout_ms);
            let started = Instant::now();

            // Run the pure-Rust VM on a blocking thread under a belt-and-suspenders outer timeout.
            let handle = tokio::task::spawn_blocking(move || {
                execute_python(request.code, files, timeout, limits)
            });

            match tokio::time::timeout(timeout + OUTER_TIMEOUT_GRACE, handle).await {
                Ok(Ok(response)) => Ok(response),
                Ok(Err(join_err)) => Err(SandboxError::Internal(format!(
                    "sandbox worker failed: {join_err}"
                ))),
                Err(_) => Ok(SandboxRunResponse {
                    status: SandboxRunStatus::TimedOut,
                    stdout: String::new(),
                    stderr: format!(
                        "TimeoutError: execution exceeded {} ms",
                        timeout.as_millis()
                    ),
                    result: None,
                    duration_ms: elapsed_millis(started),
                    truncated: false,
                }),
            }
        })
    }
}

/// Compiles and runs `code` inside `monty` with strict duration, recursion, sleep, and output
/// bounds plus optional read-only `/attachments` file access, translating Python exceptions into
/// structured [`SandboxRunResponse`] payloads.
fn execute_python(
    code: String,
    files: Vec<SandboxFile>,
    timeout: Duration,
    limits: SandboxLimits,
) -> SandboxRunResponse {
    let started = Instant::now();

    // Parse and compile the Python script before allocating a VM heap.
    let mut runner = match MontyRun::new(code, "main.py", Vec::new(), CompileOptions::default()) {
        Ok(runner) => runner.with_os_policy(OsPolicy {
            sleep: SleepMode::Zero,
            ..Default::default()
        }),
        Err(exc) => {
            return exception_response(exc, String::new(), String::new(), false, started, limits);
        }
    };

    // Enforce wall-clock execution duration and call-stack depth inside the VM.
    let resource_limits = ResourceLimits::default()
        .max_feed_duration(timeout)
        .max_turn_duration(timeout)
        .max_recursion_depth(limits.max_recursion_depth);
    let tracker = ResourceTracker::new(resource_limits);

    let vfs = ReadOnlyAttachmentsFs::new(files);
    let mut capture = BoundedOutput::new(limits.max_output_bytes);

    // Use direct execution when no files are mounted; step through OS calls when `/attachments`
    // files are present so read-only virtual files stay strictly isolated from the host.
    let outcome = if vfs.is_empty() {
        runner
            .run(Vec::new(), tracker, PrintWriter::Callback(&mut capture))
            .map_err(SandboxOutcomeError::Exception)
    } else {
        runner.set_cwd(ATTACHMENT_SANDBOX_DIR);
        execute_with_vfs(runner, tracker, &vfs, &mut capture)
    };

    let (stdout, stderr, mut truncated) = capture.into_parts();
    match outcome {
        Ok(value) => {
            let (result, result_truncated) = format_result(&value, limits.max_output_bytes);
            SandboxRunResponse {
                status: SandboxRunStatus::Completed,
                stdout,
                stderr,
                result,
                duration_ms: elapsed_millis(started),
                truncated: truncated || result_truncated,
            }
        }
        Err(SandboxOutcomeError::Limit(message)) => {
            let stderr =
                append_bounded_stderr(stderr, &message, limits.max_output_bytes, &mut truncated);
            SandboxRunResponse {
                status: SandboxRunStatus::LimitExceeded,
                stdout,
                stderr,
                result: None,
                duration_ms: elapsed_millis(started),
                truncated,
            }
        }
        Err(SandboxOutcomeError::Exception(exc)) => {
            exception_response(exc, stdout, stderr, truncated, started, limits)
        }
    }
}

enum SandboxOutcomeError {
    Exception(MontyException),
    Limit(String),
}

/// Steps `runner` across read-only [`ReadOnlyAttachmentsFs`] OS calls up to [`MAX_OS_CALLS`].
fn execute_with_vfs(
    runner: MontyRun,
    tracker: ResourceTracker,
    vfs: &ReadOnlyAttachmentsFs,
    capture: &mut BoundedOutput,
) -> Result<MontyObject, SandboxOutcomeError> {
    let mut progress = runner
        .start(Vec::new(), tracker, PrintWriter::Callback(capture))
        .map_err(SandboxOutcomeError::Exception)?;
    let mut os_calls = 0usize;

    loop {
        match progress {
            RunProgress::Complete(value) => return Ok(value),
            RunProgress::OsCall(os_call) => {
                os_calls += 1;
                if os_calls > MAX_OS_CALLS {
                    return Err(SandboxOutcomeError::Limit(
                        "RuntimeError: sandbox filesystem call limit exceeded".to_string(),
                    ));
                }
                progress = os_call
                    .resume_with(PrintWriter::Callback(capture), |call| vfs.handle(call))
                    .map_err(SandboxOutcomeError::Exception)?;
            }
            RunProgress::FunctionCall(_)
            | RunProgress::NameLookup(_)
            | RunProgress::ResolveFutures(_) => {
                return Err(SandboxOutcomeError::Exception(MontyException::new(
                    ExcType::RuntimeError,
                    Some("unsupported host suspension in sandbox".to_string()),
                )));
            }
        }
    }
}

/// Appends `message` to `stderr` within `max_bytes`, updating `truncated` if clipped.
fn append_bounded_stderr(
    mut stderr: String,
    message: &str,
    max_bytes: usize,
    truncated: &mut bool,
) -> String {
    if !stderr.is_empty() && !stderr.ends_with('\n') {
        stderr.push('\n');
    }
    let remaining = max_bytes.saturating_sub(stderr.len());
    let (slice, was_clipped) = clip_utf8(message, remaining);
    stderr.push_str(slice);
    *truncated |= was_clipped;
    stderr
}

/// Converts a Python [`MontyException`] into a [`SandboxRunResponse`] with classified status and
/// bounded traceback text in `stderr`.
fn exception_response(
    exc: MontyException,
    stdout: String,
    mut stderr: String,
    mut truncated: bool,
    started: Instant,
    limits: SandboxLimits,
) -> SandboxRunResponse {
    let status = match exc.exc_type() {
        ExcType::TimeoutError => SandboxRunStatus::TimedOut,
        ExcType::MemoryError | ExcType::RecursionError => SandboxRunStatus::LimitExceeded,
        _ => SandboxRunStatus::Failed,
    };

    let formatted = exc.to_string();
    if !stderr.is_empty() && !stderr.ends_with('\n') {
        stderr.push('\n');
    }
    let remaining = limits.max_output_bytes.saturating_sub(stderr.len());
    let (slice, was_clipped) = clip_utf8(&formatted, remaining);
    stderr.push_str(slice);
    truncated |= was_clipped;

    SandboxRunResponse {
        status,
        stdout,
        stderr,
        result: None,
        duration_ms: elapsed_millis(started),
        truncated,
    }
}

/// Formats a non-`None` [`MontyObject`] final expression value within `max_bytes`.
fn format_result(value: &MontyObject, max_bytes: usize) -> (Option<String>, bool) {
    if value.type_name() == "NoneType" {
        return (None, false);
    }
    let rendered = value.to_string();
    let (slice, clipped) = clip_utf8(&rendered, max_bytes);
    (Some(slice.to_string()), clipped)
}

/// Returns a valid UTF-8 prefix of `text` no longer than `max_bytes` along with a truncation flag.
fn clip_utf8(text: &str, max_bytes: usize) -> (&str, bool) {
    if text.len() <= max_bytes {
        return (text, false);
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    (&text[..end], true)
}

/// Returns elapsed milliseconds since `started`, saturating at `u64::MAX`.
fn elapsed_millis(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}

/// Bounded stdout/stderr collector implementing [`PrintWriterCallback`] that truncates cleanly
/// without aborting scripts that emit large print output.
struct BoundedOutput {
    stdout: String,
    stderr: String,
    used_bytes: usize,
    max_bytes: usize,
    truncated: bool,
}

impl BoundedOutput {
    /// Creates an empty collector capped at `max_bytes` combined UTF-8 bytes.
    fn new(max_bytes: usize) -> Self {
        Self {
            stdout: String::new(),
            stderr: String::new(),
            used_bytes: 0,
            max_bytes,
            truncated: false,
        }
    }

    /// Appends `text` to `target` without exceeding `self.max_bytes`.
    fn push_str(&mut self, to_stderr: bool, text: &str) {
        if self.used_bytes >= self.max_bytes {
            if !text.is_empty() {
                self.truncated = true;
            }
            return;
        }
        let remaining = self.max_bytes - self.used_bytes;
        let (slice, clipped) = clip_utf8(text, remaining);
        let target = if to_stderr {
            &mut self.stderr
        } else {
            &mut self.stdout
        };
        target.push_str(slice);
        self.used_bytes += slice.len();
        if clipped {
            self.truncated = true;
        }
    }

    /// Appends one UTF-8 character to `stdout` or `stderr` if within budget.
    fn push_char(&mut self, to_stderr: bool, ch: char) {
        let mut buf = [0u8; 4];
        let text = ch.encode_utf8(&mut buf);
        self.push_str(to_stderr, text);
    }

    /// Consumes the collector and returns `(stdout, stderr, truncated)`.
    fn into_parts(self) -> (String, String, bool) {
        (self.stdout, self.stderr, self.truncated)
    }
}

impl PrintWriterCallback for BoundedOutput {
    /// Captures one stdout fragment from `print(...)`.
    fn stdout_write(&mut self, output: Cow<'_, str>) -> Result<(), MontyException> {
        self.push_str(false, &output);
        Ok(())
    }

    /// Captures one stdout separator or newline from `print(...)`.
    fn stdout_push(&mut self, end: char) -> Result<(), MontyException> {
        self.push_char(false, end);
        Ok(())
    }

    /// Captures one stderr fragment from `print(..., file=sys.stderr)`.
    fn stderr_write(&mut self, output: Cow<'_, str>) -> Result<(), MontyException> {
        self.push_str(true, &output);
        Ok(())
    }

    /// Captures one stderr separator or newline from `print(..., file=sys.stderr)`.
    fn stderr_push(&mut self, end: char) -> Result<(), MontyException> {
        self.push_char(true, end);
        Ok(())
    }
}
