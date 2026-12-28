//! Target-agnostic wire contract shared between the `localchat` server (`api`, `storage`, `weights`,
//! `inference`, `research`, `tools`, `sandbox`) and its browser client.
//!
//! Exports JSON DTOs for attachments, chat, health, weights, research, settings, conversation,
//! tools, sandbox, local MCP servers, and OpenAI-compatible endpoints, plus the [`sse`]
//! line-parsing module.

mod attachments;
mod chat;
mod export;
mod mcp;
mod openai;
mod research;
mod sandbox;
pub mod sse;
mod storage;
mod thinking;
mod tools;
mod validate;
mod weights;

pub use attachments::{
    ATTACHMENT_MAX_EXTRACTED_BYTES, ATTACHMENT_MAX_FILENAME_CHARS,
    ATTACHMENT_MAX_FILES_PER_MESSAGE, ATTACHMENT_MAX_IMAGE_PIXELS, ATTACHMENT_MAX_IMAGE_SIDE_PX,
    ATTACHMENT_MAX_IMAGE_UPLOAD_BYTES, ATTACHMENT_MAX_PDF_PAGES, ATTACHMENT_MAX_PDF_UPLOAD_BYTES,
    ATTACHMENT_MAX_TEXT_UPLOAD_BYTES, ATTACHMENT_MAX_TOTAL_EXTRACTED_BYTES,
    ATTACHMENT_MAX_TOTAL_IMAGE_BYTES, ATTACHMENT_SANDBOX_DIR, AttachmentDetail, AttachmentKind,
    AttachmentSummary,
};
pub use chat::{
    ChatMessage, ChatRequest, ContextUsage, EngineStatus, HealthResponse, Role, StreamEvent,
    WeightHealthResponse,
};
pub use export::{
    ConversationExporter, ExportConversationQuery, ExportFormat, ExportMode, ExportedConversation,
    ReplySegment,
};
pub use mcp::{
    CreateMcpServerRequest, MCP_CALL_CLOSE_TAG, MCP_CALL_OPEN_TAG, MCP_DEFAULT_TIMEOUT_SECS,
    MCP_MAX_ACTIVE_TOOLS, MCP_MAX_ARG_BYTES, MCP_MAX_ARGS, MCP_MAX_COMMAND_BYTES,
    MCP_MAX_CWD_BYTES, MCP_MAX_ENV_VALUE_BYTES, MCP_MAX_ENV_VARS, MCP_MAX_SERVERS,
    MCP_MAX_TIMEOUT_SECS, MCP_MIN_TIMEOUT_SECS, MCP_SERVER_NAME_MAX_CHARS, McpCallRecord,
    McpCallStatus, McpEnvPatch, McpServerStatus, McpServerView, McpToolInfo, ToolActivityStatus,
    UpdateMcpServerRequest,
};
pub use openai::{
    OPENAI_MAX_STOP_SEQUENCES, OpenAiAssistantMessage, OpenAiChatChoice, OpenAiChatChunkChoice,
    OpenAiChatCompletionChunk, OpenAiChatCompletionRequest, OpenAiChatCompletionResponse,
    OpenAiChatDelta, OpenAiChatMessage, OpenAiChatRole, OpenAiContentPart, OpenAiErrorBody,
    OpenAiErrorResponse, OpenAiFunctionCall, OpenAiFunctionCallDelta, OpenAiMessageContent,
    OpenAiModelListResponse, OpenAiModelObject, OpenAiStop, OpenAiStreamOptions, OpenAiTool,
    OpenAiToolCall, OpenAiToolCallDelta, OpenAiToolChoice, OpenAiToolFunction, OpenAiUsage,
};
pub use research::{ResearchPhase, ResearchStatus, WebSource};
pub use sandbox::{
    PYTHON_RUN_CLOSE_TAG, PYTHON_RUN_OPEN_TAG, PythonRunRecord, SANDBOX_DEFAULT_TIMEOUT_MS,
    SANDBOX_MAX_CODE_BYTES, SANDBOX_MAX_TIMEOUT_MS, SANDBOX_MIN_TIMEOUT_MS, SandboxLanguage,
    SandboxRunRequest, SandboxRunResponse, SandboxRunStatus,
};
pub use storage::{
    CONTEXT_LENGTH_MAX, CONTEXT_LENGTH_MIN, CONVERSATION_SEARCH_DEFAULT_LIMIT,
    CONVERSATION_SEARCH_MAX_LIMIT, CONVERSATION_SEARCH_MAX_QUERY_CHARS, Conversation,
    ConversationSearchHit, ConversationSearchMatchKind, ConversationSearchResponse,
    ConversationSummary, CreateConversationRequest, CreatePromptPresetRequest,
    DEFAULT_CONTEXT_LENGTH, DEFAULT_CONVERSATION_TITLE, DEFAULT_ENABLE_PYTHON,
    DEFAULT_ENABLE_THINKING, DEFAULT_ENABLE_WEB_SEARCH, DEFAULT_MAX_OUTPUT_TOKENS,
    DEFAULT_OPENAI_API_ENABLED, DEFAULT_OPENAI_API_REQUIRE_KEY, DEFAULT_TEMPERATURE, DEFAULT_TOP_P,
    EditConversationMessageRequest, ForkConversationRequest, GenerationParams,
    IDLE_UNLOAD_MINUTES_MAX, IDLE_UNLOAD_MINUTES_MIN, KvCacheQuant, MAX_OUTPUT_TOKENS_MAX,
    MAX_OUTPUT_TOKENS_MIN, PROMPT_PRESET_NAME_MAX_CHARS, PromptPreset, RegenerateReplyRequest,
    SearchConversationsQuery, SearchTextSpan, SendConversationMessageRequest, Settings,
    SettingsPatch, StoredMessage, TEMPERATURE_MAX, TEMPERATURE_MIN, TOP_P_MAX, TOP_P_MIN,
    UpdateConversationRequest, UpdatePromptPresetRequest,
};
pub use thinking::{ParsedMessage, THINK_CLOSE_TAG, THINK_OPEN_TAG};
pub use tools::{
    InferenceEvent, InferenceImage, InferenceMessage, PYTHON_TOOL_NAME, TOOL_CALL_CLOSE_TAG,
    TOOL_CALL_OPEN_TAG, ToolCall, ToolDefinition, WEB_SEARCH_TOOL_NAME,
};
pub use weights::{
    DownloadHubVisionRequest, DownloadHubWeightRequest, HostMemory, HubAuxiliaryFile,
    HubAuxiliaryRole, HubWeightCard, HubWeightFilesResponse, HubWeightRepo,
    HubWeightSearchResponse, HubWeightSort, HubWeightVariant, LinkLocalWeightRequest,
    LinkedLocalWeight, MemoryFit, MemoryFitLevel, MemoryKind, VisionSidecar, WeightDownloadState,
    WeightRecord, WeightSource, WeightVariant, WeightsFormat, WeightsResponse,
};
