/// Active top-level page selected in the application navigation bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ActivePage {
    #[default]
    Chat,
    Weights,
    Settings,
}

/// Initial fetch lifecycle for an asynchronous UI data slice so loading text never hides errors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LoadStatus {
    #[default]
    Loading,
    Loaded,
    Failed,
}
