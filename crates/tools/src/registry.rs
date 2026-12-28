use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use futures::{
    Stream, StreamExt,
    channel::mpsc::{self, UnboundedReceiver, UnboundedSender},
};
use protocol::{ChatMessage, GenerationParams, StreamEvent};
use research::ResearchClient;
use tokio::task::JoinHandle;

use crate::{
    error::ToolError,
    interface::{Tool, ToolCall, ToolOutput},
    prompt::ToolPrompt,
    web_search::WebSearchTool,
};

const MAX_INITIAL_CALLS: usize = 2;

/// Cancellable [`StreamEvent`] stream returned by [`ToolRegistry::run_chat`].
///
/// Dropping this stream immediately closes the channel and aborts the background tool-routing
/// task, which drops any active inner inference stream before the next token arrives.
pub struct ToolChatStream {
    rx: UnboundedReceiver<StreamEvent>,
    task: JoinHandle<()>,
}

impl Stream for ToolChatStream {
    type Item = StreamEvent;

    /// Polls the next [`StreamEvent`] produced by the tool-routing pipeline.
    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        Pin::new(&mut self.rx).poll_next(cx)
    }
}

impl Drop for ToolChatStream {
    /// Closes the event receiver and aborts the pipeline task immediately so inner inference
    /// streams and in-flight tool fetches stop without waiting for another event.
    fn drop(&mut self) {
        self.rx.close();
        self.task.abort();
    }
}

/// Registry of available LLM [`Tool`] implementations and multi-step tool-calling chat runner.
#[derive(Default)]
pub struct ToolRegistry {
    tools: Vec<Arc<dyn Tool>>,
}

impl ToolRegistry {
    /// Creates an empty [`ToolRegistry`] with no registered tools.
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates a [`ToolRegistry`] preloaded with the default DuckDuckGo [`WebSearchTool`].
    pub fn with_default_web_research() -> Self {
        Self::with_web_research(Arc::new(ResearchClient::default()))
    }

    /// Creates a [`ToolRegistry`] preloaded with [`WebSearchTool`] backed by `research`.
    pub fn with_web_research(research: Arc<ResearchClient>) -> Self {
        let mut registry = Self::new();
        registry.register(Arc::new(WebSearchTool::new(research)));
        registry
    }

    /// Registers `tool`, replacing any existing tool with the same [`Tool::name`].
    pub fn register(&mut self, tool: Arc<dyn Tool>) {
        if let Some(slot) = self.tools.iter_mut().find(|t| t.name() == tool.name()) {
            *slot = tool;
        } else {
            self.tools.push(tool);
        }
    }

    /// Returns `(name, description)` metadata for every registered tool in registration order.
    pub fn list(&self) -> Vec<(&'static str, &'static str)> {
        self.tools
            .iter()
            .map(|tool| (tool.name(), tool.description()))
            .collect()
    }

    /// Executes a single [`ToolCall`] against the matching registered tool.
    ///
    /// # Errors
    /// Returns [`ToolError::NotFound`] if no tool with `call.name` is registered, or propagates
    /// any [`ToolError`] from [`Tool::execute`].
    pub async fn execute(
        &self,
        call: &ToolCall,
        status_tx: &UnboundedSender<StreamEvent>,
    ) -> Result<ToolOutput, ToolError> {
        let tool = self
            .tools
            .iter()
            .find(|t| t.name().eq_ignore_ascii_case(&call.name))
            .ok_or_else(|| ToolError::NotFound(format!("unknown tool `{}`", call.name)))?;
        tool.execute(&call.argument, status_tx).await
    }

    /// Runs a chat turn with registered tools available on demand, returning a cancellable
    /// [`ToolChatStream`].
    ///
    /// When no tools are registered or the model declines to call any tool, streams the direct
    /// chat reply without invoking tools. Dropping the returned stream cancels in-flight tool
    /// execution and inner inference streams immediately, even while waiting during prompt prefill.
    pub fn run_chat<F>(
        self: &Arc<Self>,
        history: Vec<ChatMessage>,
        params: GenerationParams,
        stream_chat: F,
    ) -> ToolChatStream
    where
        F: Fn(Vec<ChatMessage>, GenerationParams) -> Result<UnboundedReceiver<StreamEvent>, String>
            + Send
            + Sync
            + 'static,
    {
        let (tx, rx) = mpsc::unbounded();
        let registry = Arc::clone(self);
        let task = tokio::spawn(async move {
            registry
                .execute_chat_pipeline(history, params, stream_chat, tx)
                .await;
        });
        ToolChatStream { rx, task }
    }

