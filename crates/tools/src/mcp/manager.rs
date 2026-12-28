//! Single-owner lifecycle manager for configured local stdio MCP servers.
//!
//! Coordinates discriminated per-server runtime states (`Disabled`, `Idle`, `Connecting`,
//! `Running`, `Error`), lazy process spawning on demand, 5-minute idle reaping while preserving
//! warm cached tool descriptors, one automatic restart retry on unexpected crashes, active tool
//! capping (`32` tools across enabled servers), and clean shutdown of all process groups.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::{
    Arc, Mutex as StdMutex, RwLock,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

use futures::future::join_all;
use protocol::{MCP_MAX_ACTIVE_TOOLS, McpCallStatus, McpServerStatus, McpServerView, McpToolInfo};
use serde_json::{Map, Value};
use tokio::{
    sync::{Mutex as AsyncMutex, Notify},
    task::JoinHandle,
    time,
};

use crate::{
    interface::Tool,
    mcp::{
        process::{CallTransportError, McpProcess},
        protocol::{
            assign_exposed_names, cap_model_output, cap_ui_output, extract_tool_call_text,
            redact_secrets,
        },
        tool::McpTool,
    },
};

/// Default timeout for MCP `initialize` + `tools/list` discovery (`15 s`).
const DEFAULT_DISCOVERY_TIMEOUT: Duration = Duration::from_secs(15);

/// Default idle duration before reaping an unused MCP process while keeping cached tools warm
/// (`5 min`).
const DEFAULT_IDLE_TIMEOUT: Duration = Duration::from_secs(300);

/// Default interval between idle reaper sweeps (`15 s`).
const DEFAULT_REAPER_INTERVAL: Duration = Duration::from_secs(15);

/// Lifecycle timing guardrails for [`McpManager`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct McpLimits {
    pub discovery_timeout: Duration,
    pub idle_timeout: Duration,
    pub reaper_interval: Duration,
}

impl Default for McpLimits {
    /// Returns default production MCP timing guardrails (`15 s` discovery, `5 min` idle reap,
    /// `15 s` sweep interval).
    fn default() -> Self {
        Self {
            discovery_timeout: DEFAULT_DISCOVERY_TIMEOUT,
            idle_timeout: DEFAULT_IDLE_TIMEOUT,
            reaper_interval: DEFAULT_REAPER_INTERVAL,
        }
    }
}

/// Runtime configuration for one local stdio MCP server hydrated from persistence into
/// [`McpManager`].
///
/// Redacts environment variable values in [`fmt::Debug`].
#[derive(Clone, PartialEq, Eq)]
pub struct McpServerConfig {
    pub id: String,
    pub name: String,
    pub command: String,
    pub args: Vec<String>,
    pub cwd: Option<String>,
    pub env: BTreeMap<String, String>,
    pub timeout_secs: u32,
    pub enabled: bool,
    pub cached_tools: Option<Vec<McpToolInfo>>,
    pub created_at: i64,
    pub updated_at: i64,
}

impl McpServerConfig {
    /// Returns `true` when any process-launching parameter differs between `self` and `other`.
    fn process_config_differs(&self, other: &Self) -> bool {
        self.command != other.command
            || self.args != other.args
            || self.cwd != other.cwd
            || self.env != other.env
    }
}

impl fmt::Debug for McpServerConfig {
    /// Formats server configuration while printing only environment keys (never values).
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let env_keys: Vec<&str> = self.env.keys().map(String::as_str).collect();
        f.debug_struct("McpServerConfig")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("command", &self.command)
            .field("args", &self.args)
            .field("cwd", &self.cwd)
            .field("env_keys", &env_keys)
            .field("timeout_secs", &self.timeout_secs)
            .field("enabled", &self.enabled)
            .field(
                "cached_tools_count",
                &self.cached_tools.as_ref().map(Vec::len),
            )
            .finish()
    }
}

/// Discriminated per-server runtime state owned exclusively by [`McpManager`].
enum ServerRuntime {
    Disabled,
    Idle,
    Connecting,
    Running {
        process: Arc<McpProcess>,
        last_used: Instant,
    },
    Error {
        message: String,
    },
}

