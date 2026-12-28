//! Isolated stdio child process runner for one local MCP server.
//!
//! Enforces direct command execution (never a shell), cleared environment with minimal safe base
//! variables plus explicit configured entries, validated working directory or isolated scratch
//! folder, 4 MiB stdout frame cap, 16 KiB stderr ring buffer, `-32601` replies to unexpected
//! server-to-client requests, and Unix process-group (`killpg`) teardown.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{
    Arc, Mutex as StdMutex,
    atomic::{AtomicBool, AtomicU64, Ordering},
};
use std::time::Duration;

use protocol::McpToolInfo;
use serde::Serialize;
use serde_json::{Map, Value, json};
use tokio::{
    io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, Command},
    sync::{Mutex as AsyncMutex, Notify, oneshot},
    task::JoinHandle,
    time,
};

use crate::mcp::{
    manager::McpServerConfig,
    protocol::{
        IncomingRpc, InitializeResult, MAX_DISCOVERED_TOOLS_PER_SERVER, MAX_TOOLS_LIST_PAGES,
        MCP_PROTOCOL_VERSION, RpcErrorObject, RpcErrorReply, RpcNotification, RpcRequest,
        ToolCallResult, ToolsListResult, is_supported_protocol_version, normalize_parameters_json,
        normalize_tool_description, parse_incoming_line, redact_secrets,
    },
};

/// Hard cap on a single newline-delimited JSON-RPC stdout frame (`4 MiB`).
const MAX_STDOUT_FRAME_BYTES: usize = 4 * 1024 * 1024;

/// Bounded ring capacity for captured stderr diagnostics (`16 KiB`).
const STDERR_RING_CAPACITY: usize = 16 * 1024;

/// Grace period after closing child stdin before escalating to `SIGTERM` (`2 s`).
const STOP_STDIN_EOF_WAIT: Duration = Duration::from_secs(2);

/// Grace period after `SIGTERM` before escalating to `SIGKILL` (`1 s`).
const STOP_SIGTERM_WAIT: Duration = Duration::from_secs(1);

/// Minimal safe base environment variables inherited from the parent process on Unix.
#[cfg(unix)]
const SAFE_BASE_ENV_KEYS: &[&str] = &[
    "PATH", "HOME", "USER", "LOGNAME", "LANG", "LC_ALL", "TMPDIR",
];

/// Minimal safe base environment variables inherited from the parent process on Windows.
#[cfg(windows)]
const SAFE_BASE_ENV_KEYS: &[&str] = &[
    "PATH",
    "SYSTEMROOT",
    "COMSPEC",
    "TEMP",
    "TMP",
    "USERPROFILE",
    "APPDATA",
    "LOCALAPPDATA",
    "PATHEXT",
];

/// Transport-level failure returned by [`McpProcess::call_tool`].
#[derive(Debug)]
pub(crate) enum CallTransportError {
    /// Per-call wall-clock timeout elapsed while waiting for the server.
    TimedOut,
    /// Server exited unexpectedly, closed stdio, or violated framing (eligible for 1 restart).
    Crashed(String),
    /// Live server returned a JSON-RPC error or malformed `tools/call` payload.
    Protocol(String),
}

/// Bounded trailing byte buffer keeping the latest [`STDERR_RING_CAPACITY`] bytes of stderr.
#[derive(Default)]
struct StderrRing {
    bytes: Vec<u8>,
}

impl StderrRing {
    /// Appends `chunk`, trimming oldest bytes when the ring exceeds [`STDERR_RING_CAPACITY`].
    fn push(&mut self, chunk: &[u8]) {
        if chunk.len() >= STDERR_RING_CAPACITY {
            self.bytes.clear();
            self.bytes
                .extend_from_slice(&chunk[chunk.len() - STDERR_RING_CAPACITY..]);
            return;
        }
        let overflow = (self.bytes.len() + chunk.len()).saturating_sub(STDERR_RING_CAPACITY);
        if overflow > 0 {
            self.bytes.drain(..overflow);
        }
        self.bytes.extend_from_slice(chunk);
    }

