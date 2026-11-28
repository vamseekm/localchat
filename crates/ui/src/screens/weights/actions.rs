use std::future::Future;
use std::time::Duration;

use gpui::Context;
use protocol::WeightsResponse;

use crate::{client, state::WeightAction};

use super::super::AppShell;

impl AppShell {
    /// Fetches `GET /api/weights` asynchronously in its own read slot so background refreshes
    /// never cancel an in-flight download, cancel, delete, or load mutation.
    pub(in crate::screens) fn refresh_weights(&mut self, cx: &mut Context<Self>) {
        self.weights_refresh_gen = self.weights_refresh_gen.wrapping_add(1);
        let request_gen = self.weights_refresh_gen;
        let base_url = self.api_base_url.clone();
        self._weights_refresh_task = Some(cx.spawn(async move |this, cx| {
            let result = client::fetch_weights(&base_url).await;
            let _ = this.update(cx, |view, cx| {
                if view.weights_refresh_gen == request_gen {
                    view.apply_weights_update(result, cx);
                }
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

    /// Guards and runs one per-weight mutation in `weight_mutation_tasks` so page refreshes never
    /// cancel in-flight mutations and rapid double-clicks are ignored.
    fn run_weight_mutation<F, Fut>(
        &mut self,
        weight_id: String,
        action: WeightAction,
        request: F,
        cx: &mut Context<Self>,
    ) where
        F: FnOnce(String, String) -> Fut + 'static,
        Fut: Future<Output = Result<WeightsResponse, String>> + 'static,
    {
        if !self.weights.begin_action(&weight_id, action) {
            return;
        }
        cx.notify();

        let base_url = self.api_base_url.clone();
        let id_for_task = weight_id.clone();
        let task = cx.spawn(async move |this, cx| {
            let result = request(base_url, id_for_task.clone()).await;
            let ok = result.is_ok();
            let _ = this.update(cx, |view, cx| {
                view.weight_mutation_tasks.remove(&id_for_task);
                view.weights.finish_action(&id_for_task);
                // Advance the read generation so any older in-flight GET cannot overwrite this result.
                view.weights_refresh_gen = view.weights_refresh_gen.wrapping_add(1);
                view.apply_weights_update(result, cx);
                if ok {
                    match action {
                        WeightAction::Loading => {
                            view.refresh_weights_status(cx);
                            view.refresh_settings_counts(cx);
                        }
                        WeightAction::Deleting => {
                            view.refresh_settings_counts(cx);
                        }
                        WeightAction::Downloading | WeightAction::Cancelling => {}
                    }
                }
            });
        });
        self.weight_mutation_tasks.insert(weight_id, task);
    }

    /// Requests `POST /api/weights/{weight_id}/download` and updates state or displays any API error.
    pub(super) fn start_download(&mut self, weight_id: String, cx: &mut Context<Self>) {
        self.run_weight_mutation(
            weight_id,
            WeightAction::Downloading,
            |base_url, id| async move { client::start_weight_download(&base_url, &id).await },
            cx,
        );
    }

    /// Requests `POST /api/weights/{weight_id}/cancel` to abort an in-progress download and updates
    /// state or displays any API error.
    pub(super) fn cancel_download(&mut self, weight_id: String, cx: &mut Context<Self>) {
        self.run_weight_mutation(
            weight_id,
            WeightAction::Cancelling,
            |base_url, id| async move { client::cancel_weight_download(&base_url, &id).await },
            cx,
        );
    }

    /// Requests `DELETE /api/weights/{weight_id}` and updates state or displays any API error (such
    /// as `409 Conflict` when deleting active weights).
    pub(super) fn delete_weight(&mut self, weight_id: String, cx: &mut Context<Self>) {
        self.run_weight_mutation(
            weight_id,
            WeightAction::Deleting,
            |base_url, id| async move { client::delete_weight(&base_url, &id).await },
            cx,
        );
    }

    /// Requests `POST /api/weights/{weight_id}/load` to activate downloaded weights, refreshing
    /// chat health status and persisted settings on success.
    pub(super) fn load_weight(&mut self, weight_id: String, cx: &mut Context<Self>) {
        self.run_weight_mutation(
            weight_id,
            WeightAction::Loading,
            |base_url, id| async move { client::load_weight(&base_url, &id).await },
            cx,
        );
    }
}
