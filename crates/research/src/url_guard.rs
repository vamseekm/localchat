use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use url::{Host, Url};

use crate::error::ResearchError;

/// Parses and validates `raw` as an allowed `http` or `https` URL targeting a public host.
///
/// Rejects non-HTTP schemes, missing hosts, and private/loopback/link-local hosts.
///
/// # Errors
/// Returns [`ResearchError::InvalidInput`] if `raw` cannot be parsed as a URL or has no host, or
/// [`ResearchError::BlockedUrl`] if the scheme or host is disallowed.
pub(crate) fn validate_url(raw: &str) -> Result<Url, ResearchError> {
    let url = Url::parse(raw.trim())
        .map_err(|err| ResearchError::InvalidInput(format!("invalid URL `{raw}`: {err}")))?;

    if !matches!(url.scheme(), "http" | "https") {
        return Err(ResearchError::BlockedUrl(format!(
            "unsupported URL scheme `{}`",
            url.scheme()
        )));
    }

    let host = url
        .host()
        .ok_or_else(|| ResearchError::InvalidInput(format!("URL `{raw}` has no host")))?;

    if is_private_host(&host) {
        return Err(ResearchError::BlockedUrl(format!(
            "refusing to fetch private or local host `{host}`"
        )));
    }

    Ok(url)
}

/// Normalizes a URL for deduplication by stripping fragments and trailing slashes on non-root paths.
pub(crate) fn normalize_url_key(raw: &str) -> String {
    let Ok(mut parsed) = Url::parse(raw.trim()) else {
        return raw.trim().to_string();
    };
    parsed.set_fragment(None);
    let mut normalized = parsed.to_string();
    while normalized.ends_with('/') && parsed.path().len() > 1 {
        normalized.pop();
    }
    normalized
}

/// Extracts a concise host label from `raw` for live reading progress indicators.
pub(crate) fn display_host(raw: &str) -> String {
    Url::parse(raw)
        .ok()
        .and_then(|url| url.host_str().map(str::to_string))
        .map(|host| host.strip_prefix("www.").unwrap_or(&host).to_string())
        .unwrap_or_else(|| raw.to_string())
}

/// Checks whether a parsed URL host targets localhost, local domains, or non-public IP ranges.
fn is_private_host(host: &Host<&str>) -> bool {
    match host {
        Host::Domain(domain) => {
            let lower = domain.to_ascii_lowercase();
            lower == "localhost"
                || lower.ends_with(".localhost")
                || lower.ends_with(".local")
                || lower.ends_with(".internal")
        }
        Host::Ipv4(ip) => is_private_ipv4(*ip),
        Host::Ipv6(ip) => is_private_ipv6(*ip),
    }
}

/// Returns `true` for non-routable IPv4 addresses (loopback, RFC1918, link-local, CGNAT, etc.).
fn is_private_ipv4(ip: Ipv4Addr) -> bool {
    let octets = ip.octets();
    ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_broadcast()
        || ip.is_unspecified()
        || ip.is_documentation()
        || (octets[0] == 100 && (octets[1] & 0b1100_0000) == 64)
}

/// Returns `true` for non-routable IPv6 addresses (loopback, unique-local, link-local, mapped v4).
fn is_private_ipv6(ip: Ipv6Addr) -> bool {
    if let Some(v4) = ip.to_ipv4_mapped() {
        return is_private_ipv4(v4);
    }
    let seg0 = ip.segments()[0];
    ip.is_loopback()
        || ip.is_unspecified()
        || (seg0 & 0xfe00) == 0xfc00
        || (seg0 & 0xffc0) == 0xfe80
}

/// Returns `true` when an [`IpAddr`] falls inside a private or loopback range.
pub(crate) fn is_private_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_private_ipv4(v4),
        IpAddr::V6(v6) => is_private_ipv6(v6),
    }
}
