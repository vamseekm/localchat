//! Shared fail-closed loopback peer, `Host`, and `Origin` verification reused across `/v1/*`
//! and `/api/mcp-servers*` routes to block remote access, DNS rebinding, and cross-origin CSRF.

use std::net::{IpAddr, SocketAddr};

use axum::{
    extract::{ConnectInfo, Request},
    http::{HeaderMap, StatusCode, Uri, header},
    middleware::Next,
    response::Response,
};

use crate::http_error::ApiError;

/// Axum middleware enforcing direct loopback peer, `Host`, and `Origin` checks on
/// `/api/mcp-servers*`, returning `403 Forbidden` whenever any check fails.
///
/// # Errors
/// Returns [`ApiError`] (`403 Forbidden`) if peer info is absent or non-loopback, or if `Host`
/// or `Origin` headers violate the loopback allowlist.
pub(crate) async fn mcp_middleware(req: Request, next: Next) -> Result<Response, ApiError> {
    verify_loopback_request(&req, "Local MCP server configuration")
        .map_err(|msg| ApiError::new(StatusCode::FORBIDDEN, msg))?;
    Ok(next.run(req).await)
}

/// Verifies that `req` arrived over a direct loopback TCP peer (`ConnectInfo<SocketAddr>`,
/// fail-closed when missing), carries a loopback `Host` header (or HTTP/2 `:authority`), and
/// carries no non-loopback or `"null"` `Origin` header.
///
/// # Errors
/// Returns a human-readable rejection reason referencing `surface` when any check fails.
pub(crate) fn verify_loopback_request(req: &Request, surface: &str) -> Result<(), String> {
    let peer = req
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|info| info.0);
    verify_loopback_peer(peer, surface)?;
    verify_host(req.headers(), req.uri(), surface)?;
    verify_origin(req.headers(), surface)?;
    Ok(())
}

/// Verifies that the direct TCP peer address is present and is a loopback IP (never consulting
/// forwarded headers).
fn verify_loopback_peer(peer: Option<SocketAddr>, surface: &str) -> Result<(), String> {
    let Some(addr) = peer else {
        return Err(format!("{surface} requires a direct loopback connection."));
    };
    if !is_loopback_ip(addr.ip()) {
        return Err(format!("{surface} only accepts loopback connections."));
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
fn verify_host(headers: &HeaderMap, uri: &Uri, surface: &str) -> Result<(), String> {
    let mut host_headers = headers.get_all(header::HOST).iter();
    let host_str = match (host_headers.next(), host_headers.next()) {
        (Some(_), Some(_)) => {
            return Err("Multiple Host headers are not allowed.".to_string());
        }
        (Some(value), None) => value
            .to_str()
            .map_err(|_| "Host header must be valid ASCII.".to_string())?,
        (None, None) => uri
            .authority()
            .map(|auth| auth.as_str())
            .ok_or_else(|| "A loopback Host header is required.".to_string())?,
        (None, Some(_)) => unreachable!("iterator cannot yield second item after None"),
    };

    if !is_loopback_host_port(host_str) {
        return Err(format!(
            "{surface} only accepts localhost, 127.0.0.1, or [::1] Host headers."
        ));
    }
    Ok(())
}

/// Rejects non-loopback or `"null"` `Origin` headers so arbitrary websites cannot call
/// loopback-only endpoints.
fn verify_origin(headers: &HeaderMap, surface: &str) -> Result<(), String> {
    let mut origins = headers.get_all(header::ORIGIN).iter();
    let origin_val = match (origins.next(), origins.next()) {
        (None, _) => return Ok(()),
        (Some(_), Some(_)) => {
            return Err("Multiple Origin headers are not allowed.".to_string());
        }
        (Some(value), None) => value
            .to_str()
            .map_err(|_| "Origin header must be valid ASCII.".to_string())?,
    };

    let authority = origin_val
        .strip_prefix("http://")
        .or_else(|| origin_val.strip_prefix("https://"));
    let Some(host_port) = authority else {
        return Err(format!("Cross-origin requests to {surface} are forbidden."));
    };
    if !is_loopback_host_port(host_port) {
        return Err(format!("Cross-origin requests to {surface} are forbidden."));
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