    /// Executes tool routing, optional tool calls + follow-up check, source emission, and final
    /// reply streaming.
    async fn execute_chat_pipeline<F>(
        &self,
        history: Vec<ChatMessage>,
        params: GenerationParams,
        stream_chat: F,
        tx: UnboundedSender<StreamEvent>,
    ) where
        F: Fn(Vec<ChatMessage>, GenerationParams) -> Result<UnboundedReceiver<StreamEvent>, String>
            + Send
            + Sync
            + 'static,
    {
        if self.tools.is_empty() {
            forward_stream(stream_chat(history, params), &tx).await;
            return;
        }

        let tool_specs = self.list();
        let allowed_names: Vec<&str> = tool_specs.iter().map(|(name, _)| *name).collect();
        let router_params = GenerationParams {
            temperature: 0.1,
            top_p: 0.9,
            system_prompt: None,
            enable_thinking: false,
            enable_python: false,
            context_length: params.context_length,
            max_output_tokens: Some(128),
            kv_cache_quant: params.kv_cache_quant,
            cache_prompt: false,
        };

        // Phase 1: Ask the model whether any registered tool is needed for this turn.
        let decision_prompt = ToolPrompt::decision_messages(&history, &tool_specs);
        let decision_raw =
            collect_model_output(&stream_chat, decision_prompt, router_params.clone(), &tx)
                .await
                .unwrap_or_default();
        if tx.is_closed() {
            return;
        }

        let initial_calls =
            ToolPrompt::parse_calls(&decision_raw, &allowed_names, &[], MAX_INITIAL_CALLS);
        if initial_calls.is_empty() {
            forward_stream(stream_chat(history, params), &tx).await;
            return;
        }

        // Phase 2: Execute initial tool calls and collect outputs or surface an error if all fail.
        let mut executed_calls = Vec::new();
        let mut outputs = Vec::new();
        let mut errors = Vec::new();

        for call in initial_calls {
            if tx.is_closed() {
                return;
            }
            match self.execute(&call, &tx).await {
                Ok(output) => outputs.push(output),
                Err(err) => errors.push(err.to_string()),
            }
            executed_calls.push(call);
        }

        if outputs.is_empty() {
            let reason = errors
                .into_iter()
                .next()
                .unwrap_or_else(|| "Tool execution returned no results.".to_string());
            let _ = tx.unbounded_send(StreamEvent::Error(format!("Tool failed: {reason}")));
            return;
        }

        // Phase 3: Allow one targeted follow-up tool call when evidence is still incomplete.
        let summary = outputs
            .iter()
            .map(|o| o.summary.as_str())
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        let followup_prompt = ToolPrompt::followup_messages(&history, &tool_specs, &summary);
        if let Some(followup_raw) =
            collect_model_output(&stream_chat, followup_prompt, router_params, &tx).await
        {
            if tx.is_closed() {
                return;
            }
            let followup_calls =
                ToolPrompt::parse_calls(&followup_raw, &allowed_names, &executed_calls, 1);
            for call in followup_calls {
                if tx.is_closed() {
                    return;
                }
                if let Ok(output) = self.execute(&call, &tx).await {
                    outputs.push(output);
                }
            }
        }

        // Phase 4: Build grounded messages, emit cited sources, and stream the final answer.
        let (grounded_messages, sources) = ToolPrompt::build_grounded_messages(&history, &outputs);
        if !sources.is_empty() && tx.unbounded_send(StreamEvent::Sources(sources)).is_err() {
            return;
        }

        forward_stream(stream_chat(grounded_messages, params), &tx).await;
    }
}

/// Forwards all [`StreamEvent`] items from an inference stream (or startup error) to `tx`.
async fn forward_stream(
    result: Result<UnboundedReceiver<StreamEvent>, String>,
    tx: &UnboundedSender<StreamEvent>,
) {
    let mut rx = match result {
        Ok(rx) => rx,
        Err(message) => {
            let _ = tx.unbounded_send(StreamEvent::Error(message));
            return;
        }
    };
    while let Some(event) = rx.next().await {
        if tx.unbounded_send(event).is_err() {
            break;
        }
    }
}

/// Runs a short internal model call (for tool routing or follow-up checks) and collects its text.
async fn collect_model_output<F>(
    stream_chat: &F,
    messages: Vec<ChatMessage>,
    params: GenerationParams,
    outer_tx: &UnboundedSender<StreamEvent>,
) -> Option<String>
where
    F: Fn(Vec<ChatMessage>, GenerationParams) -> Result<UnboundedReceiver<StreamEvent>, String>,
{
    let mut rx = stream_chat(messages, params).ok()?;
    let mut acc = String::new();
    while let Some(event) = rx.next().await {
        if outer_tx.is_closed() {
            return None;
        }
        match event {
            StreamEvent::Token(chunk) => acc.push_str(&chunk),
            StreamEvent::Done => break,
            StreamEvent::Error(_) => return None,
            StreamEvent::ResearchStatus(_) | StreamEvent::Sources(_) | StreamEvent::Context(_) => {}
        }
    }
    Some(acc)
}
