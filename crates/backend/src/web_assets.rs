use axum::{
    Router,
    http::{StatusCode, Uri, header},
    response::{IntoResponse, Response},
};
use tower_http::compression::CompressionLayer;

include!(concat!(env!("OUT_DIR"), "/embedded_web.rs"));

/// Attaches compiled-in SvelteKit static assets onto an API router.
pub struct WebAssets;

impl WebAssets {
    /// Returns `true` when compiled SvelteKit assets were embedded into this binary.
    pub fn has_embedded() -> bool {
        !EMBEDDED_WEB_ASSETS.is_empty()
    }

    /// Attaches compiled-in SvelteKit assets onto `router` when present, returning the
    /// unmodified router if the binary was built without a web bundle.
    pub fn attach(router: Router) -> Router {
        if EMBEDDED_WEB_ASSETS.is_empty() {
            return router;
        }
        Self::attach_embedded(router, EMBEDDED_WEB_ASSETS)
    }

    /// Attaches an explicit static asset slice onto `router` with SPA `index.html` fallback and
    /// gzip compression, leaving `/api/*` routes uncompressed so SSE streams flush immediately.
    pub fn attach_embedded(
        router: Router,
        assets: &'static [(&'static str, &'static [u8])],
    ) -> Router {
        let static_router = Router::new()
            .fallback(move |uri: Uri| async move { serve_embedded_asset(assets, uri.path()) })
            .layer(CompressionLayer::new());
        router.merge(static_router)
    }
}

/// Resolves `raw_path` against `assets`, falling back to `index.html` for SPA client routes.
///
/// Returns `404 Not Found` for unknown `/api/*` paths, missing static filenames with extensions,
/// or when neither the requested asset nor `index.html` exists in `assets`.
fn serve_embedded_asset(
    assets: &'static [(&'static str, &'static [u8])],
    raw_path: &str,
) -> Response {
    // Normalize the request path, mapping "/" to "index.html".
    let trimmed = raw_path.trim_start_matches('/');
    let lookup = if trimmed.is_empty() {
        "index.html"
    } else {
        trimmed
    };

    // Match the exact embedded file first, or fall back to index.html only for SPA page routes.
    let selected = assets.iter().find(|(path, _)| *path == lookup).or_else(|| {
        should_fallback_to_index(lookup)
            .then(|| assets.iter().find(|(path, _)| *path == "index.html"))
            .flatten()
    });

    let Some((path, bytes)) = selected else {
        return StatusCode::NOT_FOUND.into_response();
    };

    // Infer the MIME type from the selected filename and return the embedded bytes.
    let content_type = mime_guess::from_path(path)
        .first_or_octet_stream()
        .to_string();
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, content_type)],
        *bytes,
    )
        .into_response()
}

/// Returns `true` when an unmatched `lookup` path is an SPA page route eligible for `index.html`
/// fallback, excluding `/api/*` and `/v1/*` endpoints and missing static asset filenames.
fn should_fallback_to_index(lookup: &str) -> bool {
    let normalized = lookup.trim_end_matches('/');
    if normalized == "api"
        || normalized.starts_with("api/")
        || normalized == "v1"
        || normalized.starts_with("v1/")
    {
        return false;
    }
    let last_segment = normalized.rsplit('/').next().unwrap_or("");
    !last_segment.contains('.')
}
