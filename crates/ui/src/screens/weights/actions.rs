use std::future::Future;
use std::time::Duration;

use gpui::{Context, Window};
use protocol::{
    DownloadHubWeightRequest, HubWeightGroup, HubWeightSort, HubWeightVariant, WeightsResponse,
};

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

    /// Applies a weights API `result` to [`WeightsState`](crate::state::WeightsState), syncs
    /// cached search precision tiles, starts or stops background download polling accordingly, and
    /// schedules a GPUI re-render.
    fn apply_weights_update(
        &mut self,
        result: Result<WeightsResponse, String>,
        cx: &mut Context<Self>,
    ) {
        self.weights.apply_response(result);
        self.weights_search.sync_from_weights(&self.weights.weights);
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
                        view.weights_search.sync_from_weights(&view.weights.weights);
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

    /// Submits the current Hugging Face GGUF search query from `weights_search_input`, cancelling
    /// any stale search request via generation guard and auto-loading the top model's merged
    /// precisions and model card.
    pub(in crate::screens) fn submit_weights_search(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let query = self.weights_search_input.read(cx).text().trim().to_string();
        self.run_weights_search(query, cx);
    }

    /// Updates the Hugging Face sort order (`Downloads`, `Trending`, `Likes`, `Recent`) and
    /// immediately re-runs the active search when a query is present.
    pub(super) fn set_weights_sort(&mut self, sort: HubWeightSort, cx: &mut Context<Self>) {
        if self.weights_search.sort == sort {
            return;
        }
        let input_query = self.weights_search_input.read(cx).text().trim().to_string();
        let should_rerun = self.weights_search.set_sort(sort);
        if should_rerun || !input_query.is_empty() {
            let query = if !input_query.is_empty() {
                input_query
            } else {
                self.weights_search.query.clone()
            };
            self.run_weights_search(query, cx);
        } else {
            cx.notify();
        }
    }

    /// Cancels any in-flight search or detail fetch and resets search state to idle.
    fn reset_weights_search(&mut self, cx: &mut Context<Self>) {
        self.weights_search_gen = self.weights_search_gen.wrapping_add(1);
        self.weights_files_gen = self.weights_files_gen.wrapping_add(1);
        self._weights_search_task = None;
        self._weights_files_task = None;
        self.weights_search.clear();
        cx.notify();
    }

    /// Executes `GET /api/weights/search?q=<query>&sort=<sort>` with generation guarding.
    fn run_weights_search(&mut self, query: String, cx: &mut Context<Self>) {
        if query.is_empty() {
            self.reset_weights_search(cx);
            return;
        }

        let sort = self.weights_search.sort;
        self.weights_search_gen = self.weights_search_gen.wrapping_add(1);
        let request_gen = self.weights_search_gen;
        self.weights_search.begin_search(query.clone());
        cx.notify();

        let base_url = self.api_base_url.clone();
        self._weights_search_task = Some(cx.spawn(async move |this, cx| {
            let result = client::search_hub_weights(&base_url, &query, sort).await;
            let _ = this.update(cx, |view, cx| {
                if view.weights_search_gen != request_gen {
                    return;
                }
                if let Some(first_group) = view.weights_search.apply_search_result(result) {
                    view.fetch_hub_group_detail(first_group, cx);
                }
                cx.notify();
            });
        }));
    }

    /// Clears the Hugging Face search input, cancels any in-flight search or detail fetch, and
    /// restores the idle Weights view.
    pub(in crate::screens) fn clear_weights_search(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.weights_search_input
            .update(cx, |input, cx| input.set_text("", window, cx));
        self.reset_weights_search(cx);
    }

    /// Selects a model group in Split View and fetches its merged GGUF precisions and model card
    /// on first open.
    pub(super) fn select_search_group(&mut self, group_id: String, cx: &mut Context<Self>) {
        if let Some(group) = self.weights_search.select_group(&group_id) {
            self.fetch_hub_group_detail(group, cx);
        }
        cx.notify();
    }

    /// Returns from the selected model detail pane to the model list on narrow viewports.
    pub(super) fn clear_search_selection(&mut self, cx: &mut Context<Self>) {
        self.weights_search.clear_selection();
        cx.notify();
    }

    /// Toggles the selected model's Model Card between compact preview and full cleaned text.
    pub(super) fn toggle_model_card(&mut self, cx: &mut Context<Self>) {
        self.weights_search.toggle_card_expanded();
        cx.notify();
    }

    /// Fetches merged GGUF precisions across all source repos of `group` plus its cleaned model
    /// card asynchronously with a generation guard.
    fn fetch_hub_group_detail(&mut self, group: HubWeightGroup, cx: &mut Context<Self>) {
        let group_id = group.id.clone();
        let repos: Vec<String> = group.sources.iter().map(|s| s.repo.clone()).collect();
        let base_repo = group.base_repo.clone();

        self.weights_files_gen = self.weights_files_gen.wrapping_add(1);
        let request_gen = self.weights_files_gen;
        self.weights_search.begin_group_detail(&group_id);
        cx.notify();

        let base_url = self.api_base_url.clone();
        self._weights_files_task = Some(cx.spawn(async move |this, cx| {
            let result =
                client::fetch_hub_weight_files(&base_url, &repos, base_repo.as_deref()).await;
            let _ = this.update(cx, |view, cx| {
                if view.weights_files_gen != request_gen {
                    return;
                }
                view.weights_search.apply_group_detail(&group_id, result);
                view.weights_search.sync_from_weights(&view.weights.weights);
                cx.notify();
            });
        }));
    }

    /// Starts downloading one merged Hugging Face GGUF precision via `POST /api/weights/download`,
    /// guarded against double-clicks and tracked live in `Your weights`.
    pub(super) fn download_hub_variant(&mut self, variant: HubWeightVariant, cx: &mut Context<Self>) {
        let group = self.weights_search.selected_group();
        let display_name = group.map(|g| g.display_name.clone());
        let license = group
            .and_then(|g| g.sources.iter().find(|s| s.repo == variant.repo))
            .or_else(|| group.and_then(|g| g.sources.first()))
            .and_then(|s| s.license.clone());

        let request = DownloadHubWeightRequest {
            repo: variant.repo,
            display_name,
            files: variant.files,
            size_bytes: variant.size_bytes,
            quantization: Some(variant.quantization),
            license,
        };
        self.run_weight_mutation(
            variant.weight_id,
            WeightAction::Downloading,
            move |base_url, _id| async move {
                client::start_hub_weight_download(&base_url, request).await
            },
            cx,
        );
    }
}
