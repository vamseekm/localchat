use std::path::{Path, PathBuf};
use std::process::Stdio;

use anyhow::{Context, Result};
use tokio::net::TcpListener;
use tokio::process::{Child, Command};

/// Owns a child `llama-server` process on loopback and terminates it on drop.
pub struct LlamaServerGuard {
    child: Child,
    base_url: String,
    model_name: String,
}

impl LlamaServerGuard {
    pub async fn spawn(llama_server_bin: &Path, model_path: &Path) -> Result<Self> {
        anyhow::ensure!(
            model_path.is_file(),
            "model file does not exist: {}",
            model_path.display()
        );

        let port = pick_free_loopback_port().await?;
        let model_name = crate::model_display_name(model_path);

        let mut cmd = Command::new(llama_server_bin);
        cmd.arg("--model")
            .arg(model_path)
            .arg("--host")
            .arg("127.0.0.1")
            .arg("--port")
            .arg(port.to_string())
            .stdin(Stdio::null())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit())
            .kill_on_drop(true);

        let child = cmd.spawn().with_context(|| {
            format!(
                "failed to start llama-server binary `{}`",
                llama_server_bin.display()
            )
        })?;

        Ok(Self {
            child,
            base_url: format!("http://127.0.0.1:{port}"),
            model_name,
        })
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    pub fn model_name(&self) -> &str {
        &self.model_name
    }

    pub async fn shutdown(&mut self) {
        let _ = self.child.start_kill();
        let _ = self.child.wait().await;
    }
}

impl Drop for LlamaServerGuard {
    fn drop(&mut self) {
        let _ = self.child.start_kill();
    }
}

pub fn default_llama_server_bin() -> PathBuf {
    for candidate in ["/opt/homebrew/bin/llama-server", "/usr/local/bin/llama-server"] {
        let path = PathBuf::from(candidate);
        if path.is_file() {
            return path;
        }
    }
    PathBuf::from("llama-server")
}

async fn pick_free_loopback_port() -> Result<u16> {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .context("failed to allocate local port for llama-server")?;
    Ok(listener.local_addr()?.port())
}
