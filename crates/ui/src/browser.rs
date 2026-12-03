#[cfg(target_family = "wasm")]
mod imp {
    use futures::channel::mpsc::{self, UnboundedReceiver};
    use wasm_bindgen::{JsCast, JsValue, closure::Closure};
    use web_sys::{Event, Window};

    /// Owns the browser `popstate` event listener closure and removes it on drop.
    pub(crate) struct PopStateGuard {
        window: Window,
        closure: Closure<dyn FnMut(Event)>,
    }

    impl Drop for PopStateGuard {
        /// Unregisters the `popstate` listener from `window` so no callback leaks on teardown.
        fn drop(&mut self) {
            let _ = self.window.remove_event_listener_with_callback(
                "popstate",
                self.closure.as_ref().unchecked_ref(),
            );
        }
    }

    /// Reads the browser's current `window.location.pathname`, returning `None` if unavailable.
    pub(crate) fn current_path() -> Option<String> {
        web_sys::window()?.location().pathname().ok()
    }

    /// Pushes `path` onto browser session history when it differs from the current pathname.
    pub(crate) fn push_path(path: &str) {
        if current_path().as_deref() == Some(path) {
            return;
        }
        if let Some(history) = web_sys::window().and_then(|win| win.history().ok()) {
            let _ = history.push_state_with_url(&JsValue::NULL, "", Some(path));
        }
    }

    /// Replaces the current browser history entry with `path` when it differs from the current
    /// pathname.
    pub(crate) fn replace_path(path: &str) {
        if current_path().as_deref() == Some(path) {
            return;
        }
        if let Some(history) = web_sys::window().and_then(|win| win.history().ok()) {
            let _ = history.replace_state_with_url(&JsValue::NULL, "", Some(path));
        }
    }

    /// Updates the browser tab's `document.title` when the DOM document is available.
    pub(crate) fn set_document_title(title: &str) {
        if let Some(doc) = web_sys::window().and_then(|win| win.document()) {
            doc.set_title(title);
        }
    }

    /// Subscribes to browser `popstate` events and yields the updated `location.pathname` over an
    /// unbounded channel until the returned [`PopStateGuard`] is dropped.
    pub(crate) fn listen_popstate() -> Option<(UnboundedReceiver<String>, PopStateGuard)> {
        let window = web_sys::window()?;
        let (tx, rx) = mpsc::unbounded();
        let closure = Closure::<dyn FnMut(Event)>::new(move |_event: Event| {
            if let Some(path) = current_path() {
                let _ = tx.unbounded_send(path);
            }
        });
        window
            .add_event_listener_with_callback("popstate", closure.as_ref().unchecked_ref())
            .ok()?;
        Some((rx, PopStateGuard { window, closure }))
    }
}

#[cfg(not(target_family = "wasm"))]
mod imp {
    use futures::channel::mpsc::UnboundedReceiver;

    /// No-op history listener guard on native desktop targets without a browser address bar.
    pub(crate) struct PopStateGuard;

    /// Returns `None` on native desktop targets where no browser URL exists.
    pub(crate) fn current_path() -> Option<String> {
        None
    }

    /// No-op on native desktop targets.
    pub(crate) fn push_path(_path: &str) {}

    /// No-op on native desktop targets.
    pub(crate) fn replace_path(_path: &str) {}

    /// No-op on native desktop targets.
    pub(crate) fn set_document_title(_title: &str) {}

    /// Returns `None` on native desktop targets where no browser `popstate` event exists.
    pub(crate) fn listen_popstate() -> Option<(UnboundedReceiver<String>, PopStateGuard)> {
        None
    }
}

pub(crate) use imp::{
    PopStateGuard, current_path, listen_popstate, push_path, replace_path, set_document_title,
};
