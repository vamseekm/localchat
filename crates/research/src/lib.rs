//! Online research domain crate for `localchat`.
//!
//! Owns DuckDuckGo web search (with official Instant Answer and Wikipedia fallbacks when
//! DuckDuckGo HTML returns an anti-bot challenge) and SSRF-guarded web page fetching with HTML
//! text extraction.
//!
//! Exports [`ResearchClient`], [`SearchResult`], [`PageContent`], [`ResearchError`],
//! [`WebTransport`], [`TransportResponse`], and [`TransportFuture`].

mod client;
mod error;
mod html;
mod transport;
mod url_guard;

pub use client::{PageContent, ResearchClient, SearchResult};
pub use error::ResearchError;
pub use transport::{TransportFuture, TransportResponse, WebTransport};
