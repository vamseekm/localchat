//! OpenAI-compatible HTTP error envelopes, loopback/Bearer access guard, and inference
//! translation adapters for `/v1/*` routes.

pub(crate) mod error;
pub(crate) mod guard;
pub(crate) mod translate;
