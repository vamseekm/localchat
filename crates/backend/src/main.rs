use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;

use anyhow::{Context, Result};
use backend::{
    BackendConfig, build_router,
    runner::{LlamaServerGuard, default_llama_server_bin},
};
use clap::Parser;
use tokio::net::TcpListener;

#[derive(Debug, Parser)]
#[command(name = "lchat-backend", about = "Local loopback LLM backend and GPUI web server")]
struct Args {
    /// Path to a local GGUF model file to run via llama-server.
    #[arg(long, env = "LCHAT_MODEL")]
    model: Option<PathBuf>,

    /// Optional existing OpenAI-compatible loopback server URL (skips spawning llama-server).
    #[arg(long, env = "LCHAT_UPSTREAM_URL")]
    upstream_url: Option<String>,

    /// Display label when using --upstream-url without --model.
    #[arg(long, env = "LCHAT_MODEL_NAME")]
    model_name: Option<String>,

    /// Path to llama-server binary.
    #[arg(long, env = "LCHAT_LLAMA_SERVER")]
    llama_server_bin: Option<PathBuf>,

    /// Interface IP address for the backend and web UI (defaults to loopback 127.0.0.1).
    #[arg(long, env = "LCHAT_HOST", default_value_t = IpAddr::V4(Ipv4Addr::LOCALHOST))]
    host: IpAddr,

    /// Port for the backend and web UI.
    #[arg(long, env = "LCHAT_PORT", default_value_t = 8080)]
    port: u16,

    /// Optional static directory containing the compiled GPUI WASM bundle.
    #[arg(long, env = "LCHAT_WEB_DIST")]
    web_dist: Option<PathBuf>,
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();

    let (mut guard, upstream_base_url, model_name) = if let Some(upstream_url) = args.upstream_url {
        let name = args
            .model_name
            .or_else(|| args.model.as_deref().map(backend::model_display_name))
            .unwrap_or_else(|| "local-model.gguf".to_string());
        (None, Some(upstream_url), name)
    } else if let Some(model_path) = args.model {
        let bin = args.llama_server_bin.unwrap_or_else(default_llama_server_bin);
        let guard = LlamaServerGuard::spawn(&bin, &model_path).await?;
        let url = guard.base_url().to_string();
        let name = guard.model_name().to_string();
        (Some(guard), Some(url), name)
    } else {
        (None, None, "No model configured".to_string())
    };

    let web_dist = args.web_dist.or_else(|| {
        let default_dist = PathBuf::from("crates/ui/dist");
        default_dist.is_dir().then_some(default_dist)
    });

    let router = build_router(BackendConfig {
        upstream_base_url,
        model_name: model_name.clone(),
        web_dist: web_dist.clone(),
    });

    let addr = SocketAddr::new(args.host, args.port);
    let listener = TcpListener::bind(addr)
        .await
        .with_context(|| format!("failed to bind {addr}"))?;

    println!("lchat backend listening on http://{addr} (model: {model_name})");
    if let Some(dist) = &web_dist {
        println!("serving GPUI web app from {}", dist.display());
    }

    let serve_result = axum::serve(listener, router)
        .with_graceful_shutdown(shutdown_signal())
        .await;

    if let Some(ref mut runner) = guard {
        runner.shutdown().await;
    }

    serve_result.context("backend HTTP server exited with error")
}

async fn shutdown_signal() {
    let _ = tokio::signal::ctrl_c().await;
}