    /// Returns a concise trailing stderr snippet with secrets redacted.
    fn snippet(&self, env: &BTreeMap<String, String>) -> Option<String> {
        let raw = String::from_utf8_lossy(&self.bytes);
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        let redacted = redact_secrets(trimmed, env);
        let compact: Vec<&str> = redacted.lines().rev().take(4).collect();
        let joined: String = compact.into_iter().rev().collect::<Vec<_>>().join(" | ");
        Some(joined)
    }
}

/// Shared map of in-flight JSON-RPC request IDs to their response waiters.
type PendingMap = Arc<StdMutex<HashMap<u64, oneshot::Sender<Result<Value, CallTransportError>>>>>;

/// Removes an in-flight request ID from [`PendingMap`] if the caller is cancelled before
/// receiving a response.
struct PendingGuard<'a> {
    pending: &'a PendingMap,
    id: u64,
    armed: bool,
}

impl<'a> PendingGuard<'a> {
    /// Arms a drop guard for `id` inside `pending`.
    fn new(pending: &'a PendingMap, id: u64) -> Self {
        Self {
            pending,
            id,
            armed: true,
        }
    }

    /// Disarms the guard once the response has already been delivered or removed.
    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for PendingGuard<'_> {
    /// Removes the request waiter when dropped while still armed (such as on task cancellation).
    fn drop(&mut self) {
        if self.armed {
            self.pending
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&self.id);
        }
    }
}

/// Live stdio connection to one spawned MCP server child process.
pub(crate) struct McpProcess {
    child: AsyncMutex<Option<Child>>,
    pid: Option<u32>,
    stdin: Arc<AsyncMutex<Option<ChildStdin>>>,
    pending: PendingMap,
    next_id: AtomicU64,
    stderr_ring: Arc<StdMutex<StderrRing>>,
    tools_list_changed: Arc<AtomicBool>,
    alive: Arc<AtomicBool>,
    closed_reason: Arc<StdMutex<Option<String>>>,
    stdout_task: JoinHandle<()>,
    stderr_task: JoinHandle<()>,
    env_secrets: BTreeMap<String, String>,
}

