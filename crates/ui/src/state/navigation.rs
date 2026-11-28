/// Active top-level page selected in the application navigation bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ActivePage {
    #[default]
    Chat,
    Weights,
    Settings,
}
