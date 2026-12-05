use protocol::{
    Conversation, EngineStatus, Role, SendConversationMessageRequest, StreamEvent,
    WeightHealthResponse,
};

/// One chat turn displayed in the active conversation thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisplayMessage {
    pub role: Role,
    pub content: String,
    pub weights_name: Option<String>,
    pub thinking_expanded: bool,
}

/// Live connection and loaded-weights status reported by `GET /api/weights/status`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnectionState {
    Checking,
    NoWeights,
    Loading {
        weights_name: String,
    },
    Ready {
        weights_name: String,
    },
    LoadFailed {
        weights_name: String,
        reason: String,
    },
    Offline {
        reason: String,
    },
}

/// Loaded or loading weights summary shown directly under the chat composer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComposerWeightsLabel {
    pub text: String,
    pub ready: bool,
}

/// Target-independent state for the active chat thread, streaming flag, and weights readiness.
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
    /// Updates [`ChatState::connection`] from a `GET /api/weights/status` result using the typed
    /// [`EngineStatus`] variant, keeping load failures distinct from an offline backend.
    pub fn apply_weights_status(&mut self, status: Result<WeightHealthResponse, String>) {
        self.connection = match status {
            Ok(resp) => match resp.status {
                EngineStatus::Ready => ConnectionState::Ready {
                    weights_name: resp.weights_name,
                },
                EngineStatus::Loading => ConnectionState::Loading {
                    weights_name: resp.weights_name,
                },
                EngineStatus::Unloaded => ConnectionState::NoWeights,
                EngineStatus::Failed => ConnectionState::LoadFailed {
                    weights_name: resp.weights_name,
                    reason: resp
                        .error
                        .unwrap_or_else(|| "Weights failed to load".to_string()),
                },
            },
            Err(reason) => ConnectionState::Offline { reason },
        };
    }

    /// Hydrates the active thread messages from a backend [`Conversation`], stopping any prior
    /// streaming flags and clearing stale errors.
    pub fn hydrate_conversation(&mut self, conversation: &Conversation) {
        self.messages = conversation
            .messages
            .iter()
            .map(|msg| DisplayMessage {
                role: msg.role,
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
                self.drop_empty_assistant_tail();
                self.error = Some(err);
            }
        }
    }

    /// Marks any active response stream as stopped while keeping already-received text visible.
    pub fn stop_streaming(&mut self) {
        self.streaming = false;
        self.drop_empty_assistant_tail();
    }

    /// Removes a trailing empty assistant placeholder message when a stream aborts before tokens.
    fn drop_empty_assistant_tail(&mut self) {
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

    /// Returns an inline error message only when the backend is offline or weights failed to load.
    pub fn connection_error(&self) -> Option<String> {
        match &self.connection {
            ConnectionState::LoadFailed {
                weights_name,
                reason,
            } => Some(format!("Failed to load {weights_name}: {reason}")),
            ConnectionState::Offline { reason } => Some(format!("Backend offline: {reason}")),
            ConnectionState::Checking
            | ConnectionState::NoWeights
            | ConnectionState::Loading { .. }
            | ConnectionState::Ready { .. } => None,
        }
    }

    /// Returns the active or loading weights label for the chat composer, or `None` when no
    /// weights are loaded or loading.
    pub fn composer_weights_label(&self) -> Option<ComposerWeightsLabel> {
        match &self.connection {
            ConnectionState::Ready { weights_name } if !weights_name.trim().is_empty() => {
                Some(ComposerWeightsLabel {
                    text: weights_name.clone(),
                    ready: true,
                })
            }
            ConnectionState::Loading { weights_name } if !weights_name.trim().is_empty() => {
                Some(ComposerWeightsLabel {
                    text: format!("Loading {weights_name}..."),
                    ready: false,
                })
            }
            ConnectionState::Checking
            | ConnectionState::NoWeights
            | ConnectionState::Ready { .. }
            | ConnectionState::Loading { .. }
            | ConnectionState::LoadFailed { .. }
            | ConnectionState::Offline { .. } => None,
        }
    }
}