impl McpProcess {
    /// Spawns the configured MCP server in an isolated environment and working directory, completes
    /// the MCP `initialize` + `notifications/initialized` handshake, and discovers tools via
    /// paginated `tools/list` within `discovery_timeout`.
    ///
    /// On any failure or timeout, the spawned process group is shut down before returning `Err`.
    ///
    /// # Errors
    /// Returns a redacted human-readable error message when spawning, handshaking, or tool
    /// discovery fails or times out.
    pub(crate) async fn spawn(
        config: &McpServerConfig,
        discovery_timeout: Duration,
        wake_reaper: Arc<Notify>,
    ) -> Result<(Self, Vec<McpToolInfo>), String> {
        // Phase 1: Resolve isolated working directory and build direct non-shell command.
        let cwd = resolve_working_dir(config.cwd.as_deref())?;
        let mut cmd = Command::new(&config.command);
        cmd.args(&config.args)
            .current_dir(&cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .env_clear();

        for key in SAFE_BASE_ENV_KEYS {
            if let Some(val) = std::env::var_os(key) {
                cmd.env(key, val);
            }
        }
        for (key, val) in &config.env {
            cmd.env(key, val);
        }

        #[cfg(unix)]
        cmd.process_group(0);

        let mut child = cmd.spawn().map_err(|err| {
            redact_secrets(
                &format!("failed to start `{}`: {err}", config.command),
                &config.env,
            )
        })?;
        let pid = child.id();
        let child_stdin = child
            .stdin
            .take()
            .ok_or_else(|| "MCP child stdin pipe unavailable".to_string())?;
        let child_stdout = child
            .stdout
            .take()
            .ok_or_else(|| "MCP child stdout pipe unavailable".to_string())?;
        let child_stderr = child
            .stderr
            .take()
            .ok_or_else(|| "MCP child stderr pipe unavailable".to_string())?;

        // Phase 2: Start bounded stderr collector and stdout JSON-RPC reader pump.
        let stdin = Arc::new(AsyncMutex::new(Some(child_stdin)));
        let pending: PendingMap = Arc::new(StdMutex::new(HashMap::new()));
        let stderr_ring = Arc::new(StdMutex::new(StderrRing::default()));
        let tools_list_changed = Arc::new(AtomicBool::new(false));
        let alive = Arc::new(AtomicBool::new(true));
        let closed_reason: Arc<StdMutex<Option<String>>> = Arc::new(StdMutex::new(None));

        let stderr_task = tokio::spawn(pump_stderr(child_stderr, Arc::clone(&stderr_ring)));
        let stdout_task = tokio::spawn(pump_stdout(
            child_stdout,
            Arc::clone(&stdin),
            Arc::clone(&pending),
            Arc::clone(&stderr_ring),
            Arc::clone(&tools_list_changed),
            Arc::clone(&alive),
            Arc::clone(&closed_reason),
            config.env.clone(),
            wake_reaper,
        ));

        let process = Self {
            child: AsyncMutex::new(Some(child)),
            pid,
            stdin,
            pending,
            next_id: AtomicU64::new(1),
            stderr_ring,
            tools_list_changed,
            alive,
            closed_reason,
            stdout_task,
            stderr_task,
            env_secrets: config.env.clone(),
        };

        // Phase 3: Run MCP initialize handshake and paginated tools/list inside discovery_timeout.
        let init_result = time::timeout(discovery_timeout, process.initialize_and_discover()).await;
        match init_result {
            Ok(Ok(tools)) => Ok((process, tools)),
            Ok(Err(err)) => {
                process.shutdown().await;
                Err(redact_secrets(&err, &config.env))
            }
            Err(_) => {
                process.shutdown().await;
                Err(format!(
                    "MCP server timed out during startup after {}s",
                    discovery_timeout.as_secs()
                ))
            }
        }
    }

    /// Returns `true` when the stdout pump still sees the child process open.
    pub(crate) fn is_alive(&self) -> bool {
        self.alive.load(Ordering::SeqCst)
    }

    /// Atomically reads and clears the `notifications/tools/list_changed` stale flag.
    pub(crate) fn take_tools_list_changed(&self) -> bool {
        self.tools_list_changed.swap(false, Ordering::SeqCst)
    }

    /// Runs `initialize`, sends `notifications/initialized`, and paginates `tools/list`.
    async fn initialize_and_discover(&self) -> Result<Vec<McpToolInfo>, String> {
        let init_val = self
            .send_request(
                "initialize",
                Some(json!({
                    "protocolVersion": MCP_PROTOCOL_VERSION,
                    "capabilities": {},
                    "clientInfo": {
                        "name": "localchat",
                        "version": env!("CARGO_PKG_VERSION"),
                    }
                })),
            )
            .await
            .map_err(transport_err_message)?;

        let init: InitializeResult = serde_json::from_value(init_val)
            .map_err(|err| format!("invalid MCP initialize response: {err}"))?;
        if !is_supported_protocol_version(&init.protocol_version) {
            return Err(format!(
                "unsupported MCP protocol version `{}`",
                init.protocol_version
            ));
        }

        self.send_notification("notifications/initialized")
            .await
            .map_err(transport_err_message)?;

        self.list_tools_inner().await
    }

    /// Fetches the current paginated `tools/list` from an already initialized process within
    /// `timeout`.
    ///
    /// # Errors
    /// Returns a redacted error string on timeout, crash, or invalid server response.
    pub(crate) async fn list_tools(&self, timeout: Duration) -> Result<Vec<McpToolInfo>, String> {
        match time::timeout(timeout, self.list_tools_inner()).await {
            Ok(Ok(tools)) => Ok(tools),
            Ok(Err(err)) => Err(redact_secrets(&err, &self.env_secrets)),
            Err(_) => Err(format!(
                "MCP tools/list timed out after {}s",
                timeout.as_secs()
            )),
        }
    }

    /// Paginates `tools/list` up to [`MAX_TOOLS_LIST_PAGES`] and [`MAX_DISCOVERED_TOOLS_PER_SERVER`].
    async fn list_tools_inner(&self) -> Result<Vec<McpToolInfo>, String> {
        let mut discovered = Vec::new();
        let mut cursor: Option<String> = None;
        let mut seen_cursors: HashSet<String> = HashSet::new();

        for _ in 0..MAX_TOOLS_LIST_PAGES {
            let params = match &cursor {
                Some(token) => Some(json!({ "cursor": token })),
                None => Some(json!({})),
            };
            let raw_val = self
                .send_request("tools/list", params)
                .await
                .map_err(transport_err_message)?;
            let page: ToolsListResult = serde_json::from_value(raw_val)
                .map_err(|err| format!("invalid MCP tools/list response: {err}"))?;

            for tool in page.tools {
                let name = tool.name.trim().to_string();
                if name.is_empty() {
                    continue;
                }
                if discovered.len() >= MAX_DISCOVERED_TOOLS_PER_SERVER {
                    return Ok(discovered);
                }
                discovered.push(McpToolInfo {
                    name,
                    exposed_name: String::new(),
                    description: normalize_tool_description(tool.description.as_deref()),
                    parameters_json: normalize_parameters_json(tool.input_schema.as_ref()),
                });
            }

            let next = page
                .next_cursor
                .map(|c| c.trim().to_string())
                .filter(|c| !c.is_empty());
            match next {
                Some(token) if seen_cursors.insert(token.clone()) => cursor = Some(token),
                _ => break,
            }
        }

        Ok(discovered)
    }

    /// Invokes MCP `tools/call` for `tool_name` with `arguments` within `timeout`.
    ///
    /// # Errors
    /// Returns [`CallTransportError::TimedOut`], [`CallTransportError::Crashed`], or
    /// [`CallTransportError::Protocol`].
    pub(crate) async fn call_tool(
        &self,
        tool_name: &str,
        arguments: Map<String, Value>,
        timeout: Duration,
    ) -> Result<ToolCallResult, CallTransportError> {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = oneshot::channel();
        {
            let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
            if !self.alive.load(Ordering::SeqCst) {
                return Err(CallTransportError::Crashed(self.closed_message()));
            }
            pending.insert(id, tx);
        }
        let mut pending_guard = PendingGuard::new(&self.pending, id);

        let payload = RpcRequest {
            jsonrpc: "2.0",
            id,
            method: "tools/call",
            params: Some(json!({
                "name": tool_name,
                "arguments": Value::Object(arguments),
            })),
        };
        if let Err(err) = self.write_json_line(&payload).await {
            return Err(CallTransportError::Crashed(err));
        }

        match time::timeout(timeout, rx).await {
            Ok(Ok(Ok(val))) => {
                pending_guard.disarm();
                serde_json::from_value::<ToolCallResult>(val).map_err(|err| {
                    CallTransportError::Protocol(format!("invalid MCP tools/call response: {err}"))
                })
            }
            Ok(Ok(Err(err))) => {
                pending_guard.disarm();
                Err(err)
            }
            Ok(Err(_)) => {
                pending_guard.disarm();
                Err(CallTransportError::Crashed(self.closed_message()))
            }
            Err(_) => Err(CallTransportError::TimedOut),
        }
    }

    /// Sends one JSON-RPC request and waits for its matching response.
    async fn send_request(
        &self,
        method: &str,
        params: Option<Value>,
    ) -> Result<Value, CallTransportError> {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = oneshot::channel();
        {
            let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
            if !self.alive.load(Ordering::SeqCst) {
                return Err(CallTransportError::Crashed(self.closed_message()));
            }
            pending.insert(id, tx);
        }
        let mut pending_guard = PendingGuard::new(&self.pending, id);

        let payload = RpcRequest {
            jsonrpc: "2.0",
            id,
            method,
            params,
        };
        if let Err(err) = self.write_json_line(&payload).await {
            return Err(CallTransportError::Crashed(err));
        }

        match rx.await {
            Ok(res) => {
                pending_guard.disarm();
                res
            }
            Err(_) => {
                pending_guard.disarm();
                Err(CallTransportError::Crashed(self.closed_message()))
            }
        }
    }

    /// Sends one JSON-RPC notification without expecting a response.
    async fn send_notification(&self, method: &str) -> Result<(), CallTransportError> {
        let payload = RpcNotification {
            jsonrpc: "2.0",
            method,
        };
        self.write_json_line(&payload)
            .await
            .map_err(CallTransportError::Crashed)
    }

    /// Serializes `message` as one newline-delimited JSON line and flushes child stdin.
    async fn write_json_line<T: Serialize>(&self, message: &T) -> Result<(), String> {
        let mut line = serde_json::to_string(message)
            .map_err(|err| format!("failed to encode JSON-RPC message: {err}"))?;
        line.push('\n');

        let mut guard = self.stdin.lock().await;
        let Some(stdin) = guard.as_mut() else {
            return Err(self.closed_message());
        };
        stdin
            .write_all(line.as_bytes())
            .await
            .map_err(|err| format!("failed writing to MCP server stdin: {err}"))?;
        stdin
            .flush()
            .await
            .map_err(|err| format!("failed flushing MCP server stdin: {err}"))?;
        Ok(())
    }

    /// Returns the best available diagnostic reason for a closed process, including redacted stderr.
    fn closed_message(&self) -> String {
        if let Some(reason) = self
            .closed_reason
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
        {
            return reason;
        }
        format_closed_reason(&self.stderr_ring, &self.env_secrets, None)
    }

    /// Performs ordered idempotent teardown: close stdin (2s grace) -> `SIGTERM` process group
    /// (1s grace) -> `SIGKILL` process group -> reap child and abort reader tasks.
    pub(crate) async fn shutdown(&self) {
        self.teardown(false).await;
    }

    /// Immediately terminates a hung child process group (skipping the 2s stdin-EOF wait) so a
    /// timed-out tool call and any grandchildren exit promptly.
    pub(crate) async fn shutdown_force(&self) {
        self.teardown(true).await;
    }

    /// Shared idempotent teardown path for graceful (`force = false`) and immediate
    /// (`force = true`) process-group cleanup.
    async fn teardown(&self, force: bool) {
        self.alive.store(false, Ordering::SeqCst);

        // Stop stdout/stderr pumps first so an in-flight -32601 reply cannot hold `stdin` across
        // shutdown, and fail all outstanding waiters immediately.
        self.stdout_task.abort();
        self.stderr_task.abort();
        fail_all_pending(&self.pending, "MCP server stopped".to_string());

        // Step 1: Drop child stdin (bounded wait so a wedged pipe never deadlocks teardown) to
        // signal clean EOF per the MCP stdio transport spec.
        if let Ok(mut stdin_guard) =
            time::timeout(Duration::from_millis(200), self.stdin.lock()).await
        {
            drop(stdin_guard.take());
        }

        // Step 2: Wait cleanly (unless forced), then escalate to SIGTERM and SIGKILL on the
        // entire process group so grandchildren never outlive the server.
        let mut child_guard = self.child.lock().await;
        if let Some(child) = child_guard.as_mut() {
            let exited_on_eof = !force
                && time::timeout(STOP_STDIN_EOF_WAIT, child.wait())
                    .await
                    .is_ok();
            if exited_on_eof {
                #[cfg(unix)]
                if let Some(pid) = self.pid {
                    send_process_group_signal(pid, libc::SIGTERM);
                }
            } else {
                #[cfg(unix)]
                if let Some(pid) = self.pid {
                    send_process_group_signal(pid, libc::SIGTERM);
                }
                let term_wait = if force {
                    Duration::from_millis(300)
                } else {
                    STOP_SIGTERM_WAIT
                };
                if time::timeout(term_wait, child.wait()).await.is_err() {
                    #[cfg(unix)]
                    if let Some(pid) = self.pid {
                        send_process_group_signal(pid, libc::SIGKILL);
                    }
                    let _ = child.kill().await;
                    let _ = time::timeout(Duration::from_secs(1), child.wait()).await;
                } else {
                    // Also SIGKILL any remaining grandchildren still inside the process group.
                    #[cfg(unix)]
                    if let Some(pid) = self.pid {
                        send_process_group_signal(pid, libc::SIGKILL);
                    }
                }
            }
            *child_guard = None;
        }
    }
}

impl Drop for McpProcess {
    /// Ensures background pump tasks stop and no process group survives an abrupt drop.
    fn drop(&mut self) {
        self.alive.store(false, Ordering::SeqCst);
        self.stdout_task.abort();
        self.stderr_task.abort();
        #[cfg(unix)]
        if let Ok(mut guard) = self.child.try_lock()
            && let Some(child) = guard.as_mut()
        {
            if let Some(pid) = self.pid {
                send_process_group_signal(pid, libc::SIGKILL);
            }
            let _ = child.start_kill();
        }
    }
}

/// Continuously reads stdout JSON-RPC frames, dispatching responses, rejecting unexpected
/// server-to-client requests with `-32601`, and flagging `notifications/tools/list_changed`.
#[allow(clippy::too_many_arguments)]
async fn pump_stdout(
    stdout: tokio::process::ChildStdout,
    stdin: Arc<AsyncMutex<Option<ChildStdin>>>,
    pending: PendingMap,
    stderr_ring: Arc<StdMutex<StderrRing>>,
    tools_list_changed: Arc<AtomicBool>,
    alive: Arc<AtomicBool>,
    closed_reason: Arc<StdMutex<Option<String>>>,
    env_secrets: BTreeMap<String, String>,
    wake_reaper: Arc<Notify>,
) {
    let mut reader = BufReader::new(stdout);
    let exit_detail = loop {
        match read_bounded_line(&mut reader, MAX_STDOUT_FRAME_BYTES).await {
            Ok(Some(line)) => match parse_incoming_line(&line) {
                IncomingRpc::Response { id, result, error } => {
                    let waiter = pending
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .remove(&id);
                    if let Some(tx) = waiter {
                        let outcome = if let Some(err) = error {
                            let msg = redact_secrets(
                                &format!("MCP error {}: {}", err.code, err.message),
                                &env_secrets,
                            );
                            Err(CallTransportError::Protocol(msg))
                        } else {
                            Ok(result.unwrap_or(Value::Null))
                        };
                        let _ = tx.send(outcome);
                    }
                }
                IncomingRpc::ServerRequest { id } => {
                    let reply = RpcErrorReply {
                        jsonrpc: "2.0",
                        id,
                        error: RpcErrorObject {
                            code: -32601,
                            message: "Method not supported",
                        },
                    };
                    if let Ok(mut line) = serde_json::to_string(&reply) {
                        line.push('\n');
                        let _ = time::timeout(Duration::from_secs(2), async {
                            let mut guard = stdin.lock().await;
                            if let Some(writer) = guard.as_mut() {
                                let _ = writer.write_all(line.as_bytes()).await;
                                let _ = writer.flush().await;
                            }
                        })
                        .await;
                    }
                }
                IncomingRpc::Notification { method } => {
                    if method == "notifications/tools/list_changed" {
                        tools_list_changed.store(true, Ordering::SeqCst);
                        wake_reaper.notify_one();
                    }
                }
                IncomingRpc::Ignore => {}
            },
            Ok(None) => break None,
            Err(err) => break Some(err),
        }
    };

    alive.store(false, Ordering::SeqCst);
    // Give stderr pipe a brief moment to flush any crash line emitted right before EOF.
    time::sleep(Duration::from_millis(25)).await;
    let reason = format_closed_reason(&stderr_ring, &env_secrets, exit_detail.as_deref());
    *closed_reason.lock().unwrap_or_else(|e| e.into_inner()) = Some(reason.clone());
    fail_all_pending(&pending, reason);
}

/// Continuously drains child stderr into the bounded 16 KiB ring buffer so the child never blocks
/// on a full stderr OS pipe buffer.
async fn pump_stderr(
    mut stderr: tokio::process::ChildStderr,
    stderr_ring: Arc<StdMutex<StderrRing>>,
) {
    let mut buf = [0u8; 4096];
    while let Ok(n) = stderr.read(&mut buf).await {
        if n == 0 {
            break;
        }
        stderr_ring
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(&buf[..n]);
    }
}

/// Reads one newline-terminated UTF-8 line from `reader`, failing immediately if the frame exceeds
/// `max_bytes` so an unframed or runaway server cannot exhaust memory.
async fn read_bounded_line<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    max_bytes: usize,
) -> Result<Option<String>, String> {
    let mut out = Vec::new();
    loop {
        let available = reader
            .fill_buf()
            .await
            .map_err(|err| format!("failed reading MCP stdout: {err}"))?;
        if available.is_empty() {
            if out.is_empty() {
                return Ok(None);
            }
            if out.last() == Some(&b'\r') {
                out.pop();
            }
            return Ok(Some(String::from_utf8_lossy(&out).into_owned()));
        }

        if let Some(pos) = available.iter().position(|&b| b == b'\n') {
            if out.len() + pos > max_bytes {
                return Err("MCP server response exceeded 4 MiB frame limit".to_string());
            }
            out.extend_from_slice(&available[..pos]);
            reader.consume(pos + 1);
            if out.last() == Some(&b'\r') {
                out.pop();
            }
            return Ok(Some(String::from_utf8_lossy(&out).into_owned()));
        }

        if out.len() + available.len() > max_bytes {
            return Err("MCP server response exceeded 4 MiB frame limit".to_string());
        }
        let consumed = available.len();
        out.extend_from_slice(available);
        reader.consume(consumed);
    }
}

