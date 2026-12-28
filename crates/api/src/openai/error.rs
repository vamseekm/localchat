//! Structured OpenAI JSON error responses and `garde`-validated JSON request extractor for
//! `/v1/*` routes.

use axum::{
    Json,
    extract::{FromRequest, Request},
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use garde::Validate;
use protocol::OpenAiErrorResponse;
use serde::de::DeserializeOwned;

/// HTTP error response rendered as an OpenAI JSON error envelope
/// (`{"error": {"message", "type", "param", "code"}}`).
pub(crate) struct OpenAiApiError {
    status: StatusCode,
    body: OpenAiErrorResponse,
    retry_after_secs: Option<u32>,
    www_authenticate_bearer: bool,
}

impl OpenAiApiError {
    /// Returns `404 Not Found` when the local OpenAI-compatible API is disabled in Settings.
    pub(crate) fn endpoint_disabled() -> Self {
        Self {
            status: StatusCode::NOT_FOUND,
            body: OpenAiErrorResponse::new(
                "Local OpenAI-compatible API is disabled. Enable it in Settings -> Local API.",
                "invalid_request_error",
                None,
                Some("endpoint_disabled"),
            ),
            retry_after_secs: None,
            www_authenticate_bearer: false,
        }
    }

    /// Returns `403 Forbidden` when a request violates loopback peer, `Host`, or `Origin` rules.
    pub(crate) fn loopback_only(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::FORBIDDEN,
            body: OpenAiErrorResponse::new(
                message,
                "invalid_request_error",
                None,
                Some("loopback_only"),
            ),
            retry_after_secs: None,
            www_authenticate_bearer: false,
        }
    }

    /// Returns `401 Unauthorized` when Bearer API key verification fails.
    pub(crate) fn invalid_api_key(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::UNAUTHORIZED,
            body: OpenAiErrorResponse::new(
                message,
                "authentication_error",
                None,
                Some("invalid_api_key"),
            ),
            retry_after_secs: None,
            www_authenticate_bearer: true,
        }
    }

    /// Returns `400 Bad Request` for malformed JSON or invalid request parameters.
    pub(crate) fn invalid_request(
        message: impl Into<String>,
        param: Option<String>,
        code: Option<&str>,
    ) -> Self {
        Self {
            status: StatusCode::BAD_REQUEST,
            body: OpenAiErrorResponse::new(message, "invalid_request_error", param, code),
            retry_after_secs: None,
            www_authenticate_bearer: false,
        }
    }

    /// Returns `400 Bad Request` when the prompt exceeds the active context window.
    pub(crate) fn context_length_exceeded(message: impl Into<String>) -> Self {
        Self::invalid_request(
            message,
            Some("messages".to_string()),
            Some("context_length_exceeded"),
        )
    }

    /// Returns `404 Not Found` when the requested model does not match active weights.
    pub(crate) fn model_not_found(requested: &str, active_id: Option<&str>) -> Self {
        let message = match active_id {
            Some(active) => format!(
                "Model '{requested}' is not loaded. Active weights are '{active}' (or pass \"localchat\")."
            ),
            None => format!(
                "Model '{requested}' is not available because no weights are currently loaded."
            ),
        };
        Self {
            status: StatusCode::NOT_FOUND,
            body: OpenAiErrorResponse::new(
                message,
                "invalid_request_error",
                Some("model".to_string()),
                Some("model_not_found"),
            ),
            retry_after_secs: None,
            www_authenticate_bearer: false,
        }
    }

    /// Returns `503 Service Unavailable` with `Retry-After: 2` while weights are loading.
    pub(crate) fn model_loading() -> Self {
        Self {
            status: StatusCode::SERVICE_UNAVAILABLE,
            body: OpenAiErrorResponse::new(
                "Weights are currently loading. Retry in a moment.",
                "server_error",
                None,
                Some("model_loading"),
            ),
            retry_after_secs: Some(2),
            www_authenticate_bearer: false,
        }
    }

    /// Returns `503 Service Unavailable` when no weights are loaded.
    pub(crate) fn model_not_loaded(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::SERVICE_UNAVAILABLE,
            body: OpenAiErrorResponse::new(message, "server_error", None, Some("model_not_loaded")),
            retry_after_secs: None,
            www_authenticate_bearer: false,
        }
    }

    /// Returns `503 Service Unavailable` when the last weights load failed.
    pub(crate) fn weights_failed(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::SERVICE_UNAVAILABLE,
            body: OpenAiErrorResponse::new(message, "server_error", None, Some("weights_failed")),
            retry_after_secs: None,
            www_authenticate_bearer: false,
        }
    }

    /// Returns `503 Service Unavailable` when active weights were switched or unloaded mid-request.
    pub(crate) fn weights_switched() -> Self {
        Self {
            status: StatusCode::SERVICE_UNAVAILABLE,
            body: weights_switched_envelope(),
            retry_after_secs: None,
            www_authenticate_bearer: false,
        }
    }

    /// Returns `404 Not Found` for unknown `/v1/*` paths.
    pub(crate) fn not_found(path: &str) -> Self {
        Self {
            status: StatusCode::NOT_FOUND,
            body: OpenAiErrorResponse::new(
                format!("Unknown endpoint '{path}'."),
                "invalid_request_error",
                None,
                Some("not_found"),
            ),
            retry_after_secs: None,
            www_authenticate_bearer: false,
        }
    }

    /// Returns `405 Method Not Allowed` for unsupported HTTP verbs on `/v1/*` routes.
    pub(crate) fn method_not_allowed() -> Self {
        Self {
            status: StatusCode::METHOD_NOT_ALLOWED,
            body: OpenAiErrorResponse::new(
                "HTTP method is not allowed for this endpoint.",
                "invalid_request_error",
                None,
                Some("method_not_allowed"),
            ),
            retry_after_secs: None,
            www_authenticate_bearer: false,
        }
    }

    /// Returns `500 Internal Server Error` for unexpected storage or inference errors.
    pub(crate) fn internal(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            body: OpenAiErrorResponse::new(message, "server_error", None, Some("server_error")),
            retry_after_secs: None,
            www_authenticate_bearer: false,
        }
    }

    /// Maps an inference runtime error string to `400 context_length_exceeded` or `500`.
    pub(crate) fn from_inference_error(message: String) -> Self {
        if is_context_overflow_error(&message) {
            Self::context_length_exceeded(message)
        } else {
            Self::internal(message)
        }
    }
}

