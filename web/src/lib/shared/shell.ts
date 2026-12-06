// Shared shell controls. Reset sidebar visibility to its default when the layout changes.
import { writable } from 'svelte/store';

export const sidebarOpen = writable(false, (set) => {
  const wide = matchMedia('(min-width: 760px)');
  const reset = () => set(wide.matches);
  reset();
  wide.addEventListener('change', reset);
  return () => wide.removeEventListener('change', reset);
});

export const activeDownload = writable(false);
