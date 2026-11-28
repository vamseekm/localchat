//! GPUI view components composing the `lchat` application window: top navigation bar (`topbar`),
//! Chat page (`chat`), Weights download page (`weights`), and the coordinating root [`ChatView`]
//! (`shell`).

mod chat;
mod shell;
mod topbar;
mod weights;

pub use shell::ChatView;