/// Resolves and validates the server's working directory: expands `~` / `~/` when configured, or
/// creates an isolated empty scratch directory under the OS temp dir when `cwd` is `None`.
fn resolve_working_dir(raw: Option<&str>) -> Result<PathBuf, String> {
    let Some(raw) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        let scratch = std::env::temp_dir().join("localchat-mcp-scratch");
        std::fs::create_dir_all(&scratch)
            .map_err(|err| format!("failed to prepare MCP scratch directory: {err}"))?;
        return Ok(scratch);
    };

    let resolved = if raw == "~" {
        dirs::home_dir().ok_or_else(|| "could not resolve home directory for `~`".to_string())?
    } else if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\")) {
        let home = dirs::home_dir()
            .ok_or_else(|| "could not resolve home directory for `~/`".to_string())?;
        home.join(rest)
    } else {
        PathBuf::from(raw)
    };

    let meta = std::fs::metadata(&resolved)
        .map_err(|_| format!("working directory does not exist: {}", resolved.display()))?;
    if !meta.is_dir() {
        return Err(format!(
            "working directory is not a folder: {}",
            resolved.display()
        ));
    }
    Ok(resolved)
}

/// Sends a Unix signal to the child's entire process group (`-pgid`).
#[cfg(unix)]
fn send_process_group_signal(pid: u32, signal: libc::c_int) {
    if let Ok(pgid) = libc::pid_t::try_from(pid)
        && pgid > 0
    {
        // SAFETY: `pgid` is a positive child process-group ID created via `process_group(0)`.
        unsafe {
            let _ = libc::killpg(pgid, signal);
        }
    }
}

