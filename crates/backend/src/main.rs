use std::net::{IpAddr, Ipv4Addr, SocketAddr};

use anyhow::{Context, Result};
use api::{ApiConfig, ApiServer};
use backend::WebAssets;
use clap::Parser;
use tokio::net::TcpListener;

#[derive(Debug, Parser)]
#[command(
    name = "lchat-backend",
    about = "Self-contained local LLM server with embedded llama.cpp inference and GPUI web UI"
)]
struct Args {
    /// Interface IP address for the server and web UI (defaults to loopback 127.0.0.1).
    #[arg(long, env = "LCHAT_HOST", default_value_t = IpAddr::V4(Ipv4Addr::LOCALHOST))]
    host: IpAddr,

    /// Port for the server and web UI.
    #[arg(long, env = "LCHAT_PORT", default_value_t = 8080)]
    port: u16,
}

/// Parses CLI/environment configuration, builds the HTTP API and embedded web asset router, and
/// serves requests until `Ctrl-C`.
///
/// # Errors
/// Returns an error if TCP binding to `host:port` fails or the `axum` HTTP server exits with an
/// I/O error.
#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();

    let api_router = ApiServer::build(ApiConfig::new());
    let router = WebAssets::attach(api_router);

    let addr = SocketAddr::new(args.host, args.port);
    let listener = TcpListener::bind(addr)
        .await
        .with_context(|| format!("failed to bind {addr}"))?;

    println!("lchat server listening on http://{addr}");
    if WebAssets::has_embedded() {
        println!("serving embedded GPUI web app from binary");
    } else {
        println!("no web bundle found (run `just web-build` to embed the GPUI web app)");
    }

    axum::serve(listener, router)
        .with_graceful_shutdown(shutdown_signal())
        .await
        .context("backend HTTP server exited with error")
}

/// Waits for a process `Ctrl-C` termination signal to trigger graceful HTTP server shutdown.
///
/// Ignores signal installation errors by resolving when the future completes.
async fn shutdown_signal() {
    let _ = tokio::signal::ctrl_c().await;
}
