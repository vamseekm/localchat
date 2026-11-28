#![cfg_attr(target_family = "wasm", no_main)]

mod client;
mod input;
mod state;
mod theme;
mod view;

use gpui::{App, Bounds, WindowBounds, WindowOptions, prelude::*, px, size};

#[cfg(target_family = "wasm")]
fn load_fonts(cx: &App) -> bool {
    use std::borrow::Cow;
    let fonts = vec![
        Cow::Borrowed(include_bytes!("../assets/fonts/IBMPlexSans-Regular.ttf").as_slice()),
        Cow::Borrowed(include_bytes!("../assets/fonts/IBMPlexSans-SemiBold.ttf").as_slice()),
    ];
    if let Err(err) = cx.text_system().add_fonts(fonts) {
        web_sys::console::error_1(&format!("failed to load fonts: {err:#}").into());
        return false;
    }
    true
}

#[cfg(not(target_family = "wasm"))]
fn load_fonts(_cx: &App) -> bool {
    true
}

fn run_app(api_base_url: String) {
    #[cfg(target_family = "wasm")]
    let app = gpui_platform::single_threaded_web();
    #[cfg(not(target_family = "wasm"))]
    let app = gpui_platform::application();

    app.run(move |cx: &mut App| {
        if !load_fonts(cx) {
            return;
        }
        input::bind_keys(cx);
        let bounds = Bounds::centered(None, size(px(960.0), px(720.0)), cx);
        let url = api_base_url.clone();
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            move |window, cx| cx.new(|cx| view::ChatView::new(url.clone(), window, cx)),
        )
        .expect("failed to open lchat window");
        cx.activate(true);
    });
}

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

#[cfg(not(target_family = "wasm"))]
fn main() {
    run_app(parse_backend_url());
}

#[cfg(target_family = "wasm")]
#[wasm_bindgen::prelude::wasm_bindgen(start)]
pub fn start() {
    gpui_platform::web_init();
    run_app(String::new());
}
