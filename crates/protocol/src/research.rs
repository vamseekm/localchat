use serde::{Deserialize, Serialize};

/// One cited web source retrieved during online research and attached to an assistant reply.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebSource {
    pub title: String,
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snippet: Option<String>,
}

/// Active phase emitted while the backend performs online research before answering.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResearchPhase {
    Searching,
    Reading,
}

/// Live progress event emitted over SSE while online research is running.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResearchStatus {
    pub phase: ResearchPhase,
    pub detail: String,
}
