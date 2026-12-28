//! Unified [`ToolRegistry`] and cancellable bounded multi-step [`ToolChatStream`] driver.

use std::collections::HashSet;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use futures::{
    Stream, StreamExt,
    channel::mpsc::{self, UnboundedReceiver, UnboundedSender},
};
use protocol::{
    GenerationParams, InferenceEvent, InferenceMessage, ParsedMessage, StreamEvent, ToolCall,
    ToolDefinition, WEB_SEARCH_TOOL_NAME,
};
use research::ResearchClient;
use sandbox::{SandboxFile, SandboxRunner};
use tokio::task::JoinHandle;

use crate::{
    error::ToolError,
    interface::{Tool, ToolContext, ToolOutput},
    python::PythonTool,
    web_search::{WebSearchTool, parse_search_query},
};

/// Maximum number of tool executions permitted within one user turn.
const MAX_TOOL_STEPS: usize = 6;

const OVERFLOW_STEP_LIMIT_MESSAGE: &str = "Error: tool call step limit reached for this turn. \
Provide your final answer now using the results already gathered.";

const FINAL_STEP_LIMIT_NOTE: &str = "\n\n[Note: You have reached the maximum number of tool calls \
for this turn. Do not call any more tools; provide your final answer now using the results above.]";

/// Cancellable [`StreamEvent`] stream returned by [`ToolRegistry::run_chat`].
///
/// Dropping this stream immediately closes the channel and aborts the background tool-calling
/// task, which drops any active inner inference stream or in-flight tool execution promptly.
pub struct ToolChatStream {
    rx: UnboundedReceiver<StreamEvent>,
    task: JoinHandle<()>,
}

impl Stream for ToolChatStream {
    type Item = StreamEvent;

    /// Polls the next [`StreamEvent`] produced by the tool-calling loop.
    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        Pin::new(&mut self.rx).poll_next(cx)
    }
}

impl Drop for ToolChatStream {
    /// Closes the event receiver and aborts the loop task immediately so active inference streams
    /// and tool executions stop without waiting for another event.
    fn drop(&mut self) {
        self.rx.close();
        self.task.abort();
    }
}

/// Registry of available LLM [`Tool`] implementations and bounded native tool-calling chat runner.
#[derive(Default)]
pub struct ToolRegistry {
    tools: Vec<Arc<dyn Tool>>,
}

impl ToolRegistry {
    /// Creates an empty [`ToolRegistry`] with no registered tools.
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates a [`ToolRegistry`] preloaded with built-in [`WebSearchTool`] and [`PythonTool`]
    /// backed by `research` and `sandbox`.
    pub fn with_builtins(research: Arc<ResearchClient>, sandbox: Arc<dyn SandboxRunner>) -> Self {
        let mut registry = Self::new();
        registry.register(Arc::new(WebSearchTool::new(research)));
        registry.register(Arc::new(PythonTool::new(sandbox)));
        registry
    }

    /// Creates a [`ToolRegistry`] preloaded with the default DuckDuckGo [`WebSearchTool`] and
    /// [`PythonTool`] backed by `sandbox`.
    pub fn with_default_tools(sandbox: Arc<dyn SandboxRunner>) -> Self {
        Self::with_builtins(Arc::new(ResearchClient::default()), sandbox)
    }

    /// Registers `tool`, replacing any existing tool with the same [`Tool::name`].
    pub fn register(&mut self, tool: Arc<dyn Tool>) {
        if let Some(slot) = self.tools.iter_mut().find(|t| t.name() == tool.name()) {
            *slot = tool;
        } else {
            self.tools.push(tool);
        }
    }

    /// Returns `true` when a tool with `name` (case-insensitive) is registered.
    pub fn contains(&self, name: &str) -> bool {
        self.tools
            .iter()
            .any(|tool| tool.name().eq_ignore_ascii_case(name))
    }

    /// Returns [`ToolDefinition`] schemas for every registered tool matching `names` in registry
    /// order.
    pub fn definitions_for(&self, names: &[&str]) -> Vec<ToolDefinition> {
        self.tools
            .iter()
            .filter(|tool| {
                names
                    .iter()
                    .any(|requested| tool.name().eq_ignore_ascii_case(requested))
            })
            .map(|tool| tool.definition())
            .collect()
    }

    /// Executes a single [`ToolCall`] against the matching registered tool using `ctx`.
    ///
    /// # Errors
    /// Returns [`ToolError::NotFound`] if no tool matching `call.name` is registered, or
    /// propagates any [`ToolError`] from [`Tool::execute`].
    pub async fn execute(
        &self,
        call: &ToolCall,
        ctx: &mut ToolContext,
        status_tx: &UnboundedSender<StreamEvent>,
    ) -> Result<ToolOutput, ToolError> {
        let tool = self
            .tools
            .iter()
            .find(|t| t.name().eq_ignore_ascii_case(&call.name))
            .ok_or_else(|| ToolError::NotFound(format!("unknown tool `{}`", call.name)))?;
        tool.execute(&call.arguments, ctx, status_tx).await
    }

