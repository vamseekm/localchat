use protocol::{Conversation, ConversationSummary, DEFAULT_CONVERSATION_TITLE};

use super::navigation::LoadStatus;

/// One date-grouped section of saved conversations rendered in the history sidebar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConversationGroup<'a> {
    pub label: &'static str,
    pub items: Vec<&'a ConversationSummary>,
}

/// Target-independent state for the collapsible conversation history sidebar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConversationsState {
    pub items: Vec<ConversationSummary>,
    pub active_id: Option<String>,
    pub load_status: LoadStatus,
    pub sidebar_open: bool,
    pub renaming_id: Option<String>,
    pub error: Option<String>,
}

impl Default for ConversationsState {
    /// Initializes an empty [`ConversationsState`] with the desktop sidebar open by default.
    fn default() -> Self {
        Self {
            items: Vec::new(),
            active_id: None,
            load_status: LoadStatus::Loading,
            sidebar_open: true,
            renaming_id: None,
            error: None,
        }
    }
}

impl ConversationsState {
    /// Applies a `GET /api/conversations` result, preserving existing items on refresh error and
    /// transitioning an initial load failure to [`LoadStatus::Failed`].
    pub fn apply_list(&mut self, result: Result<Vec<ConversationSummary>, String>) {
        match result {
            Ok(items) => {
                self.items = items;
                self.load_status = LoadStatus::Loaded;
                self.error = None;
                if let Some(active) = &self.active_id
                    && !self.items.iter().any(|item| &item.id == active)
                {
                    self.active_id = None;
                }
            }
            Err(err) => {
                if self.load_status == LoadStatus::Loading {
                    self.load_status = LoadStatus::Failed;
                }
                self.error = Some(err);
            }
        }
    }

    /// Inserts or updates a conversation summary from a full [`Conversation`] and keeps list order
    /// sorted by `updated_at` descending.
    pub fn upsert_conversation(&mut self, conversation: &Conversation) {
        let summary = ConversationSummary {
            id: conversation.id.clone(),
            title: conversation.title.clone(),
            weight_id: conversation.weight_id.clone(),
            message_count: conversation.messages.len() as u64,
            created_at: conversation.created_at,
            updated_at: conversation.updated_at,
        };
        if let Some(existing) = self.items.iter_mut().find(|item| item.id == summary.id) {
            *existing = summary;
        } else {
            self.items.push(summary);
        }
        self.items.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        self.load_status = LoadStatus::Loaded;
    }

    /// Removes conversation `id` from the cached sidebar list and clears `active_id` /
    /// `renaming_id` if they pointed to it.
    pub fn remove(&mut self, id: &str) {
        self.items.retain(|item| item.id != id);
        if self.active_id.as_deref() == Some(id) {
            self.active_id = None;
        }
        if self.renaming_id.as_deref() == Some(id) {
            self.renaming_id = None;
        }
    }

    /// Returns the active conversation's display title, or [`DEFAULT_CONVERSATION_TITLE`] when
    /// none is active.
    pub fn active_title(&self) -> String {
        self.active_id
            .as_deref()
            .and_then(|id| self.items.iter().find(|item| item.id == id))
            .map(|item| item.title.clone())
            .unwrap_or_else(|| DEFAULT_CONVERSATION_TITLE.to_string())
    }

    /// Groups saved conversations into `"Today"`, `"Yesterday"`, and `"Earlier"` buckets relative
    /// to `now_ms` (Unix epoch milliseconds), omitting empty buckets.
    pub fn grouped_items(&self, now_ms: i64) -> Vec<ConversationGroup<'_>> {
        // Compute UTC midnight boundaries for Today and Yesterday relative to now_ms.
        const DAY_MS: i64 = 86_400_000;
        let today_start = now_ms - now_ms.rem_euclid(DAY_MS);
        let yesterday_start = today_start - DAY_MS;

        // Partition summaries into timeframe buckets while preserving updated_at order.
        let mut today = Vec::new();
        let mut yesterday = Vec::new();
        let mut earlier = Vec::new();

        for item in &self.items {
            if item.updated_at >= today_start {
                today.push(item);
            } else if item.updated_at >= yesterday_start {
                yesterday.push(item);
            } else {
                earlier.push(item);
            }
        }

        // Return only non-empty buckets in display order.
        let mut groups = Vec::new();
        if !today.is_empty() {
            groups.push(ConversationGroup {
                label: "Today",
                items: today,
            });
        }
        if !yesterday.is_empty() {
            groups.push(ConversationGroup {
                label: "Yesterday",
                items: yesterday,
            });
        }
        if !earlier.is_empty() {
            groups.push(ConversationGroup {
                label: "Earlier",
                items: earlier,
            });
        }
        groups
    }
}

/// Returns current wall-clock time in Unix epoch milliseconds across native and WebAssembly targets.
pub fn current_unix_ms() -> i64 {
    #[cfg(target_family = "wasm")]
    {
        js_sys::Date::now() as i64
    }
    #[cfg(not(target_family = "wasm"))]
    {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
            .unwrap_or(0)
    }
}
