use protocol::{
    ChatMessage, ChatRequest, EngineStatus, HealthResponse, Role, StreamEvent, WeightDownloadState,
    WeightRecord, WeightsResponse,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ActivePage {
    #[default]
    Chat,
    Weights,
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
    pub messages: Vec<ChatMessage>,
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

    /// Validates `prompt`, appends the user message and an empty assistant placeholder, marks
    /// `streaming = true`, and returns the outbound [`ChatRequest`].
    ///
    /// Returns `None` without modifying state if a response is already streaming or `prompt` is
    /// blank after trimming.
    pub fn begin_send(&mut self, prompt: &str) -> Option<ChatRequest> {
        if self.streaming {
            return None;
        }
        let trimmed = prompt.trim();
        if trimmed.is_empty() {
            return None;
        }

        self.error = None;
        self.messages.push(ChatMessage {
            role: Role::User,
            content: trimmed.to_string(),
        });
        let request = ChatRequest {
            messages: self.messages.clone(),
        };
        self.messages.push(ChatMessage {
            role: Role::Assistant,
            content: String::new(),
        });
        self.streaming = true;
        Some(request)
    }

    /// Applies one incoming [`StreamEvent`], appending token text to the active assistant message,
    /// ending streaming on [`StreamEvent::Done`], or stopping and recording `error` on
    /// [`StreamEvent::Error`].
    pub fn apply_stream_event(&mut self, event: StreamEvent) {
        match event {
            StreamEvent::Token(chunk) => {
                if let Some(last) = self
                    .messages
                    .last_mut()
                    .filter(|msg| msg.role == Role::Assistant)
                {
                    last.content.push_str(&chunk);
                } else {
                    self.messages.push(ChatMessage {
                        role: Role::Assistant,
                        content: chunk,
                    });
                }
            }
            StreamEvent::Done => {
                self.streaming = false;
            }
            StreamEvent::Error(err) => {
                self.streaming = false;
                self.error = Some(err);
            }
        }
    }

    /// Marks any active response stream as stopped while keeping already-received text visible.
    pub fn stop_streaming(&mut self) {
        self.streaming = false;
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
}