impl ServerRuntime {
    /// Maps this runtime variant to its wire [`McpServerStatus`].
    fn status(&self) -> McpServerStatus {
        match self {
            Self::Disabled => McpServerStatus::Disabled,
            Self::Idle => McpServerStatus::Idle,
            Self::Connecting => McpServerStatus::Connecting,
            Self::Running { .. } => McpServerStatus::Running,
            Self::Error { .. } => McpServerStatus::Error,
        }
    }

    /// Returns the error message when in [`ServerRuntime::Error`].
    fn error_message(&self) -> Option<String> {
        match self {
            Self::Error { message } => Some(message.clone()),
            _ => None,
        }
    }
}

/// Complete in-memory state for one registered MCP server.
struct ServerEntry {
    config: McpServerConfig,
    raw_tools: Vec<McpToolInfo>,
    runtime: ServerRuntime,
    generation: u64,
    op_lock: Arc<AsyncMutex<()>>,
}

/// Outcome returned by [`McpManager::call_tool`] for [`McpTool`].
pub(crate) struct McpExecutionOutcome {
    pub(crate) status: McpCallStatus,
    pub(crate) model_output: String,
    pub(crate) ui_output: String,
    pub(crate) duration_ms: u64,
    pub(crate) truncated: bool,
}

/// Computed view and active tool projection for one server.
struct ProjectedServer {
    view: McpServerView,
    active_tools: Vec<(String, String, McpToolInfo)>,
}

/// Process-lifecycle and tool-discovery owner for all configured local stdio MCP servers.
pub struct McpManager {
    limits: McpLimits,
    servers: RwLock<BTreeMap<String, ServerEntry>>,
    reaper: StdMutex<Option<JoinHandle<()>>>,
    wake: Arc<Notify>,
    shutting_down: AtomicBool,
}

impl McpManager {
    /// Creates an empty [`McpManager`] with default [`McpLimits`].
    pub fn new() -> Arc<Self> {
        Self::with_limits(McpLimits::default())
    }

    /// Creates an empty [`McpManager`] configured with custom [`McpLimits`].
    pub fn with_limits(limits: McpLimits) -> Arc<Self> {
        Arc::new(Self {
            limits,
            servers: RwLock::new(BTreeMap::new()),
            reaper: StdMutex::new(None),
            wake: Arc::new(Notify::new()),
            shutting_down: AtomicBool::new(false),
        })
    }

    /// Hydrates initial server configurations loaded from SQLite on startup without spawning any
    /// child processes eagerly.
    pub fn sync_configs(&self, configs: Vec<McpServerConfig>) {
        let mut servers = self.servers.write().unwrap_or_else(|e| e.into_inner());
        for config in configs {
            let raw_tools = config.cached_tools.clone().unwrap_or_default();
            let runtime = if config.enabled {
                ServerRuntime::Idle
            } else {
                ServerRuntime::Disabled
            };
            servers.insert(
                config.id.clone(),
                ServerEntry {
                    config,
                    raw_tools,
                    runtime,
                    generation: 1,
                    op_lock: Arc::new(AsyncMutex::new(())),
                },
            );
        }
    }

