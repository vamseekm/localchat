use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use axum::{
    Router,
    extract::DefaultBodyLimit,
    middleware,
    routing::{delete, get, patch, post},
};
use inference::{InferenceEngine, LlamaCppEngine};
use protocol::{ATTACHMENT_MAX_IMAGE_UPLOAD_BYTES, ATTACHMENT_MAX_PDF_UPLOAD_BYTES};
use sandbox::{MontySandbox, SandboxRunner};
use storage::Storage;
use tools::{McpManager, ToolRegistry};
use weights::WeightStore;

use crate::{
    config::{ApiConfig, StorageSource},
    handlers::{api, v1},
    loopback, openai,
    state::{AppState, to_mcp_config},
};

/// Boxed background startup task returned by [`ApiServer::build_with_restore`] and
/// [`ApiServer::build_with_lifecycle`].
pub type StartupTask = Pin<Box<dyn Future<Output = ()> + Send + 'static>>;

/// Boxed graceful shutdown task returned by [`ApiServer::build_with_lifecycle`] to stop any
/// running local MCP child process groups cleanly before process exit.
pub type ShutdownTask = Pin<Box<dyn Future<Output = ()> + Send + 'static>>;

/// Entry point for building the `localchat` `/api/*` router.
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
        let (router, restore, _shutdown) = Self::build_with_lifecycle(config).await?;
        Ok((router, restore))
    }

    /// Builds the `/api/*` router alongside its background startup restore task and graceful
    /// shutdown task (which terminates any live local MCP server process groups cleanly).
    ///
    /// # Errors
    /// Returns a human-readable error string if opening or migrating SQLite storage fails.
    pub async fn build_with_lifecycle(
        config: ApiConfig,
    ) -> Result<(Router, StartupTask, ShutdownTask), String> {
        // Resolve domain dependencies (storage, inference engine, weights cache, and MCP manager).
        let storage = resolve_storage(&config).await?;
        let engine: Arc<dyn InferenceEngine> = config
            .engine
            .unwrap_or_else(|| Arc::new(LlamaCppEngine::new()));
        let weights = config
            .weights
            .unwrap_or_else(|| Arc::new(WeightStore::default()));
        let linked_weights = storage
            .list_local_weights()
            .await
            .map_err(|err| err.to_string())?;
        weights.load_linked_weights(linked_weights);
        let initial_settings = storage
            .get_settings()
            .await
            .map_err(|err| err.to_string())?;
        weights.set_context_config(
            initial_settings.context_length,
            initial_settings.kv_cache_quant,
        );
        let sandbox: Arc<dyn SandboxRunner> = config
            .sandbox
            .unwrap_or_else(|| Arc::new(MontySandbox::new()));
        let tools = config
            .tools
            .unwrap_or_else(|| Arc::new(ToolRegistry::with_default_tools(Arc::clone(&sandbox))));
        let mcp = config.mcp.unwrap_or_else(McpManager::new);
        let stored_mcp = storage
            .list_mcp_servers()
            .await
            .map_err(|err| err.to_string())?;
        mcp.sync_configs(stored_mcp.iter().map(to_mcp_config).collect());

        let shutdown_mcp = Arc::clone(&mcp);
        let state = Arc::new(AppState {
            engine,
            weights,
            storage,
            tools,
            mcp,
            sandbox,
            listen_addr: config.listen_addr,
        });
        let restore_state = Arc::clone(&state);

        // Wire loopback-only MCP management routes behind the fail-closed loopback guard.
        let mcp_router = Router::new()
            .route(
                "/",
                get(api::mcp_servers::get::handle).post(api::mcp_servers::post::handle),
            )
            .route(
                "/{id}",
                patch(api::mcp_servers::_id::patch::handle)
                    .delete(api::mcp_servers::_id::delete::handle),
            )
            .route(
                "/{id}/refresh",
                post(api::mcp_servers::_id::refresh::post::handle),
            )
            .layer(middleware::from_fn(loopback::mcp_middleware));

        // Wire optional loopback-only OpenAI-compatible `/v1/*` routes behind the access guard.
        let v1_router = Router::new()
            .route("/models", get(v1::models::get::handle))
            .route("/models/{id}", get(v1::models::_id::get::handle))
            .route(
                "/chat/completions",
                post(v1::chat::completions::post::handle),
            )
            .fallback(v1::fallback::handle)
            .method_not_allowed_fallback(v1::fallback::method_not_allowed)
            .layer(middleware::from_fn_with_state(
                Arc::clone(&state),
                openai::guard::middleware,
            ));

        // Wire all `/api/*` and `/v1/*` routes against the shared application state.
        let attachment_body_limit =
            ATTACHMENT_MAX_PDF_UPLOAD_BYTES.max(ATTACHMENT_MAX_IMAGE_UPLOAD_BYTES) + 64 * 1024;
        let router = Router::new()
            .route("/api/health", get(api::health::get::handle))
            .route(
                "/api/attachments",
                post(api::attachments::post::handle)
                    .layer(DefaultBodyLimit::max(attachment_body_limit)),
            )
            .route(
                "/api/attachments/{id}",
                get(api::attachments::_id::get::handle)
                    .delete(api::attachments::_id::delete::handle),
            )
            .route(
                "/api/attachments/{id}/content",
                get(api::attachments::_id::content::get::handle),
            )
            .route("/api/chat", post(api::chat::post::handle))
            .route("/api/sandbox/run", post(api::sandbox::run::post::handle))
            .route("/api/weights", get(api::weights::get::handle))
            .route(
                "/api/weights/status",
                get(api::weights::status::get::handle),
            )
            .route(
                "/api/weights/search",
                get(api::weights::search::get::handle),
            )
            .route(
                "/api/weights/search/files",
                get(api::weights::search::files::get::handle),
            )
            .route(
                "/api/weights/download",
                post(api::weights::download::post::handle),
            )
            .route(
                "/api/weights/vision/download",
                post(api::weights::vision::download::post::handle),
            )
            .route(
                "/api/weights/local",
                post(api::weights::local::post::handle),
            )
            .route(
                "/api/weights/unload",
                post(api::weights::unload::post::handle),
            )
            .route(
                "/api/weights/{id}/download",
                post(api::weights::_id::download::post::handle),
            )
            .route(
                "/api/weights/{id}/pause",
                post(api::weights::_id::pause::post::handle),
            )
            .route(
                "/api/weights/{id}/cancel",
                post(api::weights::_id::cancel::post::handle),
            )
            .route(
                "/api/weights/{id}/load",
                post(api::weights::_id::load::post::handle),
            )
            .route(
                "/api/weights/{id}",
                delete(api::weights::_id::delete::handle),
            )
            .route(
                "/api/settings",
                get(api::settings::get::handle).patch(api::settings::patch::handle),
            )
            .route(
                "/api/settings/selection-tickets",
                post(api::settings::selection_tickets::post::handle),
            )
            .route(
                "/api/settings/openai-api-key/rotate",
                post(api::settings::openai_api_key::rotate::post::handle),
            )
            .route(
                "/api/prompt-presets",
                get(api::prompt_presets::get::handle).post(api::prompt_presets::post::handle),
            )
            .route(
                "/api/prompt-presets/{id}",
                patch(api::prompt_presets::_id::patch::handle)
                    .delete(api::prompt_presets::_id::delete::handle),
            )
            .route(
                "/api/conversations",
                get(api::conversations::get::handle).post(api::conversations::post::handle),
            )
            .route(
                "/api/conversations/search",
                get(api::conversations::search::get::handle),
            )
            .route(
                "/api/conversations/{id}",
                get(api::conversations::_id::get::handle)
                    .patch(api::conversations::_id::patch::handle)
                    .delete(api::conversations::_id::delete::handle),
            )
            .route(
                "/api/conversations/{id}/export",
                get(api::conversations::_id::export::get::handle),
            )
            .route(
                "/api/conversations/{id}/fork",
                post(api::conversations::_id::fork::post::handle),
            )
            .route(
                "/api/conversations/{id}/messages",
                post(api::conversations::_id::messages::post::handle),
            )
            .route(
                "/api/conversations/{id}/messages/{message_id}/edit",
                post(api::conversations::_id::messages::_message_id::edit::post::handle),
            )
            .route(
                "/api/conversations/{id}/regenerate",
                post(api::conversations::_id::regenerate::post::handle),
            )
            .nest("/api/mcp-servers", mcp_router)
            .nest("/v1", v1_router)
            .with_state(state);

        // Return the background startup restore task so callers can bind HTTP before cleaning up
        // expired staged drafts, auto-resuming persisted downloads, and loading active weights.
        let restore: StartupTask = Box::pin(async move {
            cleanup_expired_staged_attachments(&restore_state).await;
            restore_state.weights.resume_queued_downloads();
            restore_saved_weights(restore_state).await;
        });
        let shutdown: ShutdownTask = Box::pin(async move {
            shutdown_mcp.shutdown_all().await;
        });
        Ok((router, restore, shutdown))
    }
}

