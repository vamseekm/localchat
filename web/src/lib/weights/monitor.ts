// Share the catalog and transfer lifetime with the shell and the Weights route.
import { get, writable } from 'svelte/store';
import { requestJson } from '$lib/shared/api.js';
import { activeDownload } from '$lib/shared/shell';
import { actionRequest } from './actions.js';
import type {Action, HubRepo, Model, Variant} from './types';

export const catalog = writable<Model[] | null>(null);
export const catalogError = writable('');
export const actionError = writable('');
export const pending = writable<Record<string, Action>>({});
let users = 0;
let generation = 0;
let timer: ReturnType<typeof setTimeout> | undefined;
let reader: AbortController | undefined;

function accept(models: Model[]) {
  catalog.set(models);
  activeDownload.set(
    models.some(model =>
      model.variants.some(v => v.download.state === 'downloading' || v.download.state === 'queued')
    )
  );
  catalogError.set('');
}

function schedule() {
  clearTimeout(timer);
  if (get(activeDownload)) timer = setTimeout(refresh, 400);
}

export async function refresh() {
  const ticket = ++generation;
  reader?.abort();
  const controller = reader = new AbortController();
  clearTimeout(timer);
  try {
    const data = await requestJson<{weights: Model[]}>('/api/weights', {signal: controller.signal});
    if (ticket === generation && data) accept(data.weights);
  } catch (error) {
    if (ticket === generation) catalogError.set(String(error));
  } finally {
    if (ticket === generation) schedule();
  }
}

/** Mount in the shell to discover active transfers on direct visits to other pages. */
export function monitorDownloads() {
  if (++users === 1) void refresh();
  return () => {
    if (--users || get(activeDownload)) return;
    ++generation;
    reader?.abort();
    clearTimeout(timer);
  };
}

// Serialize full-catalog mutation snapshots while guarding duplicate actions per row.
let queue = Promise.resolve();
export function act(action: Action, row: Variant, hubRepo?: HubRepo) {
  if (get(pending)[row.id]) return;
  pending.update(value => ({...value, [row.id]: action}));
  queue = queue.then(async () => {
    actionError.set('');
    try {
      const {path, options} = actionRequest(action, row, hubRepo);
      const data = await requestJson<{weights: Model[]}>(path, options);
      ++generation;
      reader?.abort();
      if (data) accept(data.weights);
      schedule();
    } catch (error) {
      actionError.set(String(error));
      await refresh();
    } finally {
      pending.update(value => {
        const next = {...value};
        delete next[row.id];
        return next;
      });
    }
  });
}