    /// Inserts or updates a server configuration, cleanly stopping any existing child process when
    /// the server is disabled or its process-launching configuration changed.
    ///
    /// Returns `true` when the caller should run [`McpManager::refresh_server`] to discover tools
    /// (i.e., the server is enabled and either its process config changed or it has no cached tools
    /// yet).
    pub async fn upsert_config(&self, config: McpServerConfig) -> bool {
        let (detached, needs_discovery) = {
            let mut servers = self.servers.write().unwrap_or_else(|e| e.into_inner());
            match servers.get_mut(&config.id) {
                Some(entry) => {
                    let process_changed = entry.config.process_config_differs(&config);
                    let was_enabled = entry.config.enabled;
                    let has_cached = config.cached_tools.is_some();
                    entry.generation = entry.generation.wrapping_add(1);

                    let should_stop = !config.enabled || process_changed;
                    let detached = if should_stop {
                        let next_state = if config.enabled {
                            ServerRuntime::Idle
                        } else {
                            ServerRuntime::Disabled
                        };
                        take_running_process(&mut entry.runtime, next_state)
                    } else if !was_enabled && config.enabled {
                        entry.runtime = ServerRuntime::Idle;
                        None
                    } else {
                        None
                    };

                    if process_changed {
                        entry.raw_tools.clear();
                    } else if let Some(cached) = &config.cached_tools {
                        entry.raw_tools = cached.clone();
                    }
                    entry.config = config.clone();

                    let needs_discovery = config.enabled
                        && (process_changed
                            || !has_cached
                            || (!was_enabled && entry.raw_tools.is_empty()));
                    (detached, needs_discovery)
                }
                None => {
                    let raw_tools = config.cached_tools.clone().unwrap_or_default();
                    let needs_discovery = config.enabled && config.cached_tools.is_none();
                    let runtime = if config.enabled {
                        ServerRuntime::Idle
                    } else {
                        ServerRuntime::Disabled
                    };
                    servers.insert(
                        config.id.clone(),
                        ServerEntry {
                            config,
                            raw_tools,
                            runtime,
                            generation: 1,
                            op_lock: Arc::new(AsyncMutex::new(())),
                        },
                    );
                    (None, needs_discovery)
                }
            }
        };

        if let Some(process) = detached {
            process.shutdown().await;
        }
        needs_discovery
    }

    /// Removes server `id` from the manager and shuts down its process group cleanly if running.
    pub async fn remove_server(&self, id: &str) {
        let detached = {
            let mut servers = self.servers.write().unwrap_or_else(|e| e.into_inner());
            servers.remove(id).and_then(|mut entry| {
                take_running_process(&mut entry.runtime, ServerRuntime::Disabled)
            })
        };
        if let Some(process) = detached {
            process.shutdown().await;
        }
    }

    /// Forces a fresh process spawn, MCP `initialize` handshake, and paginated `tools/list`
    /// discovery for enabled server `id`.
    ///
    /// Returns the discovered raw [`McpToolInfo`] descriptors on success (with server status set to
    /// `Running`), or records `Error` status on failure and returns the redacted error string.
    ///
    /// # Errors
    /// Returns an error message when `id` is unknown, disabled, or fails handshake/discovery.
    pub async fn refresh_server(self: &Arc<Self>, id: &str) -> Result<Vec<McpToolInfo>, String> {
        let op_lock = {
            let servers = self.servers.read().unwrap_or_else(|e| e.into_inner());
            let entry = servers
                .get(id)
                .ok_or_else(|| format!("MCP server `{id}` was not found"))?;
            if !entry.config.enabled {
                return Err("Enable the MCP server before refreshing its tools.".to_string());
            }
            Arc::clone(&entry.op_lock)
        };
        let _op_guard = op_lock.lock().await;

        // Detach any old process and transition to Connecting while capturing generation.
        let (config, expected_gen, old_process) = {
            let mut servers = self.servers.write().unwrap_or_else(|e| e.into_inner());
            let entry = servers
                .get_mut(id)
                .ok_or_else(|| format!("MCP server `{id}` was not found"))?;
            if !entry.config.enabled {
                return Err("Enable the MCP server before refreshing its tools.".to_string());
            }
            let old = take_running_process(&mut entry.runtime, ServerRuntime::Connecting);
            (entry.config.clone(), entry.generation, old)
        };
        if let Some(old) = old_process {
            old.shutdown().await;
        }
        let mut connecting_guard = ConnectingGuard::new(self, id, expected_gen);

        // Spawn and discover outside any manager lock.
        let spawned = McpProcess::spawn(
            &config,
            self.limits.discovery_timeout,
            Arc::clone(&self.wake),
        )
        .await;

        // Commit discovered state only when the server's generation has not been superseded.
        connecting_guard.disarm();
        match spawned {
            Ok((process, raw_tools)) => {
                let process = Arc::new(process);
                let committed = {
                    let mut servers = self.servers.write().unwrap_or_else(|e| e.into_inner());
                    if let Some(entry) = servers.get_mut(id)
                        && entry.generation == expected_gen
                        && entry.config.enabled
                    {
                        entry.raw_tools = raw_tools.clone();
                        entry.runtime = ServerRuntime::Running {
                            process: Arc::clone(&process),
                            last_used: Instant::now(),
                        };
                        true
                    } else {
                        false
                    }
                };
                if !committed {
                    process.shutdown().await;
                    return Err("MCP server configuration changed during refresh".to_string());
                }
                self.ensure_reaper_running();
                Ok(raw_tools)
            }
            Err(err) => {
                let mut servers = self.servers.write().unwrap_or_else(|e| e.into_inner());
                if let Some(entry) = servers.get_mut(id)
                    && entry.generation == expected_gen
                    && entry.config.enabled
                {
                    entry.runtime = ServerRuntime::Error {
                        message: err.clone(),
                    };
                }
                Err(err)
            }
        }
    }

