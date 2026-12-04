//! Route handlers for `/api/weights/{id}` and its action sub-routes (`cancel`, `download`, `load`,
//! `pause`).

pub(crate) mod cancel;
pub(crate) mod delete;
pub(crate) mod download;
pub(crate) mod load;
pub(crate) mod pause;
