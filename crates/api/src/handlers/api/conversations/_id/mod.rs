//! Route handlers for `/api/conversations/{id}` (`GET`, `PATCH`, `DELETE`),
//! `/api/conversations/{id}/export` (`GET`),
//! `/api/conversations/{id}/fork` (`POST`),
//! `/api/conversations/{id}/messages` (`POST`),
//! `/api/conversations/{id}/messages/{message_id}/edit` (`POST`), and
//! `/api/conversations/{id}/regenerate` (`POST`).

pub(crate) mod delete;
pub(crate) mod export;
pub(crate) mod fork;
pub(crate) mod get;
pub(crate) mod messages;
pub(crate) mod patch;
pub(crate) mod regenerate;
