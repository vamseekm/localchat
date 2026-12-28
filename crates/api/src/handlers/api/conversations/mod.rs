//! Route handlers for `/api/conversations` (`GET`, `POST`), `/api/conversations/search` (`GET`),
//! and `/api/conversations/{id}` (`GET`, `PATCH`, `DELETE`, `/fork`, `/messages`,
//! `/messages/{message_id}/edit`, and `/regenerate`).

pub(crate) mod _id;
pub(crate) mod get;
pub(crate) mod post;
pub(crate) mod search;
