use protocol::{
    Conversation, ConversationSummary, DEFAULT_ENABLE_THINKING, DEFAULT_TEMPERATURE, DEFAULT_TOP_P,
    EngineStatus, HealthResponse, Role, SendConversationMessageRequest, Settings, SettingsPatch,
    StreamEvent, WeightDownloadState, WeightRecord, WeightsResponse,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ActivePage {
    #[default]
    Chat,
    Weights,
    Settings,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisplayMessage {
    pub role: Role,
    pub content: String,
    pub weights_name: Option<String>,
    pub thinking_expanded: bool,
}

/// Tail preview of an assistant thinking block capped to the last few visual lines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThinkingPreview {
    /// Preview text to display (prefixed with `"… "` when earlier lines were omitted).
    pub text: String,
    /// `true` when earlier lines were omitted so expanding reveals the full thinking text.
    pub truncated: bool,
}

/// Returns at most the last `max_lines` soft-wrapped lines of `thinking` using `max_chars_per_line`
/// as the per-line character budget, prefixing `"… "` when earlier lines are omitted.
pub fn thinking_tail_preview(
    thinking: &str,
    max_lines: usize,
    max_chars_per_line: usize,
) -> ThinkingPreview {
    let trimmed = thinking.trim();
    if trimmed.is_empty() || max_lines == 0 || max_chars_per_line == 0 {
        return ThinkingPreview {
            text: trimmed.to_string(),
            truncated: false,
        };
    }

    // Wrap each explicit line into `(paragraph_index, wrapped_line)` segments using Unicode char counts.
    let mut wrapped: Vec<(usize, String)> = Vec::new();
    for (para_idx, raw_line) in trimmed.lines().enumerate() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        let mut current = String::new();
        let mut current_len = 0usize;

        for word in line.split_whitespace() {
            let word_len = word.chars().count();
            if word_len > max_chars_per_line {
                if !current.is_empty() {
                    wrapped.push((para_idx, std::mem::take(&mut current)));
                    current_len = 0;
                }
                let mut chunk = String::new();
                let mut chunk_len = 0usize;
                for ch in word.chars() {
                    if chunk_len == max_chars_per_line {
                        wrapped.push((para_idx, std::mem::take(&mut chunk)));
                        chunk_len = 0;
                    }
                    chunk.push(ch);
                    chunk_len += 1;
                }
                if !chunk.is_empty() {
                    current = chunk;
                    current_len = chunk_len;
                }
                continue;
            }

            if current.is_empty() {
                current.push_str(word);
                current_len = word_len;
            } else if current_len + 1 + word_len <= max_chars_per_line {
                current.push(' ');
                current.push_str(word);
                current_len += 1 + word_len;
            } else {
                wrapped.push((para_idx, std::mem::take(&mut current)));
                current.push_str(word);
                current_len = word_len;
            }
        }
        if !current.is_empty() {
            wrapped.push((para_idx, current));
        }
    }

    if wrapped.len() <= max_lines {
        return ThinkingPreview {
            text: trimmed.to_string(),
            truncated: false,
        };
    }

    // Keep only the trailing `max_lines` wrapped segments, joining same-paragraph lines with spaces
    // so GPUI soft-wraps smoothly and preserving explicit paragraph breaks with `\n`.
    let tail = &wrapped[wrapped.len() - max_lines..];
    let mut out = String::from("… ");
    for (idx, (para_idx, segment)) in tail.iter().enumerate() {
        if idx > 0 {
            if tail[idx - 1].0 == *para_idx {
                out.push(' ');
            } else {
                out.push('\n');
            }
        }
        out.push_str(segment);
    }

    ThinkingPreview {
        text: out,
        truncated: true,
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WeightsState {
    pub weights_dir: String,
    pub weights: Vec<WeightRecord>,
    pub loaded: bool,
    pub switching_weight_id: Option<String>,
    pub error: Option<String>,
}

impl WeightsState {
    /// Applies a `GET /api/weights` or mutation response to state, clearing `error` on success or
    /// storing the failure message in `error` while preserving any previously loaded list.
    pub fn apply_response(&mut self, result: Result<WeightsResponse, String>) {
        match result {
            Ok(resp) => {
                self.weights_dir = resp.weights_dir;
                self.weights = resp.weights;
                self.loaded = true;
                self.error = None;
            }
            Err(err) => {
                self.error = Some(err);
            }
        }
    }

    /// Returns `true` if at least one weights entry in the catalog is currently downloading.
    pub fn has_active_downloads(&self) -> bool {
        self.weights
            .iter()
            .any(|weight| matches!(weight.download, WeightDownloadState::Downloading { .. }))
    }

    /// Finds the display name and cached status for `weight_id` from the loaded catalog.
    pub fn describe_weight(&self, weight_id: &str) -> Option<(String, bool)> {
        self.weights.iter().find(|w| w.id == weight_id).map(|w| {
            let cached = matches!(w.download, WeightDownloadState::Downloaded { .. });
            (w.name.clone(), cached)
        })
    }
}

/// Formats a byte count into a compact human-readable binary unit (`B`, `KB`, `MB`, or `GB`).
pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;

    let value = bytes as f64;
    if value >= GB {
        format!("{:.1} GB", value / GB)
    } else if value >= MB {
        format!("{:.0} MB", value / MB)
    } else if value >= KB {
        format!("{:.0} KB", value / KB)
    } else {
        format!("{bytes} B")
    }
}

/// Formats a transfer rate in bytes per second into a compact string (`B/s`, `KB/s`, or `MB/s`).
pub fn format_speed(bytes_per_sec: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;

    let value = bytes_per_sec as f64;
    if value >= MB {
        format!("{:.1} MB/s", value / MB)
    } else if value >= KB {
        format!("{:.0} KB/s", value / KB)
    } else {
        format!("{bytes_per_sec} B/s")
    }
}

/// Computes a clamped `[0.0, 1.0]` download progress ratio using `total_bytes` or `fallback_total`.
///
/// Returns `0.0` when the resolved total byte count is zero to avoid division by zero.
pub fn download_progress_ratio(
    downloaded_bytes: u64,
    total_bytes: Option<u64>,
    fallback_total: u64,
) -> f32 {
    let total = total_bytes.unwrap_or(fallback_total);
    if total == 0 {
        return 0.0;
    }
    (downloaded_bytes as f64 / total as f64).clamp(0.0, 1.0) as f32
}

/// Converts [`download_progress_ratio`] into a rounded integer percentage in `0..=100`.
pub fn download_progress_percent(
    downloaded_bytes: u64,
    total_bytes: Option<u64>,
    fallback_total: u64,
) -> u8 {
    (download_progress_ratio(downloaded_bytes, total_bytes, fallback_total) * 100.0).round() as u8
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnectionState {
    Checking,
    NoWeights,
    Loading { weights_name: String },
    Ready { weights_name: String },
    Offline { reason: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatState {
    pub connection: ConnectionState,
    pub messages: Vec<DisplayMessage>,
    pub streaming: bool,
    pub error: Option<String>,
}

impl Default for ChatState {
    /// Creates an empty [`ChatState`] initialized to [`ConnectionState::Checking`].
    fn default() -> Self {
        Self {
            connection: ConnectionState::Checking,
            messages: Vec::new(),
            streaming: false,
            error: None,
        }
    }
}

impl ChatState {
    /// Updates [`ChatState::connection`] from a `GET /api/health` result using the typed
    /// [`EngineStatus`] variant rather than string matching.
    pub fn apply_health(&mut self, health: Result<HealthResponse, String>) {
        match health {
            Ok(resp) => match resp.status {
                EngineStatus::Ready => {
                    self.connection = ConnectionState::Ready {
                        weights_name: resp.weights_name,
                    };
                }
                EngineStatus::Loading => {
                    self.connection = ConnectionState::Loading {
                        weights_name: resp.weights_name,
                    };
                }
                EngineStatus::Unloaded => {
                    self.connection = ConnectionState::NoWeights;
                }
                EngineStatus::Failed => {
                    self.connection = ConnectionState::Offline {
                        reason: resp
                            .error
                            .unwrap_or_else(|| "Inference engine not ready".to_string()),
                    };
                }
            },
            Err(reason) => {
                self.connection = ConnectionState::Offline { reason };
            }
        }
    }

    /// Hydrates the active thread messages from a backend [`Conversation`], stopping any prior
    /// streaming flags and clearing stale errors.
    pub fn hydrate_conversation(&mut self, conversation: &Conversation) {
        self.messages = conversation
            .messages
            .iter()
            .map(|msg| DisplayMessage {
                role: msg.role.clone(),
                content: msg.content.clone(),
                weights_name: msg.weights_name.clone(),
                thinking_expanded: false,
            })
            .collect();
        self.streaming = false;
        self.error = None;
    }

    /// Toggles between the compact tail preview and the full thinking text for message `index`.
    pub fn toggle_message_thinking(&mut self, index: usize) {
        if let Some(msg) = self.messages.get_mut(index) {
            msg.thinking_expanded = !msg.thinking_expanded;
        }
    }

    /// Validates `prompt`, appends the user message and an empty assistant placeholder carrying
    /// the currently active weights label, marks `streaming = true`, and returns the outbound
    /// [`SendConversationMessageRequest`].
    ///
    /// Returns `None` without modifying state if a response is already streaming or `prompt` is
    /// blank after trimming.
    pub fn begin_send(&mut self, prompt: &str) -> Option<SendConversationMessageRequest> {
        // Ignore concurrent sends while streaming or blank/whitespace-only prompts.
        if self.streaming {
            return None;
        }
        let trimmed = prompt.trim();
        if trimmed.is_empty() {
            return None;
        }

        // Append optimistic user message plus empty assistant placeholder tagged with active weights.
        let active_weights = match &self.connection {
            ConnectionState::Ready { weights_name } => Some(weights_name.clone()),
            _ => None,
        };

        self.error = None;
        self.messages.push(DisplayMessage {
            role: Role::User,
            content: trimmed.to_string(),
            weights_name: None,
            thinking_expanded: false,
        });
        self.messages.push(DisplayMessage {
            role: Role::Assistant,
            content: String::new(),
            weights_name: active_weights,
            thinking_expanded: false,
        });
        self.streaming = true;
        Some(SendConversationMessageRequest {
            content: trimmed.to_string(),
        })
    }

    /// Applies one incoming [`StreamEvent`], appending token text to the active assistant message,
    /// ending streaming on [`StreamEvent::Done`], or stopping and recording `error` on
    /// [`StreamEvent::Error`].
    pub fn apply_stream_event(&mut self, event: StreamEvent) {
        match event {
            StreamEvent::Token(chunk) => {
                // Append token chunk to the active assistant placeholder, creating one if absent.
                if let Some(last) = self
                    .messages
                    .last_mut()
                    .filter(|msg| msg.role == Role::Assistant)
                {
                    last.content.push_str(&chunk);
                } else {
                    self.messages.push(DisplayMessage {
                        role: Role::Assistant,
                        content: chunk,
                        weights_name: None,
                        thinking_expanded: false,
                    });
                }
            }
            StreamEvent::Done => {
                self.streaming = false;
            }
            StreamEvent::Error(err) => {
                // Stop streaming and drop any empty assistant placeholder so errors show cleanly.
                self.streaming = false;
                if self
                    .messages
                    .last()
                    .is_some_and(|msg| msg.role == Role::Assistant && msg.content.is_empty())
                {
                    self.messages.pop();
                }
                self.error = Some(err);
            }
        }
    }

    /// Marks any active response stream as stopped while keeping already-received text visible.
    pub fn stop_streaming(&mut self) {
        self.streaming = false;
        if self
            .messages
            .last()
            .is_some_and(|msg| msg.role == Role::Assistant && msg.content.is_empty())
        {
            self.messages.pop();
        }
    }

    /// Clears all conversation messages, stops streaming state, and clears any displayed error.
    pub fn clear(&mut self) {
        self.messages.clear();
        self.streaming = false;
        self.error = None;
    }

    /// Returns the concise status badge label rendered in the top bar for the current connection state.
    pub fn status_label(&self) -> String {
        match &self.connection {
            ConnectionState::Checking => "Checking backend...".to_string(),
            ConnectionState::NoWeights => "No weights loaded".to_string(),
            ConnectionState::Loading { .. } => "Loading weights...".to_string(),
            ConnectionState::Ready { weights_name } => format!("{weights_name} · Ready"),
            ConnectionState::Offline { .. } => "Backend offline".to_string(),
        }
    }

    /// Returns a compact status label suitable for narrow viewports (`< 560 px`).
    pub fn compact_status_label(&self) -> &'static str {
        match &self.connection {
            ConnectionState::Checking => "Checking",
            ConnectionState::NoWeights => "Unloaded",
            ConnectionState::Loading { .. } => "Loading",
            ConnectionState::Ready { .. } => "Ready",
            ConnectionState::Offline { .. } => "Offline",
        }
    }
}

/// Target-independent state for the collapsible conversation history sidebar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConversationsState {
    pub items: Vec<ConversationSummary>,
    pub active_id: Option<String>,
    pub loaded: bool,
    pub sidebar_open: bool,
    pub renaming_id: Option<String>,
    pub error: Option<String>,
}

impl Default for ConversationsState {
    /// Initializes an empty [`ConversationsState`] with the desktop sidebar open by default.
    fn default() -> Self {
        Self {
            items: Vec::new(),
            active_id: None,
            loaded: false,
            sidebar_open: true,
            renaming_id: None,
            error: None,
        }
    }
}

impl ConversationsState {
    /// Applies a `GET /api/conversations` result, preserving existing items on error.
    pub fn apply_list(&mut self, result: Result<Vec<ConversationSummary>, String>) {
        match result {
            Ok(items) => {
                self.items = items;
                self.loaded = true;
                self.error = None;
                if let Some(active) = &self.active_id
                    && !self.items.iter().any(|item| &item.id == active)
                {
                    self.active_id = None;
                }
            }
            Err(err) => {
                self.error = Some(err);
            }
        }
    }

    /// Inserts or updates a conversation summary from a full [`Conversation`] and keeps list order
    /// sorted by `updated_at` descending.
    pub fn upsert_conversation(&mut self, conversation: &Conversation) {
        let summary = ConversationSummary {
            id: conversation.id.clone(),
            title: conversation.title.clone(),
            weight_id: conversation.weight_id.clone(),
            message_count: conversation.messages.len() as u64,
            created_at: conversation.created_at,
            updated_at: conversation.updated_at,
        };
        if let Some(existing) = self.items.iter_mut().find(|item| item.id == summary.id) {
            *existing = summary;
        } else {
            self.items.push(summary);
        }
        self.items.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        self.loaded = true;
    }

    /// Removes conversation `id` from the cached sidebar list and clears `active_id` /
    /// `renaming_id` if they pointed to it.
    pub fn remove(&mut self, id: &str) {
        self.items.retain(|item| item.id != id);
        if self.active_id.as_deref() == Some(id) {
            self.active_id = None;
        }
        if self.renaming_id.as_deref() == Some(id) {
            self.renaming_id = None;
        }
    }

    /// Returns the active conversation's display title, or `"New chat"` when none is active.
    pub fn active_title(&self) -> String {
        self.active_id
            .as_deref()
            .and_then(|id| self.items.iter().find(|item| item.id == id))
            .map(|item| item.title.clone())
            .unwrap_or_else(|| "New chat".to_string())
    }

    /// Groups saved conversations into `"Today"`, `"Yesterday"`, and `"Earlier"` buckets relative
    /// to `now_ms` (Unix epoch milliseconds), omitting empty buckets.
    pub fn grouped_items(&self, now_ms: i64) -> Vec<(&'static str, Vec<&ConversationSummary>)> {
        // Compute UTC midnight boundaries for Today and Yesterday relative to now_ms.
        const DAY_MS: i64 = 86_400_000;
        let today_start = now_ms - now_ms.rem_euclid(DAY_MS);
        let yesterday_start = today_start - DAY_MS;

        // Partition summaries into timeframe buckets while preserving updated_at order.
        let mut today = Vec::new();
        let mut yesterday = Vec::new();
        let mut earlier = Vec::new();

        for item in &self.items {
            if item.updated_at >= today_start {
                today.push(item);
            } else if item.updated_at >= yesterday_start {
                yesterday.push(item);
            } else {
                earlier.push(item);
            }
        }

        // Return only non-empty buckets in display order.
        let mut groups = Vec::new();
        if !today.is_empty() {
            groups.push(("Today", today));
        }
        if !yesterday.is_empty() {
            groups.push(("Yesterday", yesterday));
        }
        if !earlier.is_empty() {
            groups.push(("Earlier", earlier));
        }
        groups
    }
}

/// Target-independent state for the Settings page draft form and persisted backend settings.
#[derive(Debug, Clone, PartialEq)]
pub struct SettingsState {
    pub saved: Option<Settings>,
    pub loaded: bool,
    pub auto_load_last_weights: bool,
    pub temperature: f32,
    pub top_p: f32,
    pub enable_thinking: bool,
    pub dirty: bool,
    pub saving: bool,
    pub just_saved: bool,
    pub error: Option<String>,
}

impl Default for SettingsState {
    /// Initializes [`SettingsState`] with default local inference sampling values before the first
    /// `GET /api/settings` response arrives.
    fn default() -> Self {
        Self {
            saved: None,
            loaded: false,
            auto_load_last_weights: true,
            temperature: DEFAULT_TEMPERATURE,
            top_p: DEFAULT_TOP_P,
            enable_thinking: DEFAULT_ENABLE_THINKING,
            dirty: false,
            saving: false,
            just_saved: false,
            error: None,
        }
    }
}

impl SettingsState {
    /// Hydrates form state from a `GET /api/settings` or `PATCH /api/settings` result.
    pub fn apply_response(&mut self, result: Result<Settings, String>, from_save: bool) {
        self.saving = false;
        match result {
            Ok(settings) => {
                self.auto_load_last_weights = settings.auto_load_last_weights;
                self.temperature = round_two_decimals(settings.temperature);
                self.top_p = round_two_decimals(settings.top_p);
                self.enable_thinking = settings.enable_thinking;
                self.saved = Some(settings);
                self.loaded = true;
                self.dirty = false;
                self.just_saved = from_save;
                self.error = None;
            }
            Err(err) => {
                self.just_saved = false;
                self.error = Some(err);
            }
        }
    }

    /// Toggles `auto_load_last_weights` in the editable draft and clears the saved indicator.
    pub fn toggle_auto_load(&mut self) {
        self.auto_load_last_weights = !self.auto_load_last_weights;
        self.dirty = true;
        self.just_saved = false;
    }

    /// Toggles `enable_thinking` in the editable draft and clears the saved indicator.
    pub fn toggle_enable_thinking(&mut self) {
        self.enable_thinking = !self.enable_thinking;
        self.dirty = true;
        self.just_saved = false;
    }

    /// Adjusts `temperature` by `delta`, clamping to `0.0..=2.0` rounded to two decimal places.
    pub fn step_temperature(&mut self, delta: f32) {
        self.temperature = round_two_decimals((self.temperature + delta).clamp(0.0, 2.0));
        self.dirty = true;
        self.just_saved = false;
    }

    /// Adjusts `top_p` by `delta`, clamping to `0.1..=1.0` rounded to two decimal places.
    pub fn step_top_p(&mut self, delta: f32) {
        self.top_p = round_two_decimals((self.top_p + delta).clamp(0.1, 1.0));
        self.dirty = true;
        self.just_saved = false;
    }

    /// Resets editable generation defaults back to `temperature = 0.70`, `top_p = 0.90`,
    /// `enable_thinking = true`, and `auto_load_last_weights = true`.
    pub fn reset_defaults(&mut self) {
        self.auto_load_last_weights = true;
        self.temperature = DEFAULT_TEMPERATURE;
        self.top_p = DEFAULT_TOP_P;
        self.enable_thinking = DEFAULT_ENABLE_THINKING;
        self.dirty = true;
        self.just_saved = false;
    }

    /// Builds a [`SettingsPatch`] from the current form draft and `system_prompt_text`.
    pub fn build_patch(&self, system_prompt_text: &str) -> SettingsPatch {
        let trimmed = system_prompt_text.trim();
        let system_prompt = if trimmed.is_empty() {
            Some(None)
        } else {
            Some(Some(trimmed.to_string()))
        };
        SettingsPatch {
            auto_load_last_weights: Some(self.auto_load_last_weights),
            system_prompt,
            temperature: Some(self.temperature),
            top_p: Some(self.top_p),
            enable_thinking: Some(self.enable_thinking),
            ..Default::default()
        }
    }
}

/// Returns current wall-clock time in Unix epoch milliseconds across native and WebAssembly targets.
pub fn current_unix_ms() -> i64 {
    #[cfg(target_family = "wasm")]
    {
        js_sys::Date::now() as i64
    }
    #[cfg(not(target_family = "wasm"))]
    {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
            .unwrap_or(0)
    }
}

/// Rounds a floating-point sampling value to two decimal places to avoid IEEE-754 stepper drift.
fn round_two_decimals(value: f32) -> f32 {
    (value * 100.0).round() / 100.0
}
