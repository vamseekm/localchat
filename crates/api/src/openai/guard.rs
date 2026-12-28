//! Fail-closed access guard middleware for `/v1/*` routes enforcing opt-in enablement, direct
//! loopback peer addresses, loopback `Host`/`Origin` headers, and optional constant-time Bearer
//! API key authentication.

use std::sync::Arc;

use axum::{
    extract::{Request, State},
    http::{HeaderMap, header},
    middleware::Next,
    response::Response,
};
use protocol::Settings;

use crate::{loopback::verify_loopback_request, openai::error::OpenAiApiError, state::AppState};

/// Request extension populated by [`middleware`] containing the authorized [`Settings`] snapshot.
#[derive(Clone)]
pub(crate) struct AuthorizedOpenAiSettings(pub(crate) Settings);

/// Axum middleware enforcing the `/v1/*` security boundary before any route handler or body
/// extractor runs:
/// 1. `settings.openai_api_enabled` must be `true` (`404 endpoint_disabled`).
/// 2. Direct TCP peer (`ConnectInfo<SocketAddr>`) must be loopback (fail-closed if missing),
///    `Host` must be `localhost`, `127.0.0.1`, or `[::1]` (optional `:port`), and any `Origin`
///    header must also be loopback (`403 loopback_only`).
/// 3. When `settings.openai_api_require_key` is `true`, `Authorization: Bearer <token>` must match
///    the stored key in constant time (`401 invalid_api_key`).
///
/// # Errors
/// Returns [`OpenAiApiError`] (`404`, `403`, `401`, or `500`) whenever access is denied or reading
/// settings fails.
pub(crate) async fn middleware(
    State(state): State<Arc<AppState>>,
    mut req: Request,
    next: Next,
) -> Result<Response, OpenAiApiError> {
    // Phase 1: Require explicit opt-in enablement in persisted Settings.
    let settings = state
        .storage
        .get_settings()
        .await
        .map_err(|err| OpenAiApiError::internal(err.to_string()))?;
    if !settings.openai_api_enabled {
        return Err(OpenAiApiError::endpoint_disabled());
    }

    // Phase 2: Enforce direct loopback peer, DNS-rebinding Host allowlist, and Origin guard.
    verify_loopback_request(&req, "Local OpenAI-compatible API")
        .map_err(OpenAiApiError::loopback_only)?;

    // Phase 3: Enforce optional constant-time Bearer API key authentication.
    if settings.openai_api_require_key {
        let expected = settings
            .openai_api_key
            .as_deref()
            .filter(|key| !key.is_empty())
            .ok_or_else(|| {
                OpenAiApiError::invalid_api_key(
                    "API key authentication is enabled but no key is configured.",
                )
            })?;
        verify_bearer_token(req.headers(), expected)?;
    }

    req.extensions_mut()
        .insert(AuthorizedOpenAiSettings(settings));
    Ok(next.run(req).await)
}

/// Verifies a single `Authorization: Bearer <token>` header against `expected` in constant time.
fn verify_bearer_token(headers: &HeaderMap, expected: &str) -> Result<(), OpenAiApiError> {
    let mut auth_headers = headers.get_all(header::AUTHORIZATION).iter();
    let raw = match (auth_headers.next(), auth_headers.next()) {
        (Some(value), None) => value.to_str().map_err(|_| {
            OpenAiApiError::invalid_api_key("Authorization header must be valid ASCII.")
        })?,
        _ => {
            return Err(OpenAiApiError::invalid_api_key(
                "Missing or invalid Bearer API key.",
            ));
        }
    };

    let Some((scheme, token)) = raw.split_once(' ') else {
        return Err(OpenAiApiError::invalid_api_key(
            "Authorization header must use the Bearer scheme.",
        ));
    };
    let token = token.trim();
    if !scheme.eq_ignore_ascii_case("bearer")
        || token.is_empty()
        || !constant_time_eq(token.as_bytes(), expected.as_bytes())
    {
        return Err(OpenAiApiError::invalid_api_key("Invalid API key."));
    }
    Ok(())
}

/// Compares two byte slices in constant time with respect to their contents.
fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    let mut diff = a.len() ^ b.len();
    let max_len = a.len().max(b.len());
    for idx in 0..max_len {
        let ab = a.get(idx).copied().unwrap_or(0);
        let bb = b.get(idx).copied().unwrap_or(0);
        diff |= usize::from(ab ^ bb);
    }
    diff == 0
}