    /// Returns safe wire views for all configured MCP servers ordered case-insensitively by name,
    /// with deterministic `exposed_name` assignments and active-tool capping applied.
    pub fn views(&self) -> Vec<McpServerView> {
        self.project_servers()
            .into_iter()
            .map(|item| item.view)
            .collect()
    }

    /// Returns the safe wire view for server `id`, or `None` when not registered.
    pub fn view(&self, id: &str) -> Option<McpServerView> {
        self.project_servers()
            .into_iter()
            .find(|item| item.view.id == id)
            .map(|item| item.view)
    }

    /// Returns turn-snapshotted [`Tool`] adapters for every active MCP tool across enabled servers
    /// (deterministically ordered and capped at [`MCP_MAX_ACTIVE_TOOLS`]).
    pub fn active_tools(self: &Arc<Self>) -> Vec<Arc<dyn Tool>> {
        let mut tools: Vec<Arc<dyn Tool>> = Vec::new();
        for projected in self.project_servers() {
            for (server_id, server_name, info) in projected.active_tools {
                tools.push(Arc::new(McpTool::new(
                    Arc::clone(self),
                    server_id,
                    server_name,
                    info,
                )));
            }
        }
        tools
    }

    /// Stops the background idle reaper and cleanly shuts down all running MCP server process
    /// groups concurrently.
    pub async fn shutdown_all(&self) {
        self.shutting_down.store(true, Ordering::SeqCst);
        self.wake.notify_waiters();
        if let Some(handle) = self.reaper.lock().unwrap_or_else(|e| e.into_inner()).take() {
            handle.abort();
        }

        let processes: Vec<Arc<McpProcess>> = {
            let mut servers = self.servers.write().unwrap_or_else(|e| e.into_inner());
            servers
                .values_mut()
                .filter_map(|entry| {
                    let next = if entry.config.enabled {
                        ServerRuntime::Idle
                    } else {
                        ServerRuntime::Disabled
                    };
                    take_running_process(&mut entry.runtime, next)
                })
                .collect()
        };

        join_all(processes.into_iter().map(|proc| async move {
            proc.shutdown().await;
        }))
        .await;
    }

