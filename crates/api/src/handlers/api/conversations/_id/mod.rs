//! Route handlers for `/api/conversations/{id}` (`GET`, `PATCH`, `DELETE`),
//! `/api/conversations/{id}/messages` (`POST`), and
//! `/api/conversations/{id}/regenerate` (`POST`).

pub(crate) mod delete;
pub(crate) mod get;
pub(crate) mod messages;
pub(crate) mod patch;
pub(crate) mod regenerate;
