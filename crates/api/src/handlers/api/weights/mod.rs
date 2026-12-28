//! Route handlers for `/api/weights`, `/api/weights/status`, `/api/weights/search`,
//! `/api/weights/search/files`, `/api/weights/download`, `/api/weights/vision/download`,
//! `/api/weights/local`, `/api/weights/unload`, and nested `/api/weights/{id}` (`_id`) endpoints.

pub(crate) mod _id;
pub(crate) mod download;
pub(crate) mod get;
pub(crate) mod local;
pub(crate) mod search;
pub(crate) mod status;
pub(crate) mod unload;
pub(crate) mod vision;