    /// Executes one MCP `tools/call` against `server_id`, lazily spawning the server when idle,
    /// retrying at most once if an existing process crashes mid-call, and killing the process group
    /// cleanly if the per-server timeout elapses.
    pub(crate) async fn call_tool(
        self: &Arc<Self>,
        server_id: &str,
        tool_name: &str,
        arguments: Map<String, Value>,
    ) -> McpExecutionOutcome {
        let started = Instant::now();
        let op_lock = {
            let servers = self.servers.read().unwrap_or_else(|e| e.into_inner());
            let Some(entry) = servers.get(server_id) else {
                return failed_outcome("MCP server is no longer configured.".to_string(), started);
            };
            if !entry.config.enabled {
                return failed_outcome("MCP server is disabled.".to_string(), started);
            }
            Arc::clone(&entry.op_lock)
        };
        let _op_guard = op_lock.lock().await;

        // Phase 1: Acquire an existing healthy process or lazily spawn a fresh one.
        let (process, config, expected_gen, was_reused) =
            match self.acquire_or_spawn(server_id).await {
                Ok(acquired) => acquired,
                Err(msg) => return failed_outcome(msg, started),
            };
        let call_timeout = Duration::from_secs(u64::from(config.timeout_secs));

        // Phase 2: Invoke tools/call, allowing at most 1 automatic restart on an unexpected crash
        // of an already-running process.
        let call_result = process
            .call_tool(tool_name, arguments.clone(), call_timeout)
            .await;

        let final_result = match call_result {
            Err(CallTransportError::Crashed(_)) if was_reused => {
                // Clean up the dead process and perform one automatic restart + retry.
                self.detach_process_if_same(server_id, expected_gen, &process, ServerRuntime::Idle);
                process.shutdown().await;
                match self.acquire_or_spawn(server_id).await {
                    Ok((restarted, restarted_cfg, restarted_gen, _)) => {
                        let retry_timeout =
                            Duration::from_secs(u64::from(restarted_cfg.timeout_secs));
                        let retry = restarted
                            .call_tool(tool_name, arguments, retry_timeout)
                            .await;
                        (retry, restarted, restarted_cfg, restarted_gen)
                    }
                    Err(msg) => return failed_outcome(msg, started),
                }
            }
            other => (other, process, config, expected_gen),
        };

        // Phase 3: Map result or failure into bounded, secret-redacted model and UI outputs.
        let (outcome, active_process, active_config, active_gen) = final_result;
        match outcome {
            Ok(result) => {
                self.touch_last_used(server_id, active_gen, &active_process);
                let raw_text = extract_tool_call_text(&result);
                let redacted = redact_secrets(&raw_text, &active_config.env);
                let (model_output, model_truncated) = cap_model_output(&redacted);
                let (ui_output, ui_truncated) = cap_ui_output(&redacted);
                let status = if result.is_error {
                    McpCallStatus::Failed
                } else {
                    McpCallStatus::Completed
                };
                McpExecutionOutcome {
                    status,
                    model_output,
                    ui_output,
                    duration_ms: elapsed_ms(started),
                    truncated: model_truncated || ui_truncated,
                }
            }
            Err(CallTransportError::TimedOut) => {
                // Terminate the hung process group immediately so no background work leaks.
                self.detach_process_if_same(
                    server_id,
                    active_gen,
                    &active_process,
                    ServerRuntime::Idle,
                );
                active_process.shutdown_force().await;
                let msg = format!(
                    "MCP tool `{tool_name}` timed out after {}s",
                    active_config.timeout_secs
                );
                McpExecutionOutcome {
                    status: McpCallStatus::TimedOut,
                    model_output: msg.clone(),
                    ui_output: msg,
                    duration_ms: elapsed_ms(started),
                    truncated: false,
                }
            }
            Err(CallTransportError::Crashed(err)) => {
                let redacted = redact_secrets(&err, &active_config.env);
                self.detach_process_if_same(
                    server_id,
                    active_gen,
                    &active_process,
                    ServerRuntime::Error {
                        message: redacted.clone(),
                    },
                );
                active_process.shutdown().await;
                failed_outcome(redacted, started)
            }
            Err(CallTransportError::Protocol(err)) => {
                self.touch_last_used(server_id, active_gen, &active_process);
                let redacted = redact_secrets(&err, &active_config.env);
                failed_outcome(redacted, started)
            }
        }
    }