/// Resolves the configured [`Storage`] backend: explicit instance, explicit data directory,
/// platform default directory, or isolated in-memory database.
///
/// # Errors
/// Returns an error string if opening or migrating SQLite fails.
async fn resolve_storage(config: &ApiConfig) -> Result<Arc<Storage>, String> {
    let storage = match &config.storage_source {
        StorageSource::Custom(storage) => return Ok(Arc::clone(storage)),
        StorageSource::DataDir(dir) => Storage::open_in_dir(dir).await,
        StorageSource::DefaultDir => Storage::open_default().await,
        StorageSource::InMemory => Storage::in_memory().await,
    };
    storage.map(Arc::new).map_err(|err| err.to_string())
}

/// Soft-deletes unattached staged file drafts older than 24 hours on startup.
async fn cleanup_expired_staged_attachments(state: &AppState) {
    const STAGED_ATTACHMENT_TTL_MS: i64 = 24 * 60 * 60 * 1000;
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0);
    let cutoff_ms = now_ms.saturating_sub(STAGED_ATTACHMENT_TTL_MS);
    let _ = state
        .storage
        .cleanup_expired_staged_attachments(cutoff_ms)
        .await;
}

/// Configures the persisted idle auto-unload timeout and auto-loads the saved `active_weight_id`
/// into the inference engine when enabled and still cached locally; ignores missing/removed weights
/// so startup stays resilient.
async fn restore_saved_weights(state: Arc<AppState>) {
    // Load persisted settings and apply idle auto-unload even when startup auto-load is off.
    let Ok(settings) = state.storage.get_settings().await else {
        return;
    };
    state.apply_idle_unload_minutes(settings.idle_unload_minutes);
    if !settings.auto_load_last_weights {
        return;
    }
    let Some(weight_id) = settings.active_weight_id else {
        return;
    };

    // Resolve cached files locally and load them; ignore missing cache so startup never fails.
    if let Ok(target) = state.resolve_weights_target(&weight_id) {
        let _ = state.engine.load_weights(target).await;
    }
}
