//! Route handlers for `/api/conversations/{id}` (`GET`, `PATCH`, `DELETE`) and
//! `/api/conversations/{id}/messages` (`POST`).

pub(crate) mod delete;
pub(crate) mod get;
pub(crate) mod messages;
pub(crate) mod patch;
