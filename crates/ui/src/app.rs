use gpui::{App, Bounds, WindowBounds, WindowOptions, prelude::*, px, size};

use crate::{input, screens};

/// Loads bundled IBM Plex Sans font files into GPUI's WebAssembly text system.
///
/// Logs an error to the browser console and returns `false` if font registration fails.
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

/// No-op font loader on native desktop targets where system fonts are available directly.
#[cfg(not(target_family = "wasm"))]
fn load_fonts(_cx: &App) -> bool {
    true
}

/// Shared GPUI application launcher for desktop and WebAssembly targets.
pub struct LchatApp;

impl LchatApp {
    /// Launches the GPUI event loop, binds prompt input keys, and opens the main `lchat` window
    /// talking to `api_base_url` (empty string for same-origin browser requests).
    ///
    /// Returns early without opening a window if WebAssembly font registration fails.
    ///
    /// # Panics
    /// Panics if GPUI fails to open the initial application window.
    pub fn run(api_base_url: String) {
        // Select the single-threaded web platform on wasm32 or the native desktop GPUI runner.
        #[cfg(target_family = "wasm")]
        let app = gpui_platform::single_threaded_web();
        #[cfg(not(target_family = "wasm"))]
        let app = gpui_platform::application();

        app.run(move |cx: &mut App| {
            // Register bundled fonts (wasm32) and input keybindings before creating the window.
            if !load_fonts(cx) {
                return;
            }
            input::bind_keys(cx);

            // Open the centered root AppShell window and bring the application to focus.
            let bounds = Bounds::centered(None, size(px(960.0), px(720.0)), cx);
            let url = api_base_url.clone();
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    ..Default::default()
                },
                move |window, cx| cx.new(|cx| screens::AppShell::new(url.clone(), window, cx)),
            )
            .expect("failed to open lchat window");
            cx.activate(true);
        });
    }
}
