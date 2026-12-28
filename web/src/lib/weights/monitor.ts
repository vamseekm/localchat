// Share the catalog and transfer lifetime with the shell and the Weights route.
import { get, writable } from 'svelte/store';
import { requestJson } from '$lib/shared/api.js';
import { activeDownload } from '$lib/shared/shell';
import { actionRequest, visionActionRequest, visionDownloadRequest } from './actions.js';
import type {
  Action,
  HostMemory,
  HubRepo,
  Model,
  Variant,
  VisionAction,
  VisionDownloadOption,
  VisionSidecar
} from './types';

type WeightsPayload = {
  weights: Model[];
  host_memory?: HostMemory | null;
  vision_sidecars?: VisionSidecar[];
};

export const catalog = writable<Model[] | null>(null);
export const visionSidecars = writable<VisionSidecar[]>([]);
export const hostMemory = writable<HostMemory | null>(null);
export const catalogError = writable('');
export const actionError = writable('');
export const pending = writable<Record<string, Action>>({});
let users = 0;
let generation = 0;
let timer: ReturnType<typeof setTimeout> | undefined;
let reader: AbortController | undefined;

function accept(data: WeightsPayload) {
  const sidecars = data.vision_sidecars ?? [];
  catalog.set(data.weights);
  visionSidecars.set(sidecars);
  hostMemory.set(data.host_memory ?? null);
  const weightActive = data.weights.some(model =>
    model.variants.some(v => v.download.state === 'downloading' || v.download.state === 'queued')
  );
  const visionActive = sidecars.some(
    sidecar => sidecar.download.state === 'downloading' || sidecar.download.state === 'queued'
  );
  activeDownload.set(weightActive || visionActive);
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
    const data = await requestJson<WeightsPayload>('/api/weights', {signal: controller.signal});
    if (ticket === generation && data) accept(data);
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

function enqueueMutation(
  pendingId: string | undefined,
  action: Action,
  runRequest: () => Promise<WeightsPayload | undefined>
): Promise<void> {
  if (pendingId) pending.update(value => ({...value, [pendingId]: action}));
  const run = queue.then(async () => {
    actionError.set('');
    try {
      const data = await runRequest();
      ++generation;
      reader?.abort();
      if (data) accept(data);
      schedule();
    } catch (error) {
      actionError.set(String(error));
      await refresh();
      throw error;
    } finally {
      if (pendingId) {
        pending.update(value => {
          const next = {...value};
          delete next[pendingId];
          return next;
        });
      }
    }
  });
  queue = run.then(() => {}, () => {});
  return run;
}

export function act(
  action: Action,
  row: Variant,
  hubRepo?: HubRepo,
  visionOption?: VisionDownloadOption | null
): Promise<boolean> {
  if (get(pending)[row.id]) return Promise.resolve(false);
  return enqueueMutation(row.id, action, () => {
    const {path, options} = actionRequest(action, row, hubRepo, visionOption);
    return requestJson<WeightsPayload>(path, options);
  }).then(() => true, () => false);
}

/** Start a standalone Hugging Face Vision sidecar download through the shared mutation queue. */
export function downloadVision(
  repo: string,
  displayName: string | null | undefined,
  sidecar: VisionDownloadOption,
  pendingId: string
): Promise<boolean> {
  if (get(pending)[pendingId]) return Promise.resolve(false);
  return enqueueMutation(pendingId, 'download', () => {
    const {path, options} = visionDownloadRequest(repo, displayName, sidecar);
    return requestJson<WeightsPayload>(path, options);
  }).then(() => true, () => false);
}

/** Run pause, cancel, resume, or delete on a tracked Vision sidecar ID through the shared queue. */
export function actVision(action: VisionAction, sidecar: Pick<VisionSidecar, 'id'>): Promise<boolean> {
  if (get(pending)[sidecar.id]) return Promise.resolve(false);
  return enqueueMutation(sidecar.id, action, () => {
    const {path, options} = visionActionRequest(action, sidecar.id);
    return requestJson<WeightsPayload>(path, options);
  }).then(() => true, () => false);
}

/** Unload active weights through the shared mutation queue, surfacing failures to the caller. */
export function unloadActive(): Promise<void> {
  const activeId = get(catalog)?.flatMap(model => model.variants).find(v => v.active)?.id;
  if (activeId && get(pending)[activeId]) return queue;
  return enqueueMutation(activeId, 'unload', () =>
    requestJson<WeightsPayload>('/api/weights/unload', {method: 'POST'})
  );
}

/** Link an external local `.gguf` file (and optional Vision projector) through the shared catalog queue. */
export function linkLocal(path: string, mmprojPath?: string): Promise<void> {
  const trimmedVision = mmprojPath?.trim() ?? '';
  const body = trimmedVision ? {path, mmproj_path: trimmedVision} : {path};
  const run = queue.then(async () => {
    const data = await requestJson<WeightsPayload>('/api/weights/local', {
      method: 'POST',
      body
    });
    ++generation;
    reader?.abort();
    if (data) accept(data);
    schedule();
  });
  queue = run.then(() => {}, () => {});
  return run;
}
