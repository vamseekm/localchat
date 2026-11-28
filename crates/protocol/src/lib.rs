use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    User,
    Assistant,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatMessage {
    pub role: Role,
    pub content: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatRequest {
    pub messages: Vec<ChatMessage>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthResponse {
    pub ready: bool,
    pub model_name: String,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum StreamEvent {
    Token(String),
    Done,
    Error(String),
}

pub fn encode_sse_event(event: &StreamEvent) -> String {
    let payload = serde_json::to_string(event).expect("StreamEvent serialization cannot fail");
    format!("data: {payload}\n\n")
}

pub fn decode_sse_data_line(line: &str) -> Result<Option<StreamEvent>, String> {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.starts_with(':') {
        return Ok(None);
    }
    let Some(payload) = trimmed.strip_prefix("data:") else {
        return Ok(None);
    };
    let payload = payload.trim();
    if payload.is_empty() {
        return Ok(None);
    }
    serde_json::from_str(payload)
        .map(Some)
        .map_err(|err| format!("invalid stream event JSON: {err}"))
}

#[derive(Deserialize)]
struct OpenAiChunk {
    #[serde(default)]
    choices: Vec<OpenAiChoice>,
    error: Option<OpenAiError>,
}

#[derive(Deserialize)]
struct OpenAiChoice {
    #[serde(default)]
    delta: OpenAiDelta,
}

#[derive(Default, Deserialize)]
struct OpenAiDelta {
    content: Option<String>,
}

#[derive(Deserialize)]
struct OpenAiError {
    message: String,
}

pub fn parse_openai_sse_line(line: &str) -> Result<Option<StreamEvent>, String> {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.starts_with(':') {
        return Ok(None);
    }
    let Some(payload) = trimmed.strip_prefix("data:") else {
        return Ok(None);
    };
    let payload = payload.trim();
    if payload.is_empty() {
        return Ok(None);
    }
    if payload == "[DONE]" {
        return Ok(Some(StreamEvent::Done));
    }
    let chunk: OpenAiChunk = serde_json::from_str(payload)
        .map_err(|err| format!("invalid upstream completion chunk: {err}"))?;
    if let Some(error) = chunk.error {
        return Ok(Some(StreamEvent::Error(error.message)));
    }
    let token = chunk
        .choices
        .into_iter()
        .find_map(|choice| choice.delta.content)
        .filter(|content| !content.is_empty());
    Ok(token.map(StreamEvent::Token))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn health_response_round_trips_json() {
        let ready = HealthResponse {
            ready: true,
            model_name: "local-model.gguf".to_string(),
            error: None,
        };
        let encoded = serde_json::to_string(&ready).unwrap();
        let decoded: HealthResponse = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, ready);
    }

    #[test]
    fn chat_request_round_trips_json() {
        let req = ChatRequest {
            messages: vec![
                ChatMessage {
                    role: Role::User,
                    content: "Hello".to_string(),
                },
                ChatMessage {
                    role: Role::Assistant,
                    content: "Hi there".to_string(),
                },
            ],
        };
        let encoded = serde_json::to_string(&req).unwrap();
        let decoded: ChatRequest = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, req);
    }

    #[test]
    fn stream_event_sse_round_trips_and_ignores_blanks() {
        for event in [
            StreamEvent::Token("hello ".to_string()),
            StreamEvent::Done,
            StreamEvent::Error("runner offline".to_string()),
        ] {
            let frame = encode_sse_event(&event);
            assert!(frame.starts_with("data: "));
            assert!(frame.ends_with("\n\n"));
            let line = frame.trim_end();
            assert_eq!(decode_sse_data_line(line), Ok(Some(event)));
        }

        assert_eq!(decode_sse_data_line(""), Ok(None));
        assert_eq!(decode_sse_data_line(": keepalive"), Ok(None));
        assert!(decode_sse_data_line("data: {not-json").is_err());
    }

    #[test]
    fn parses_openai_chat_completion_sse_lines() {
        let token_line =
            r#"data: {"choices":[{"delta":{"content":"Rust"},"finish_reason":null}]}"#;
        assert_eq!(
            parse_openai_sse_line(token_line),
            Ok(Some(StreamEvent::Token("Rust".to_string())))
        );

        let role_only_line =
            r#"data: {"choices":[{"delta":{"role":"assistant"},"finish_reason":null}]}"#;
        assert_eq!(parse_openai_sse_line(role_only_line), Ok(None));

        assert_eq!(
            parse_openai_sse_line("data: [DONE]"),
            Ok(Some(StreamEvent::Done))
        );
        assert_eq!(parse_openai_sse_line(""), Ok(None));
        assert!(parse_openai_sse_line("data: {bad").is_err());
    }
}
