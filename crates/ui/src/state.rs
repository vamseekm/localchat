use protocol::{ChatMessage, ChatRequest, HealthResponse, Role, StreamEvent};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnectionState {
    Checking,
    Ready { model_name: String },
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
    pub fn apply_health(&mut self, health: Result<HealthResponse, String>) {
        match health {
            Ok(resp) if resp.ready => {
                self.connection = ConnectionState::Ready {
                    model_name: resp.model_name,
                };
            }
            Ok(resp) => {
                self.connection = ConnectionState::Offline {
                    reason: resp
                        .error
                        .unwrap_or_else(|| "Model runner not ready".to_string()),
                };
            }
            Err(reason) => {
                self.connection = ConnectionState::Offline { reason };
            }
        }
    }

    /// Validates input, appends the user turn + empty assistant turn, and returns the request payload.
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

    pub fn stop_streaming(&mut self) {
        self.streaming = false;
    }

    pub fn clear(&mut self) {
        self.messages.clear();
        self.streaming = false;
        self.error = None;
    }

    pub fn status_label(&self) -> String {
        match &self.connection {
            ConnectionState::Checking => "Checking backend...".to_string(),
            ConnectionState::Ready { model_name } => format!("{model_name} · Ready"),
            ConnectionState::Offline { .. } => "Backend offline".to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn health_updates_connection_state_and_status_label() {
        let mut state = ChatState::default();
        assert_eq!(state.status_label(), "Checking backend...");

        state.apply_health(Ok(HealthResponse {
            ready: true,
            model_name: "local-model.gguf".to_string(),
            error: None,
        }));
        assert_eq!(
            state.connection,
            ConnectionState::Ready {
                model_name: "local-model.gguf".to_string()
            }
        );
        assert_eq!(state.status_label(), "local-model.gguf · Ready");

        state.apply_health(Err("connection refused".to_string()));
        assert_eq!(
            state.connection,
            ConnectionState::Offline {
                reason: "connection refused".to_string()
            }
        );
        assert_eq!(state.status_label(), "Backend offline");
    }

    #[test]
    fn begin_send_rejects_blank_and_concurrent_requests() {
        let mut state = ChatState::default();
        assert!(state.begin_send("   \n\t ").is_none());
        assert!(state.messages.is_empty());

        let req = state.begin_send("  Hello Rust  ").expect("request created");
        assert!(state.streaming);
        assert_eq!(req.messages.len(), 1);
        assert_eq!(req.messages[0].role, Role::User);
        assert_eq!(req.messages[0].content, "Hello Rust");
        assert_eq!(state.messages.len(), 2);
        assert_eq!(state.messages[1].role, Role::Assistant);
        assert_eq!(state.messages[1].content, "");

        assert!(state.begin_send("Second while busy").is_none());
    }

    #[test]
    fn streaming_appends_tokens_and_finishes_or_errors() {
        let mut state = ChatState::default();
        state.begin_send("Hi");

        state.apply_stream_event(StreamEvent::Token("Hello".to_string()));
        state.apply_stream_event(StreamEvent::Token(" world".to_string()));
        assert_eq!(state.messages[1].content, "Hello world");
        assert!(state.streaming);

        state.apply_stream_event(StreamEvent::Done);
        assert!(!state.streaming);
        assert!(state.error.is_none());

        state.begin_send("Next");
        state.apply_stream_event(StreamEvent::Error("runner crashed".to_string()));
        assert!(!state.streaming);
        assert_eq!(state.error.as_deref(), Some("runner crashed"));
    }

    #[test]
    fn stop_and_clear_reset_state_cleanly() {
        let mut state = ChatState::default();
        state.begin_send("Write code");
        state.apply_stream_event(StreamEvent::Token("fn ".to_string()));

        state.stop_streaming();
        assert!(!state.streaming);
        assert_eq!(state.messages[1].content, "fn ");

        state.clear();
        assert!(state.messages.is_empty());
        assert!(!state.streaming);
        assert!(state.error.is_none());
    }
}
