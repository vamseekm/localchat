#![cfg_attr(target_family = "wasm", no_main)]

/// Resolves the backend base URL for the native desktop client from `--backend` / `--backend=<url>`,
/// falling back to `LCHAT_BACKEND` and finally `"http://127.0.0.1:8080"`.
#[cfg(not(target_family = "wasm"))]
fn parse_backend_url() -> String {
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--backend"
            && let Some(val) = args.next()
        {
            return val;
        }
        if let Some(val) = arg.strip_prefix("--backend=") {
            return val.to_string();
        }
    }
    std::env::var("LCHAT_BACKEND").unwrap_or_else(|_| "http://127.0.0.1:8080".to_string())
}

/// Native desktop binary entry point that starts [`ui::LchatApp`] against the resolved backend URL.
#[cfg(not(target_family = "wasm"))]
fn main() {
    ui::LchatApp::run(parse_backend_url());
}

/// WebAssembly entry point invoked automatically by `wasm-bindgen` to initialize GPUI Web and run
/// [`ui::LchatApp`] against same-origin `/api/*` endpoints.
#[cfg(target_family = "wasm")]
#[wasm_bindgen::prelude::wasm_bindgen(start)]
pub fn start() {
    gpui_platform::web_init();
    ui::LchatApp::run(String::new());
}
