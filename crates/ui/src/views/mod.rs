//! GPUI view components composing the `lchat` application window: top navigation bar (`topbar`),
//! collapsible conversation history sidebar (`sidebar`), Chat page (`chat`), Weights download page
//! (`weights`), Settings page (`settings`), and the coordinating root [`ChatView`] (`shell`).

mod chat;
mod settings;
mod shell;
mod sidebar;
mod topbar;
mod weights;

pub use shell::ChatView;
