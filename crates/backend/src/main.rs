use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;

use anyhow::{Context, Result};
use api::{ApiConfig, ApiServer};
use backend::WebAssets;
use clap::Parser;
use tokio::net::TcpListener;

#[derive(Debug, Parser)]
#[command(
    name = "localchat",
    about = "Self-contained local LLM server with embedded GGUF inference and SvelteKit web UI"
)]
struct Args {
    /// Interface IP address for the server and web UI (defaults to loopback 127.0.0.1).
    #[arg(long, env = "LOCALCHAT_HOST", default_value_t = IpAddr::V4(Ipv4Addr::LOCALHOST))]
    host: IpAddr,

    /// Port for the server and web UI.
    #[arg(long, env = "LOCALCHAT_PORT", default_value_t = 8080)]
    port: u16,

    /// Directory for local SQLite settings and conversation history (defaults to platform app data).
    #[arg(long, env = "LOCALCHAT_DATA_DIR")]
    data_dir: Option<PathBuf>,
}

/// Parses CLI/environment configuration, opens local SQLite storage, builds the HTTP API and
/// embedded web asset router, kicks off optional background weights restore, and serves requests
/// until `Ctrl-C`.
///
/// # Errors
/// Returns an error if SQLite storage initialization fails, TCP binding to `host:port` fails, or
/// the `axum` HTTP server exits with an I/O error.
#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();

    // Bind TCP first so ephemeral ports (`--port 0`) populate the real Local API base URL.
    let addr = SocketAddr::new(args.host, args.port);
    let listener = TcpListener::bind(addr)
        .await
        .with_context(|| format!("failed to bind {addr}"))?;
    let bound_addr = listener.local_addr().unwrap_or(addr);

    // Open persistent local storage and kick off optional cached weights restore in the background.
    let api_config = match args.data_dir {
        Some(dir) => ApiConfig::new().with_data_dir(dir),
        None => ApiConfig::new().with_default_storage(),
    }
    .with_listen_addr(bound_addr);
    let (api_router, restore_task, shutdown_task) = ApiServer::build_with_lifecycle(api_config)
        .await
        .map_err(anyhow::Error::msg)
        .context("failed to initialize local backend storage")?;
    tokio::spawn(restore_task);

    // Mount compiled-in SvelteKit assets onto the API router.
    let router = WebAssets::attach(api_router);

    println!("localchat server listening on http://{bound_addr}");
    if WebAssets::has_embedded() {
        println!("serving embedded SvelteKit web app from binary");
    } else {
        println!("no web bundle found (run `just web` to build and serve the web app)");
    }

    // Serve HTTP traffic with peer ConnectInfo until Ctrl-C triggers graceful shutdown, then
    // terminate any live local MCP server process groups cleanly before process exit.
    let serve_result = axum::serve(
        listener,
        router.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal())
    .await
    .context("backend HTTP server exited with error");
    shutdown_task.await;
    serve_result
}

/// Waits for `Ctrl-C` (`SIGINT`) or Unix `SIGTERM` to trigger graceful HTTP server shutdown and
/// local MCP process-group cleanup.
///
/// Ignores signal installation errors by resolving when the signal future completes.
async fn shutdown_signal() {
    #[cfg(unix)]
    {
        let ctrl_c = async {
            let _ = tokio::signal::ctrl_c().await;
        };
        let terminate = async {
            if let Ok(mut sigterm) =
                tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            {
                let _ = sigterm.recv().await;
            } else {
                std::future::pending::<()>().await;
            }
        };
        tokio::select! {
            _ = ctrl_c => {}
            _ = terminate => {}
        }
    }

    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}
