//! Route handlers for `/api/conversations` (`GET`, `POST`) and `/api/conversations/{id}`
//! (`GET`, `PATCH`, `DELETE`, `/messages`, and `/regenerate`).

pub(crate) mod _id;
pub(crate) mod get;
pub(crate) mod post;
