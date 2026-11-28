//! Application screens and root shell composing the `lchat` window: thin [`AppShell`] (`shell`),
//! top navigation bar (`topbar`), and feature folders for `chat`, `weights`, and `settings`.

mod chat;
mod settings;
mod shell;
mod topbar;
mod weights;

pub use shell::AppShell;