    /// Returns a live [`McpProcess`] for `server_id` (reusing an existing healthy child or
    /// lazily spawning one under the caller's held `op_lock`).
    async fn acquire_or_spawn(
        self: &Arc<Self>,
        server_id: &str,
    ) -> Result<(Arc<McpProcess>, McpServerConfig, u64, bool), String> {
        let (existing, config, expected_gen, dead_to_reap) = {
            let mut servers = self.servers.write().unwrap_or_else(|e| e.into_inner());
            let entry = servers
                .get_mut(server_id)
                .ok_or_else(|| "MCP server is no longer configured.".to_string())?;
            if !entry.config.enabled {
                return Err("MCP server is disabled.".to_string());
            }
            let generation = entry.generation;
            let cfg = entry.config.clone();
            match &entry.runtime {
                ServerRuntime::Running { process, .. } if process.is_alive() => {
                    (Some(Arc::clone(process)), cfg, generation, None)
                }
                ServerRuntime::Running { .. } => {
                    let dead = take_running_process(&mut entry.runtime, ServerRuntime::Connecting);
                    (None, cfg, generation, dead)
                }
                _ => {
                    entry.runtime = ServerRuntime::Connecting;
                    (None, cfg, generation, None)
                }
            }
        };

        if let Some(process) = existing {
            return Ok((process, config, expected_gen, true));
        }
        if let Some(dead) = dead_to_reap {
            dead.shutdown().await;
        }
        let mut connecting_guard = ConnectingGuard::new(self, server_id, expected_gen);

        let spawned = McpProcess::spawn(
            &config,
            self.limits.discovery_timeout,
            Arc::clone(&self.wake),
        )
        .await;
        connecting_guard.disarm();
        match spawned {
            Ok((process, raw_tools)) => {
                let process = Arc::new(process);
                let committed = {
                    let mut servers = self.servers.write().unwrap_or_else(|e| e.into_inner());
                    if let Some(entry) = servers.get_mut(server_id)
                        && entry.generation == expected_gen
                        && entry.config.enabled
                    {
                        entry.raw_tools = raw_tools;
                        entry.runtime = ServerRuntime::Running {
                            process: Arc::clone(&process),
                            last_used: Instant::now(),
                        };
                        true
                    } else {
                        false
                    }
                };
                if !committed {
                    process.shutdown().await;
                    return Err("MCP server configuration changed while connecting.".to_string());
                }
                self.ensure_reaper_running();
                Ok((process, config, expected_gen, false))
            }
            Err(err) => {
                let mut servers = self.servers.write().unwrap_or_else(|e| e.into_inner());
                if let Some(entry) = servers.get_mut(server_id)
                    && entry.generation == expected_gen
                    && entry.config.enabled
                {
                    entry.runtime = ServerRuntime::Error {
                        message: err.clone(),
                    };
                }
                Err(err)
            }
        }
    }

    /// Updates `last_used` for `server_id` when `process` is still the active runtime instance.
    fn touch_last_used(&self, server_id: &str, expected_gen: u64, process: &Arc<McpProcess>) {
        let mut servers = self.servers.write().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = servers.get_mut(server_id)
            && entry.generation == expected_gen
            && let ServerRuntime::Running {
                process: current,
                last_used,
            } = &mut entry.runtime
            && Arc::ptr_eq(current, process)
        {
            *last_used = Instant::now();
        }
    }

    /// Replaces the runtime state of `server_id` when `expected_gen` and `process` still match.
    fn detach_process_if_same(
        &self,
        server_id: &str,
        expected_gen: u64,
        process: &Arc<McpProcess>,
        next: ServerRuntime,
    ) {
        let mut servers = self.servers.write().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = servers.get_mut(server_id)
            && entry.generation == expected_gen
            && let ServerRuntime::Running {
                process: current, ..
            } = &entry.runtime
            && Arc::ptr_eq(current, process)
        {
            entry.runtime = next;
        }
    }

    /// Lazily spawns the background maintenance loop handling idle process reaping and
    /// `notifications/tools/list_changed` refreshes.
    fn ensure_reaper_running(self: &Arc<Self>) {
        if self.shutting_down.load(Ordering::SeqCst) {
            return;
        }
        let mut slot = self.reaper.lock().unwrap_or_else(|e| e.into_inner());
        if slot.as_ref().is_some_and(|handle| !handle.is_finished()) {
            return;
        }
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let weak = Arc::downgrade(self);
        let wake = Arc::clone(&self.wake);
        let interval = self.limits.reaper_interval.max(Duration::from_millis(10));
        *slot = Some(runtime.spawn(async move {
            loop {
                tokio::select! {
                    _ = time::sleep(interval) => {}
                    _ = wake.notified() => {}
                }
                let Some(manager) = weak.upgrade() else {
                    break;
                };
                if manager.shutting_down.load(Ordering::SeqCst) {
                    break;
                }
                manager.maintenance_sweep().await;
            }
        }));
    }

