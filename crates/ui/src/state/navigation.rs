/// Active top-level page selected in the application navigation bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ActivePage {
    #[default]
    Chat,
    Weights,
    Settings,
}

/// Canonical browser route for top-level pages and individual chat conversations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppRoute {
    Chat { conversation_id: Option<String> },
    Weights,
    Settings,
}

impl AppRoute {
    /// Parses a browser URL pathname into an [`AppRoute`] and reports whether the raw pathname
    /// differs from the canonical path and should be normalized via `history.replaceState`.
    pub fn from_path(raw_path: &str) -> (Self, bool) {
        // Strip query strings and fragments before splitting non-empty path segments.
        let path_only = raw_path.split(['?', '#']).next().unwrap_or("");
        let segments: Vec<&str> = path_only.split('/').filter(|seg| !seg.is_empty()).collect();

        // Match canonical page names case-insensitively while preserving conversation ID casing.
        let route = match segments.as_slice() {
            [] => Self::Chat {
                conversation_id: None,
            },
            [page] if page.eq_ignore_ascii_case("chat") => Self::Chat {
                conversation_id: None,
            },
            [page, id] if page.eq_ignore_ascii_case("chat") && !id.trim().is_empty() => {
                Self::Chat {
                    conversation_id: Some((*id).to_string()),
                }
            }
            [page] if page.eq_ignore_ascii_case("weights") => Self::Weights,
            [page] if page.eq_ignore_ascii_case("settings") => Self::Settings,
            _ => Self::Chat {
                conversation_id: None,
            },
        };

        let needs_replace = path_only != route.path();
        (route, needs_replace)
    }

    /// Builds the canonical [`AppRoute`] for `page`, including `active_conversation_id` only on
    /// [`ActivePage::Chat`].
    pub fn for_page(page: ActivePage, active_conversation_id: Option<&str>) -> Self {
        match page {
            ActivePage::Chat => Self::Chat {
                conversation_id: active_conversation_id
                    .filter(|id| !id.trim().is_empty())
                    .map(str::to_string),
            },
            ActivePage::Weights => Self::Weights,
            ActivePage::Settings => Self::Settings,
        }
    }

    /// Returns the top-level [`ActivePage`] owned by this route.
    pub fn page(&self) -> ActivePage {
        match self {
            Self::Chat { .. } => ActivePage::Chat,
            Self::Weights => ActivePage::Weights,
            Self::Settings => ActivePage::Settings,
        }
    }

    /// Returns the targeted conversation ID when this route points to `/chat/{id}`.
    pub fn conversation_id(&self) -> Option<&str> {
        match self {
            Self::Chat { conversation_id } => conversation_id.as_deref(),
            Self::Weights | Self::Settings => None,
        }
    }

    /// Formats the canonical root-relative URL pathname for this route.
    pub fn path(&self) -> String {
        match self {
            Self::Chat {
                conversation_id: Some(id),
            } => format!("/chat/{id}"),
            Self::Chat {
                conversation_id: None,
            } => "/chat".to_string(),
            Self::Weights => "/weights".to_string(),
            Self::Settings => "/settings".to_string(),
        }
    }

    /// Returns the browser document title for this route.
    pub fn document_title(&self) -> &'static str {
        match self {
            Self::Chat { .. } => "Chat - lchat",
            Self::Weights => "Weights - lchat",
            Self::Settings => "Settings - lchat",
        }
    }
}

/// Initial fetch lifecycle for an asynchronous UI data slice so loading text never hides errors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LoadStatus {
    #[default]
    Loading,
    Loaded,
    Failed,
}
