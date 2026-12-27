use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use reqwest::Client;

use crate::{error::ResearchError, url_guard::is_private_ip};

const USER_AGENT: &str = "localchat/0.1 (local research assistant)";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(12);

/// Boxed `Send` future returned by [`WebTransport`] operations.
pub type TransportFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Raw HTTP response returned by [`WebTransport::get`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransportResponse {
    pub status: u16,
    pub final_url: String,
    pub content_type: String,
    pub body: Vec<u8>,
}

/// Asynchronous HTTP GET transport boundary used by [`crate::ResearchClient`].
pub trait WebTransport: Send + Sync {
    /// Performs an HTTP GET request to `url` with an optional `Accept` header and byte cap.
    ///
    /// # Errors
    /// Returns [`ResearchError::BlockedUrl`] if the resolved peer address is private or local, or
    /// [`ResearchError::Network`] if the request or body read fails.
    fn get<'a>(
        &'a self,
        url: &'a str,
        accept: Option<&'a str>,
        max_bytes: Option<usize>,
    ) -> TransportFuture<'a, Result<TransportResponse, ResearchError>>;
}

/// Default production [`WebTransport`] backed by `reqwest` with redirect limits and peer-IP SSRF checks.
pub(crate) struct ReqwestTransport {
    http: Client,
}

impl ReqwestTransport {
    /// Constructs a [`ReqwestTransport`] with bounded timeouts and redirect limits.
    ///
    /// # Panics
    /// Panics only if the underlying `reqwest` TLS client cannot be initialized.
    pub(crate) fn new() -> Self {
        let http = Client::builder()
            .timeout(REQUEST_TIMEOUT)
            .user_agent(USER_AGENT)
            .redirect(reqwest::redirect::Policy::limited(5))
            .build()
            .expect("failed to initialize research HTTP client");
        Self { http }
    }
}

impl WebTransport for ReqwestTransport {
    fn get<'a>(
        &'a self,
        url: &'a str,
        accept: Option<&'a str>,
        max_bytes: Option<usize>,
    ) -> TransportFuture<'a, Result<TransportResponse, ResearchError>> {
        Box::pin(async move {
            let mut req = self.http.get(url);
            if let Some(accept_header) = accept {
                req = req.header(reqwest::header::ACCEPT, accept_header);
            }

            let mut resp = req
                .send()
                .await
                .map_err(|err| ResearchError::Network(format!("failed to fetch `{url}`: {err}")))?;

            // Guard against DNS rebinding or redirects resolving to private/loopback addresses.
            if let Some(addr) = resp.remote_addr()
                && is_private_ip(addr.ip())
            {
                return Err(ResearchError::BlockedUrl(format!(
                    "refusing response from private address `{}`",
                    addr.ip()
                )));
            }

            let status = resp.status().as_u16();
            let final_url = resp.url().to_string();
            let content_type = resp
                .headers()
                .get(reqwest::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
                .to_string();

            let mut body = Vec::new();
            while let Some(chunk) = resp.chunk().await.map_err(|err| {
                ResearchError::Network(format!("failed reading `{final_url}`: {err}"))
            })? {
                if let Some(limit) = max_bytes {
                    let remaining = limit.saturating_sub(body.len());
                    if remaining == 0 {
                        break;
                    }
                    let take = chunk.len().min(remaining);
                    body.extend_from_slice(&chunk[..take]);
                    if body.len() >= limit {
                        break;
                    }
                } else {
                    body.extend_from_slice(&chunk);
                }
            }

            Ok(TransportResponse {
                status,
                final_url,
                content_type,
                body,
            })
        })
    }
}
