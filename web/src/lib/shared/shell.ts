// Shared shell state for workspace rail visibility, viewport width, slots, and transfer dots.
import type { Snippet } from 'svelte';
import { get, readable, writable } from 'svelte/store';

const NARROW_QUERY = '(width < 760px)';

/** Context key shared between the root layout and active routes that populate the rail. */
export const SHELL_CONTEXT = 'localchat-shell';

/** Reactive slots that routes can mount inside the unified Option A rail and narrow bar. */
export interface ShellSlots {
  railBody: Snippet | null;
  mobileTitle: string;
  mobileAction: Snippet | null;
}

/** True when the viewport is in the narrow mobile layout (< 760 px). */
export const narrow = readable(false, (set) => {
  if (typeof matchMedia !== 'function') return;
  const media = matchMedia(NARROW_QUERY);
  const update = () => set(media.matches);
  update();
  media.addEventListener('change', update);
  return () => media.removeEventListener('change', update);
});

/** Workspace rail expansion state; defaults open on desktop and closed on narrow views. */
export const sidebarOpen = writable(false, (set) => {
  if (typeof matchMedia !== 'function') return;
  const media = matchMedia(NARROW_QUERY);
  const reset = () => set(!media.matches);
  reset();
  media.addEventListener('change', reset);
  return () => media.removeEventListener('change', reset);
});

/** Close the workspace rail only when running in the narrow overlay drawer layout. */
export function closeNarrowDrawer() {
  if (get(narrow)) sidebarOpen.set(false);
}

/** True while any weight download is actively transferring bytes. */
export const activeDownload = writable(false);