    /// Starts a bounded multi-step tool-calling chat turn, returning a cancellable
    /// [`ToolChatStream`].
    ///
    /// Resolves `enabled_tools` plus turn-snapshotted `extra_tools` (such as active local MCP
    /// tools) into `params.tools` in deterministic order, invokes pass-1 `stream_chat`
    /// synchronously so engine readiness failures surface immediately as `Err`, and drives
    /// subsequent tool execution and synthesis passes in an abortable background task.
    ///
    /// # Errors
    /// Returns the pass-1 error string from `stream_chat` when weights are not ready.
    pub fn run_chat<F>(
        self: &Arc<Self>,
        messages: Vec<InferenceMessage>,
        mut params: GenerationParams,
        enabled_tools: &[&str],
        extra_tools: Vec<Arc<dyn Tool>>,
        sandbox_files: Vec<SandboxFile>,
        stream_chat: F,
    ) -> Result<ToolChatStream, String>
    where
        F: Fn(
                Vec<InferenceMessage>,
                GenerationParams,
            ) -> Result<UnboundedReceiver<InferenceEvent>, String>
            + Send
            + Sync
            + 'static,
    {
        // Snapshot enabled built-ins followed by extra tools in deterministic deduplicated order.
        let mut turn_tools: Vec<Arc<dyn Tool>> = Vec::new();
        let mut seen_names: HashSet<String> = HashSet::new();
        for tool in &self.tools {
            let requested = enabled_tools
                .iter()
                .any(|name| tool.name().eq_ignore_ascii_case(name));
            if requested && seen_names.insert(tool.name().to_ascii_lowercase()) {
                turn_tools.push(Arc::clone(tool));
            }
        }
        for tool in extra_tools {
            if seen_names.insert(tool.name().to_ascii_lowercase()) {
                turn_tools.push(tool);
            }
        }
        params.tools = turn_tools.iter().map(|tool| tool.definition()).collect();

        let first_rx = stream_chat(messages.clone(), params.clone())?;

        let (tx, rx) = mpsc::unbounded();
        let registry = Arc::clone(self);
        let task = tokio::spawn(async move {
            registry
                .execute_chat_loop(
                    first_rx,
                    messages,
                    params,
                    turn_tools,
                    sandbox_files,
                    stream_chat,
                    tx,
                )
                .await;
        });
        Ok(ToolChatStream { rx, task })
    }

