//! Fail-closed access guard middleware for `/v1/*` routes enforcing opt-in enablement, direct
//! loopback peer addresses, loopback `Host`/`Origin` headers, and optional constant-time Bearer
//! API key authentication.

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;

use axum::{
    extract::{ConnectInfo, Request, State},
    http::{HeaderMap, Uri, header},
    middleware::Next,
    response::Response,
};
use protocol::Settings;

use crate::{openai::error::OpenAiApiError, state::AppState};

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
    let peer = req
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|info| info.0);
    verify_loopback_peer(peer)?;
    verify_host(req.headers(), req.uri())?;
    verify_origin(req.headers())?;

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

/// Verifies that the direct TCP peer address is present and is a loopback IP (never consulting
/// forwarded headers).
fn verify_loopback_peer(peer: Option<SocketAddr>) -> Result<(), OpenAiApiError> {
    let Some(addr) = peer else {
        return Err(OpenAiApiError::loopback_only(
            "Local OpenAI-compatible API requires a direct loopback connection.",
        ));
    };
    if !is_loopback_ip(addr.ip()) {
        return Err(OpenAiApiError::loopback_only(
            "Local OpenAI-compatible API only accepts loopback connections.",
        ));
    }
    Ok(())
}

/// Returns `true` for IPv4 loopback (`127.0.0.0/8`), IPv6 loopback (`::1`), and IPv4-mapped IPv6
/// loopback addresses (`::ffff:127.0.0.0/104`).
fn is_loopback_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_loopback(),
        IpAddr::V6(v6) => {
            v6.is_loopback() || v6.to_ipv4_mapped().is_some_and(|v4| v4.is_loopback())
        }
    }
}

/// Verifies that the request carries a valid loopback `Host` header (or HTTP/2 `:authority`),
/// rejecting DNS-rebinding hosts and duplicate `Host` headers.
fn verify_host(headers: &HeaderMap, uri: &Uri) -> Result<(), OpenAiApiError> {
    let mut host_headers = headers.get_all(header::HOST).iter();
    let host_str = match (host_headers.next(), host_headers.next()) {
        (Some(_), Some(_)) => {
            return Err(OpenAiApiError::loopback_only(
                "Multiple Host headers are not allowed.",
            ));
        }
        (Some(value), None) => value
            .to_str()
            .map_err(|_| OpenAiApiError::loopback_only("Host header must be valid ASCII."))?,
        (None, None) => uri
            .authority()
            .map(|auth| auth.as_str())
            .ok_or_else(|| OpenAiApiError::loopback_only("A loopback Host header is required."))?,
        (None, Some(_)) => unreachable!("iterator cannot yield second item after None"),
    };

    if !is_loopback_host_port(host_str) {
        return Err(OpenAiApiError::loopback_only(
            "Local OpenAI-compatible API only accepts localhost, 127.0.0.1, or [::1] Host headers.",
        ));
    }
    Ok(())
}

/// Rejects non-loopback or `"null"` `Origin` headers so arbitrary websites cannot call `/v1/*`.
fn verify_origin(headers: &HeaderMap) -> Result<(), OpenAiApiError> {
    let mut origins = headers.get_all(header::ORIGIN).iter();
    let origin_val = match (origins.next(), origins.next()) {
        (None, _) => return Ok(()),
        (Some(_), Some(_)) => {
            return Err(OpenAiApiError::loopback_only(
                "Multiple Origin headers are not allowed.",
            ));
        }
        (Some(value), None) => value
            .to_str()
            .map_err(|_| OpenAiApiError::loopback_only("Origin header must be valid ASCII."))?,
    };

    let authority = origin_val
        .strip_prefix("http://")
        .or_else(|| origin_val.strip_prefix("https://"));
    let Some(host_port) = authority else {
        return Err(OpenAiApiError::loopback_only(
            "Cross-origin requests to the local OpenAI-compatible API are forbidden.",
        ));
    };
    if !is_loopback_host_port(host_port) {
        return Err(OpenAiApiError::loopback_only(
            "Cross-origin requests to the local OpenAI-compatible API are forbidden.",
        ));
    }
    Ok(())
}

/// Returns `true` when `raw` is strictly `localhost`, `127.0.0.1`, or `[::1]` with an optional
/// valid `:port` suffix and no path, query, whitespace, or userinfo.
fn is_loopback_host_port(raw: &str) -> bool {
    if raw.is_empty()
        || raw
            .bytes()
            .any(|b| b.is_ascii_whitespace() || matches!(b, b'/' | b'?' | b'#' | b'@'))
    {
        return false;
    }

    if let Some(rest) = raw.strip_prefix("[::1]") {
        return rest.is_empty() || parse_colon_port(rest);
    }

    let (host, port_suffix) = match raw.split_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (raw, None),
    };
    let valid_host = host.eq_ignore_ascii_case("localhost") || host == "127.0.0.1";
    let valid_port = port_suffix.is_none_or(|port| !port.is_empty() && port.parse::<u16>().is_ok());
    valid_host && valid_port
}

/// Validates a `:port` suffix starting with `:` followed by a numeric TCP port.
fn parse_colon_port(suffix: &str) -> bool {
    suffix
        .strip_prefix(':')
        .is_some_and(|port| !port.is_empty() && port.parse::<u16>().is_ok())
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