/// Builds a concise, redacted closed-process diagnostic string incorporating any captured stderr.
fn format_closed_reason(
    stderr_ring: &Arc<StdMutex<StderrRing>>,
    env_secrets: &BTreeMap<String, String>,
    detail: Option<&str>,
) -> String {
    let stderr_snippet = stderr_ring
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .snippet(env_secrets);
    match (detail, stderr_snippet) {
        (Some(d), Some(s)) => format!("{d} ({s})"),
        (Some(d), None) => d.to_string(),
        (None, Some(s)) => format!("MCP server exited unexpectedly: {s}"),
        (None, None) => "MCP server closed stdout unexpectedly".to_string(),
    }
}

/// Fails every waiting RPC caller with a `Crashed` error when the child exits or shuts down.
fn fail_all_pending(pending: &PendingMap, reason: String) {
    let waiters: Vec<_> = pending
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .drain()
        .collect();
    for (_, tx) in waiters {
        let _ = tx.send(Err(CallTransportError::Crashed(reason.clone())));
    }
}

/// Converts a [`CallTransportError`] into a plain error string for discovery flows.
fn transport_err_message(err: CallTransportError) -> String {
    match err {
        CallTransportError::TimedOut => "MCP request timed out".to_string(),
        CallTransportError::Crashed(msg) | CallTransportError::Protocol(msg) => msg,
    }
}
