//! Route handlers for loopback-guarded `/api/mcp-servers` (`GET`, `POST`) and
//! `/api/mcp-servers/{id}` (`PATCH`, `DELETE`, `POST /refresh`).

pub(crate) mod _id;
pub(crate) mod get;
pub(crate) mod post;