    /// Runs one maintenance sweep: refreshes `tools/list` for servers that emitted
    /// `notifications/tools/list_changed`, and reaps idle processes past `idle_timeout` while
    /// keeping cached tool metadata warm.
    async fn maintenance_sweep(&self) {
        let mut to_refresh: Vec<(String, u64, Arc<McpProcess>)> = Vec::new();
        let mut to_reap: Vec<Arc<McpProcess>> = Vec::new();
        let idle_timeout = self.limits.idle_timeout;

        {
            let mut servers = self.servers.write().unwrap_or_else(|e| e.into_inner());
            for entry in servers.values_mut() {
                // Never reap or sweep a server while a tool call or refresh is actively in flight.
                if entry.op_lock.try_lock().is_err() {
                    continue;
                }
                let ServerRuntime::Running { process, last_used } = &entry.runtime else {
                    continue;
                };
                if !process.is_alive() {
                    if let Some(dead) =
                        take_running_process(&mut entry.runtime, ServerRuntime::Idle)
                    {
                        to_reap.push(dead);
                    }
                    continue;
                }
                if last_used.elapsed() >= idle_timeout {
                    if let Some(idle_proc) =
                        take_running_process(&mut entry.runtime, ServerRuntime::Idle)
                    {
                        to_reap.push(idle_proc);
                    }
                    continue;
                }
                if process.take_tools_list_changed() {
                    to_refresh.push((
                        entry.config.id.clone(),
                        entry.generation,
                        Arc::clone(process),
                    ));
                }
            }
        }

        // Refresh tools on live servers that notified list_changed.
        for (id, expected_gen, process) in to_refresh {
            if let Ok(fresh_tools) = process.list_tools(self.limits.discovery_timeout).await {
                let mut servers = self.servers.write().unwrap_or_else(|e| e.into_inner());
                if let Some(entry) = servers.get_mut(&id)
                    && entry.generation == expected_gen
                {
                    entry.raw_tools = fresh_tools;
                }
            }
        }

        // Shut down reaped idle or dead processes outside locks.
        for proc in to_reap {
            proc.shutdown().await;
        }
    }

    /// Projects all registered servers into deterministically ordered wire views and active tool
    /// allocations, enforcing the shared [`MCP_MAX_ACTIVE_TOOLS`] cap across enabled servers.
    fn project_servers(&self) -> Vec<ProjectedServer> {
        let servers = self.servers.read().unwrap_or_else(|e| e.into_inner());
        let mut ordered: Vec<&ServerEntry> = servers.values().collect();
        ordered.sort_by(|a, b| {
            a.config
                .name
                .to_ascii_lowercase()
                .cmp(&b.config.name.to_ascii_lowercase())
                .then_with(|| a.config.name.cmp(&b.config.name))
                .then_with(|| a.config.created_at.cmp(&b.config.created_at))
                .then_with(|| a.config.id.cmp(&b.config.id))
        });

        // Pass 1: Allocate active tools up to MCP_MAX_ACTIVE_TOOLS across enabled servers.
        let mut active_entries: Vec<(String, String, String)> = Vec::new();
        let mut active_counts: BTreeMap<String, usize> = BTreeMap::new();
        let mut remaining = MCP_MAX_ACTIVE_TOOLS;
        for entry in &ordered {
            if !entry.config.enabled {
                continue;
            }
            let take = entry.raw_tools.len().min(remaining);
            remaining = remaining.saturating_sub(take);
            active_counts.insert(entry.config.id.clone(), take);
            for tool in entry.raw_tools.iter().take(take) {
                active_entries.push((
                    entry.config.id.clone(),
                    entry.config.name.clone(),
                    tool.name.clone(),
                ));
            }
        }
        let active_exposed = assign_exposed_names(&active_entries);
        let mut exposed_cursor = 0usize;

        // Pass 2: Build each server's view and active tool tuples in deterministic order.
        let mut projected = Vec::with_capacity(ordered.len());
        for entry in ordered {
            let env_keys: Vec<String> = entry.config.env.keys().cloned().collect();
            let (tools, active_tools) = if entry.config.enabled {
                let count = active_counts.get(&entry.config.id).copied().unwrap_or(0);
                let mut view_tools = Vec::with_capacity(count);
                let mut runnable = Vec::with_capacity(count);
                for raw in entry.raw_tools.iter().take(count) {
                    let exposed_name = active_exposed[exposed_cursor].clone();
                    exposed_cursor += 1;
                    let info = McpToolInfo {
                        name: raw.name.clone(),
                        exposed_name,
                        description: raw.description.clone(),
                        parameters_json: raw.parameters_json.clone(),
                    };
                    view_tools.push(info.clone());
                    runnable.push((entry.config.id.clone(), entry.config.name.clone(), info));
                }
                (view_tools, runnable)
            } else {
                let preview_count = entry.raw_tools.len().min(MCP_MAX_ACTIVE_TOOLS);
                let preview_keys: Vec<(String, String, String)> = entry
                    .raw_tools
                    .iter()
                    .take(preview_count)
                    .map(|raw| {
                        (
                            entry.config.id.clone(),
                            entry.config.name.clone(),
                            raw.name.clone(),
                        )
                    })
                    .collect();
                let preview_names = assign_exposed_names(&preview_keys);
                let view_tools = entry
                    .raw_tools
                    .iter()
                    .take(preview_count)
                    .zip(preview_names)
                    .map(|(raw, exposed_name)| McpToolInfo {
                        name: raw.name.clone(),
                        exposed_name,
                        description: raw.description.clone(),
                        parameters_json: raw.parameters_json.clone(),
                    })
                    .collect();
                (view_tools, Vec::new())
            };

            let truncated_tools = u32::try_from(entry.raw_tools.len().saturating_sub(tools.len()))
                .unwrap_or(u32::MAX);
            let view = McpServerView {
                id: entry.config.id.clone(),
                name: entry.config.name.clone(),
                command: entry.config.command.clone(),
                args: entry.config.args.clone(),
                cwd: entry.config.cwd.clone(),
                env_keys,
                timeout_secs: entry.config.timeout_secs,
                enabled: entry.config.enabled,
                status: entry.runtime.status(),
                tools,
                truncated_tools,
                last_error: entry.runtime.error_message(),
                created_at: entry.config.created_at,
                updated_at: entry.config.updated_at,
            };
            projected.push(ProjectedServer { view, active_tools });
        }

        projected
    }
}