    /// Drives the bounded inference -> tool execution -> synthesis loop, preserving `params.tools`
    /// across passes so `llama.cpp` retains `seq_id = 0` KV-cache prefix reuse.
    #[allow(clippy::too_many_arguments)]
    async fn execute_chat_loop<F>(
        &self,
        first_rx: UnboundedReceiver<InferenceEvent>,
        mut messages: Vec<InferenceMessage>,
        params: GenerationParams,
        turn_tools: Vec<Arc<dyn Tool>>,
        sandbox_files: Vec<SandboxFile>,
        stream_chat: F,
        tx: UnboundedSender<StreamEvent>,
    ) where
        F: Fn(
                Vec<InferenceMessage>,
                GenerationParams,
            ) -> Result<UnboundedReceiver<InferenceEvent>, String>
            + Send
            + Sync
            + 'static,
    {
        let mut current_rx = Some(first_rx);
        let mut ctx = ToolContext::new(sandbox_files);
        let mut tool_steps: usize = 0;
        let mut next_call_num: usize = 1;
        let mut seen_web_queries: HashSet<String> = HashSet::new();
        let mut limit_notified = false;

        loop {
            // Phase 1: Acquire the current pass stream (pass 1 is pre-opened synchronously).
            let mut rx = match current_rx.take() {
                Some(rx) => rx,
                None => match stream_chat(messages.clone(), params.clone()) {
                    Ok(rx) => rx,
                    Err(err) => {
                        let _ = tx.unbounded_send(StreamEvent::Error(err));
                        return;
                    }
                },
            };

            // Phase 2: Forward visible tokens and context usage while collecting any tool calls.
            let mut pass_tokens = String::new();
            let mut pass_tool_calls = Vec::new();
            let mut pass_ended_with_done = false;

            while let Some(event) = rx.next().await {
                if tx.is_closed() {
                    return;
                }
                match event {
                    InferenceEvent::Token(chunk) => {
                        pass_tokens.push_str(&chunk);
                        if tx.unbounded_send(StreamEvent::Token(chunk)).is_err() {
                            return;
                        }
                    }
                    InferenceEvent::ToolCalls(calls) => {
                        pass_tool_calls.extend(calls);
                    }
                    InferenceEvent::Context(usage) => {
                        if tx.unbounded_send(StreamEvent::Context(usage)).is_err() {
                            return;
                        }
                    }
                    InferenceEvent::Done => {
                        pass_ended_with_done = true;
                        break;
                    }
                    InferenceEvent::Error(err) => {
                        let _ = tx.unbounded_send(StreamEvent::Error(err));
                        return;
                    }
                }
            }
            drop(rx);

            if !pass_ended_with_done {
                return;
            }
            if pass_tool_calls.is_empty() || limit_notified {
                let _ = tx.unbounded_send(StreamEvent::Done);
                return;
            }

            // Phase 3: Normalize tool call IDs, record the assistant tool-call turn, and execute
            // each tool sequentially up to MAX_TOOL_STEPS.
            let preamble = ParsedMessage::strip_thinking(&pass_tokens);
            let normalized_calls: Vec<ToolCall> = pass_tool_calls
                .into_iter()
                .map(|mut call| {
                    if call.id.trim().is_empty() {
                        call.id = format!("call_{next_call_num}");
                        next_call_num += 1;
                    }
                    call
                })
                .collect();

            messages.push(InferenceMessage::Assistant {
                content: preamble.trim().to_string(),
                tool_calls: normalized_calls.clone(),
            });

            let mut emitted_stream_token = false;
            let mut last_tool_idx = None;
            let mut hit_overflow = false;

            for call in normalized_calls {
                if tx.is_closed() {
                    return;
                }
                let tool_content = if tool_steps >= MAX_TOOL_STEPS {
                    hit_overflow = true;
                    OVERFLOW_STEP_LIMIT_MESSAGE.to_string()
                } else {
                    tool_steps += 1;
                    self.run_single_tool_call(
                        &turn_tools,
                        &call,
                        &mut ctx,
                        &mut seen_web_queries,
                        &tx,
                        &mut emitted_stream_token,
                    )
                    .await
                };

                messages.push(InferenceMessage::Tool {
                    tool_call_id: call.id,
                    tool_name: call.name,
                    content: tool_content,
                });
                last_tool_idx = Some(messages.len() - 1);
            }

            // Phase 4: When the step cap is reached, instruct weights to synthesize without
            // mutating `params.tools` (preserving `seq_id = 0` KV prefix reuse), and separate
            // non-empty prose preambles from the next pass.
            if tool_steps >= MAX_TOOL_STEPS {
                if !hit_overflow
                    && let Some(idx) = last_tool_idx
                    && let Some(InferenceMessage::Tool { content, .. }) = messages.get_mut(idx)
                {
                    content.push_str(FINAL_STEP_LIMIT_NOTE);
                }
                limit_notified = true;
            }

            if !emitted_stream_token
                && !preamble.trim().is_empty()
                && !preamble.ends_with('\n')
                && tx
                    .unbounded_send(StreamEvent::Token("\n\n".to_string()))
                    .is_err()
            {
                return;
            }
        }
    }

    /// Executes one enabled [`ToolCall`], enforcing the per-turn duplicate `web_search` guard,
    /// emitting cumulative [`StreamEvent::Sources`] and optional inline stream tokens, and turning
    /// errors into `"Error: ..."` tool responses for graceful recovery.
    async fn run_single_tool_call(
        &self,
        turn_tools: &[Arc<dyn Tool>],
        call: &ToolCall,
        ctx: &mut ToolContext,
        seen_web_queries: &mut HashSet<String>,
        tx: &UnboundedSender<StreamEvent>,
        emitted_stream_token: &mut bool,
    ) -> String {
        let Some(tool) = turn_tools
            .iter()
            .find(|tool| tool.name().eq_ignore_ascii_case(&call.name))
        else {
            return format!("Error: tool `{}` is not enabled for this turn", call.name);
        };

        let is_web_search = call.name.eq_ignore_ascii_case(WEB_SEARCH_TOOL_NAME);
        if is_web_search
            && let Ok(query) = parse_search_query(&call.arguments)
            && !seen_web_queries.insert(normalize_query_key(&query))
        {
            return format!(
                "Duplicate web_search query `{query}` already searched in this turn. \
                 Use the earlier search results or try a different query."
            );
        }

        let sources_before = ctx.sources().len();
        match tool.execute(&call.arguments, ctx, tx).await {
            Ok(output) => {
                // Emit cumulative Sources after source-producing calls (or repeat web searches) so
                // the browser clears live `Reading:` status before the next pass prefills.
                if (ctx.sources().len() > sources_before
                    || (is_web_search && !ctx.sources().is_empty()))
                    && tx
                        .unbounded_send(StreamEvent::Sources(ctx.sources().to_vec()))
                        .is_err()
                {
                    return output.model_content;
                }
                if let Some(token) = output.stream_token
                    && !token.is_empty()
                {
                    *emitted_stream_token = true;
                    let _ = tx.unbounded_send(StreamEvent::Token(token));
                }
                output.model_content
            }
            Err(err) => format!("Error: {err}"),
        }
    }
}

/// Normalizes a search query for per-turn duplicate detection (case-insensitive, collapsed spaces).
fn normalize_query_key(query: &str) -> String {
    query
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase()
}