impl IntoResponse for OpenAiApiError {
    /// Serializes this error as JSON with optional `Retry-After` and `WWW-Authenticate` headers.
    fn into_response(self) -> Response {
        let mut response = (self.status, Json(self.body)).into_response();
        if let Some(secs) = self.retry_after_secs
            && let Ok(value) = HeaderValue::from_str(&secs.to_string())
        {
            response.headers_mut().insert(header::RETRY_AFTER, value);
        }
        if self.www_authenticate_bearer {
            response
                .headers_mut()
                .insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
        }
        response
    }
}

/// Returns `true` when `message` indicates a prompt context-window overflow from `crates/inference`.
pub(crate) fn is_context_overflow_error(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    (lower.contains("too long for the") && lower.contains("context limit"))
        || lower.contains("context_length_exceeded")
}

/// Builds an [`OpenAiErrorResponse`] payload for an inference error occurring mid-stream.
pub(crate) fn inference_error_envelope(message: String) -> OpenAiErrorResponse {
    if is_context_overflow_error(&message) {
        OpenAiErrorResponse::new(
            message,
            "invalid_request_error",
            Some("messages".to_string()),
            Some("context_length_exceeded"),
        )
    } else {
        OpenAiErrorResponse::new(message, "server_error", None, Some("inference_error"))
    }
}

/// Builds an [`OpenAiErrorResponse`] payload for mid-stream EOF caused by weights switching.
pub(crate) fn weights_switched_envelope() -> OpenAiErrorResponse {
    OpenAiErrorResponse::new(
        "Weights were switched or unloaded before generation completed.",
        "server_error",
        None,
        Some("weights_switched"),
    )
}

/// Axum JSON extractor for OpenAI routes that parses JSON and validates `T` with `garde`,
/// returning an OpenAI-formatted `400 invalid_request_error` envelope on any failure.
pub(crate) struct OpenAiValidatedJson<T>(pub(crate) T);

impl<S, T> FromRequest<S> for OpenAiValidatedJson<T>
where
    S: Send + Sync,
    T: DeserializeOwned + Validate<Context = ()>,
{
    type Rejection = OpenAiApiError;

    /// Deserializes a JSON request body into `T` and enforces declarative `garde` rules.
    ///
    /// # Errors
    /// Returns `400 Bad Request` with an [`OpenAiErrorResponse`] on malformed JSON or failed
    /// `garde` validation.
    async fn from_request(req: Request, state: &S) -> Result<Self, Self::Rejection> {
        let Json(value) = <Json<T> as FromRequest<S>>::from_request(req, state)
            .await
            .map_err(|err| {
                OpenAiApiError::invalid_request(err.body_text(), None, Some("invalid_json"))
            })?;
        value.validate().map_err(|report| {
            let first = report.iter().next();
            let param = first
                .map(|(path, _)| path.to_string())
                .filter(|path| !path.is_empty());
            let message = first.map_or_else(
                || report.to_string(),
                |(path, err)| {
                    let path_str = path.to_string();
                    if path_str.is_empty() {
                        err.message().to_string()
                    } else {
                        format!("{path_str}: {}", err.message())
                    }
                },
            );
            OpenAiApiError::invalid_request(message, param, Some("invalid_request"))
        })?;
        Ok(Self(value))
    }
}
