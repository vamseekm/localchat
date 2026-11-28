use std::time::Duration;

use gpui::Context;
use protocol::WeightsResponse;

use crate::client;

use super::super::AppShell;

impl AppShell {
    /// Fetches `GET /api/weights` asynchronously and applies the resulting snapshot or error banner.
    pub(in crate::screens) fn refresh_weights(&mut self, cx: &mut Context<Self>) {
        let base_url = self.api_base_url.clone();
        self._weights_task = Some(cx.spawn(async move |this, cx| {
            let result = client::fetch_weights(&base_url).await;
            let _ = this.update(cx, |view, cx| {
                view.apply_weights_update(result, cx);
            });
        }));
    }

    /// Applies a weights API `result` to [`WeightsState`](crate::state::WeightsState), starts or
    /// stops background download polling accordingly, and schedules a GPUI re-render.
    fn apply_weights_update(
        &mut self,
        result: Result<WeightsResponse, String>,
        cx: &mut Context<Self>,
    ) {
        self.weights.apply_response(result);
        self.sync_download_polling(cx);
        cx.notify();
    }

    /// Runs a 400 ms polling loop against `GET /api/weights` only while at least one weights
    /// download is active, cancelling the loop automatically once no active downloads remain.
    fn sync_download_polling(&mut self, cx: &mut Context<Self>) {
        // Cancel polling when idle or skip spawning a duplicate loop if one is already running.
        if !self.weights.has_active_downloads() {
            self._weights_poll_task = None;
            return;
        }
        if self._weights_poll_task.is_some() {
            return;
        }

        // Poll GET /api/weights every 400 ms until all active downloads complete, fail, or cancel.
        let base_url = self.api_base_url.clone();
        self._weights_poll_task = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(400))
                    .await;
                let result = client::fetch_weights(&base_url).await;
                let keep_going = this
                    .update(cx, |view, cx| {
                        view.weights.apply_response(result);
                        cx.notify();
                        view.weights.has_active_downloads()
                    })
                    .unwrap_or(false);
                if !keep_going {
                    let _ = this.update(cx, |view, _| {
                        view._weights_poll_task = None;
                    });
                    return;
                }
            }
        }));
    }

    /// Requests `POST /api/weights/{weight_id}/download` and updates state or displays any API error.
    pub(super) fn start_download(&mut self, weight_id: String, cx: &mut Context<Self>) {
        let base_url = self.api_base_url.clone();
        self.weights.error = None;
        cx.notify();
        self._weights_task = Some(cx.spawn(async move |this, cx| {
            let result = client::start_weight_download(&base_url, &weight_id).await;
            let _ = this.update(cx, |view, cx| {
                view.apply_weights_update(result, cx);
            });
        }));
    }

    /// Requests `POST /api/weights/{weight_id}/cancel` to abort an in-progress download and updates
    /// state or displays any API error.
    pub(super) fn cancel_download(&mut self, weight_id: String, cx: &mut Context<Self>) {
        let base_url = self.api_base_url.clone();
        self.weights.error = None;
        cx.notify();
        self._weights_task = Some(cx.spawn(async move |this, cx| {
            let result = client::cancel_weight_download(&base_url, &weight_id).await;
            let _ = this.update(cx, |view, cx| {
                view.apply_weights_update(result, cx);
            });
        }));
    }

    /// Requests `DELETE /api/weights/{weight_id}` and updates state or displays any API error (such
    /// as `409 Conflict` when deleting active weights).
    pub(super) fn delete_weight(&mut self, weight_id: String, cx: &mut Context<Self>) {
        let base_url = self.api_base_url.clone();
        self.weights.error = None;
        cx.notify();
        self._weights_task = Some(cx.spawn(async move |this, cx| {
            let result = client::delete_weight(&base_url, &weight_id).await;
            let _ = this.update(cx, |view, cx| {
                view.apply_weights_update(result, cx);
                view.refresh_settings_counts(cx);
            });
        }));
    }

    /// Requests `POST /api/weights/{weight_id}/load` to activate downloaded weights, refreshing
    /// chat health status and persisted settings on success.
    pub(super) fn load_weight(&mut self, weight_id: String, cx: &mut Context<Self>) {
        let base_url = self.api_base_url.clone();
        self.weights.error = None;
        self.weights.switching_weight_id = Some(weight_id.clone());
        cx.notify();
        self._weights_task = Some(cx.spawn(async move |this, cx| {
            let result = client::load_weight(&base_url, &weight_id).await;
            let ok = result.is_ok();
            let _ = this.update(cx, |view, cx| {
                view.weights.switching_weight_id = None;
                view.apply_weights_update(result, cx);
                if ok {
                    view.refresh_health(cx);
                    view.refresh_settings_counts(cx);
                }
            });
        }));
    }
}
