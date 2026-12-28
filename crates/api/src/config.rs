use std::net::{Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;

use inference::InferenceEngine;
use sandbox::SandboxRunner;
use storage::Storage;
use tools::{McpManager, ToolRegistry};
use weights::WeightStore;

/// Storage backend selected for [`ApiConfig`].
#[derive(Default)]
pub(crate) enum StorageSource {
    #[default]
    InMemory,
    DefaultDir,
    DataDir(PathBuf),
    Custom(Arc<Storage>),
}

/// Configuration for building the `localchat` HTTP API backed by the embedded in-process engine,
/// weights store, and local SQLite storage.
pub struct ApiConfig {
    pub(crate) weights: Option<Arc<WeightStore>>,
    pub(crate) engine: Option<Arc<dyn InferenceEngine>>,
    pub(crate) tools: Option<Arc<ToolRegistry>>,
    pub(crate) mcp: Option<Arc<McpManager>>,
    pub(crate) sandbox: Option<Arc<dyn SandboxRunner>>,
    pub(crate) storage_source: StorageSource,
    pub(crate) listen_addr: SocketAddr,
}

impl Default for ApiConfig {
    /// Returns a default [`ApiConfig`] targeting in-memory storage and loopback listen address
    /// `127.0.0.1:8080`.
    fn default() -> Self {
        Self {
            weights: None,
            engine: None,
            tools: None,
            mcp: None,
            sandbox: None,
            storage_source: StorageSource::default(),
            listen_addr: SocketAddr::from((Ipv4Addr::LOCALHOST, 8080)),
        }
    }
}

impl ApiConfig {
    /// Creates an [`ApiConfig`] using the default [`WeightStore`] and [`inference::LlamaCppEngine`]
    /// with an isolated in-memory [`Storage`] unless [`ApiConfig::with_storage`],
    /// [`ApiConfig::with_data_dir`], or [`ApiConfig::with_default_storage`] is called.
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the TCP listen address advertised as the local OpenAI-compatible API base URL
    /// (defaults to `127.0.0.1:8080`).
    pub fn with_listen_addr(mut self, addr: SocketAddr) -> Self {
        self.listen_addr = addr;
        self
    }

    /// Configures the API server to open persistent SQLite storage at the default platform data
    /// directory (or `LOCALCHAT_DATA_DIR`).
    pub fn with_default_storage(mut self) -> Self {
        self.storage_source = StorageSource::DefaultDir;
        self
    }

    /// Configures the API server to open persistent SQLite storage (`localchat.db`) inside `dir`.
    pub fn with_data_dir(mut self, dir: PathBuf) -> Self {
        self.storage_source = StorageSource::DataDir(dir);
        self
    }

    /// Supplies a custom [`Storage`] instance directly.
    pub fn with_storage(mut self, storage: Arc<Storage>) -> Self {
        self.storage_source = StorageSource::Custom(storage);
        self
    }

    /// Supplies a custom [`WeightStore`] instead of constructing [`WeightStore::default`].
    pub fn with_weights(mut self, weights: Arc<WeightStore>) -> Self {
        self.weights = Some(weights);
        self
    }

    /// Supplies a custom [`InferenceEngine`] implementation instead of constructing a default
    /// [`inference::LlamaCppEngine`].
    pub fn with_engine(mut self, engine: Arc<dyn InferenceEngine>) -> Self {
        self.engine = Some(engine);
        self
    }

    /// Supplies a custom [`ToolRegistry`] instead of constructing
    /// [`ToolRegistry::with_default_tools`].
    pub fn with_tools(mut self, tools: Arc<ToolRegistry>) -> Self {
        self.tools = Some(tools);
        self
    }

    /// Supplies a custom [`McpManager`] instead of constructing [`McpManager::new`].
    pub fn with_mcp(mut self, mcp: Arc<McpManager>) -> Self {
        self.mcp = Some(mcp);
        self
    }

    /// Supplies a custom [`SandboxRunner`] implementation instead of constructing a default
    /// [`sandbox::MontySandbox`].
    pub fn with_sandbox(mut self, sandbox: Arc<dyn SandboxRunner>) -> Self {
        self.sandbox = Some(sandbox);
        self
    }
}
