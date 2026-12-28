//! Embedded pure-Rust Python sandbox crate with strict execution guardrails and zero HTTP,
//! storage, inference, or UI coupling.
//!
//! Exports [`SandboxRunner`], [`SandboxFile`], [`BoxFuture`], [`SandboxLimits`],
//! [`SandboxError`], and the default [`MontySandbox`] implementation.

mod error;
mod interface;
mod limits;
mod monty;
mod vfs;

pub use error::SandboxError;
pub use interface::{BoxFuture, SandboxFile, SandboxRunner};
pub use limits::SandboxLimits;
pub use monty::MontySandbox;
