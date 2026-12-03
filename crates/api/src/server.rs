use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use axum::{
    Router,
    routing::{delete, get, post},
};
use inference::{InferenceEngine, LlamaCppEngine, WeightsTarget};
use storage::Storage;
use weights::WeightStore;

use crate::{
    config::{ApiConfig, StorageSource},
    handlers,
    state::AppState,
};

/// Boxed background startup task returned by [`ApiServer::build_with_restore`].
pub type StartupTask = Pin<Box<dyn Future<Output = ()> + Send + 'static>>;

/// Entry point for building the `lchat` `/api/*` router.
pub struct ApiServer;

impl ApiServer {
    /// Builds the `/api/*` router backed by the configured (or default) [`InferenceEngine`],
    /// [`WeightStore`], and [`Storage`].
    ///
    /// # Panics
    /// Panics if persistent or in-memory [`Storage`] initialization fails. Prefer
    /// [`ApiServer::build_with_restore`] in binary entry points to handle storage errors cleanly.
    pub async fn build(config: ApiConfig) -> Router {
        let (router, _restore) = Self::build_with_restore(config)
            .await
            .expect("failed to initialize API server storage");
        router
    }

    /// Builds the `/api/*` router and returns an async startup task that auto-loads the last saved
    /// weights in the background when `auto_load_last_weights` is enabled and the files are cached.
    ///
    /// # Errors
    /// Returns a human-readable error string if opening or migrating SQLite storage fails.
    pub async fn build_with_restore(config: ApiConfig) -> Result<(Router, StartupTask), String> {
        // Resolve domain dependencies (storage, inference engine, and weights cache).
        let storage = resolve_storage(&config).await?;
        let engine: Arc<dyn InferenceEngine> = config
            .engine
            .unwrap_or_else(|| Arc::new(LlamaCppEngine::new()));
        let weights = config
            .weights
            .unwrap_or_else(|| Arc::new(WeightStore::default()));

        let state = Arc::new(AppState {
            engine,
            weights,
            storage,
        });
        let restore_state = Arc::clone(&state);

        // Wire all `/api/*` routes against the shared application state.
        let router = Router::new()
            .route("/api/health", get(handlers::api::health::get::handle))
            .route("/api/chat", post(handlers::api::chat::post::handle))
            .route("/api/weights", get(handlers::api::weights::get::handle))
            .route(
                "/api/weights/status",
                get(handlers::api::weights::status::get::handle),
            )
            .route(
                "/api/weights/search",
                get(handlers::api::weights::search::get::handle),
            )
            .route(
                "/api/weights/search/files",
                get(handlers::api::weights::search::files::get::handle),
            )
            .route(
                "/api/weights/download",
                post(handlers::api::weights::download::post::handle),
            )
            .route(
                "/api/weights/{id}/download",
                post(handlers::api::weights::_id::download::post::handle),
            )
            .route(
                "/api/weights/{id}/cancel",
                post(handlers::api::weights::_id::cancel::post::handle),
            )
            .route(
                "/api/weights/{id}/load",
                post(handlers::api::weights::_id::load::post::handle),
            )
            .route(
                "/api/weights/{id}",
                delete(handlers::api::weights::_id::delete::handle),
            )
            .route(
                "/api/settings",
                get(handlers::api::settings::get::handle)
                    .patch(handlers::api::settings::patch::handle),
            )
            .route(
                "/api/conversations",
                get(handlers::api::conversations::get::handle)
                    .post(handlers::api::conversations::post::handle),
            )
            .route(
                "/api/conversations/{id}",
                get(handlers::api::conversations::_id::get::handle)
                    .patch(handlers::api::conversations::_id::patch::handle)
                    .delete(handlers::api::conversations::_id::delete::handle),
            )
            .route(
                "/api/conversations/{id}/messages",
                post(handlers::api::conversations::_id::messages::post::handle),
            )
            .with_state(state);

        // Return the background startup restore task so callers can bind HTTP before loading weights.
        let restore: StartupTask = Box::pin(async move {
            restore_saved_weights(restore_state).await;
        });
        Ok((router, restore))
    }
}

/// Resolves the configured [`Storage`] backend: explicit instance, explicit data directory,
/// platform default directory, or isolated in-memory database.
///
/// # Errors
/// Returns an error string if opening or migrating SQLite fails.
async fn resolve_storage(config: &ApiConfig) -> Result<Arc<Storage>, String> {
    match &config.storage_source {
        StorageSource::Custom(storage) => Ok(Arc::clone(storage)),
        StorageSource::DataDir(dir) => Storage::open_in_dir(dir)
            .await
            .map(Arc::new)
            .map_err(|err| err.to_string()),
        StorageSource::DefaultDir => Storage::open_default()
            .await
            .map(Arc::new)
            .map_err(|err| err.to_string()),
        StorageSource::InMemory => Storage::in_memory()
            .await
            .map(Arc::new)
            .map_err(|err| err.to_string()),
    }
}

/// Auto-loads the saved `active_weight_id` into the inference engine when enabled and still cached
/// locally; ignores missing/removed weights so startup stays resilient.
async fn restore_saved_weights(state: Arc<AppState>) {
    // Skip restore when settings cannot be read, auto-load is disabled, or no weight was saved.
    let Ok(settings) = state.storage.get_settings().await else {
        return;
    };
    if !settings.auto_load_last_weights {
        return;
    }
    let Some(weight_id) = settings.active_weight_id else {
        return;
    };

    // Resolve cached files locally and load them; ignore missing cache so startup never fails.
    let Ok(resolved) = state.weights.resolve_loadable(&weight_id) else {
        return;
    };
    let target = WeightsTarget {
        name: resolved.name,
        format: resolved.format,
        path: resolved.path,
    };
    let _ = state.engine.load_weights(target).await;
}