impl Drop for McpManager {
    /// Stops the background maintenance task when the manager is dropped.
    fn drop(&mut self) {
        self.shutting_down.store(true, Ordering::SeqCst);
        if let Ok(mut guard) = self.reaper.lock()
            && let Some(handle) = guard.take()
        {
            handle.abort();
        }
    }
}

/// Drop guard reverting [`ServerRuntime::Connecting`] back to [`ServerRuntime::Idle`] if an
/// async spawn or refresh future is cancelled before committing a terminal state.
struct ConnectingGuard<'a> {
    manager: &'a McpManager,
    server_id: &'a str,
    expected_gen: u64,
    armed: bool,
}

impl<'a> ConnectingGuard<'a> {
    /// Creates an armed guard for `server_id` at `expected_gen`.
    fn new(manager: &'a McpManager, server_id: &'a str, expected_gen: u64) -> Self {
        Self {
            manager,
            server_id,
            expected_gen,
            armed: true,
        }
    }

    /// Disarms the guard once the caller is about to commit `Running` or `Error`.
    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for ConnectingGuard<'_> {
    /// Restores [`ServerRuntime::Idle`] if dropped while still armed and matching `expected_gen`.
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let mut servers = self
            .manager
            .servers
            .write()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = servers.get_mut(self.server_id)
            && entry.generation == self.expected_gen
            && entry.config.enabled
            && matches!(entry.runtime, ServerRuntime::Connecting)
        {
            entry.runtime = ServerRuntime::Idle;
        }
    }
}

/// Replaces `runtime` with `next` and returns any previously running [`McpProcess`] for async
/// shutdown outside locks.
fn take_running_process(
    runtime: &mut ServerRuntime,
    next: ServerRuntime,
) -> Option<Arc<McpProcess>> {
    match std::mem::replace(runtime, next) {
        ServerRuntime::Running { process, .. } => Some(process),
        _ => None,
    }
}

/// Builds a failed [`McpExecutionOutcome`] capped safely for both weights and UI.
fn failed_outcome(message: String, started: Instant) -> McpExecutionOutcome {
    let (model_output, model_truncated) = cap_model_output(&message);
    let (ui_output, ui_truncated) = cap_ui_output(&message);
    McpExecutionOutcome {
        status: McpCallStatus::Failed,
        model_output,
        ui_output,
        duration_ms: elapsed_ms(started),
        truncated: model_truncated || ui_truncated,
    }
}

/// Returns elapsed milliseconds since `started`, clamped safely into `u64`.
fn elapsed_ms(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}
