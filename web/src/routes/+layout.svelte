<script lang="ts">
  import { onMount } from 'svelte';
  import { monitorDownloads } from '$lib/weights/monitor';
  import { page } from '$app/state';
  import { sidebarOpen, activeDownload } from '$lib/shared/shell';
  import '../app.css';

  onMount(monitorDownloads);

  let { children } = $props();
  const tabs = ['Chat', 'Weights', 'Settings'];
  let section = $derived(page.url.pathname.split('/')[1]);
</script>

<svelte:head><title>lchat</title></svelte:head>
<header>
  <div class="brand">
    {#if section === 'chat'}
      <button class="sidebar" aria-label="Toggle chat sidebar" aria-expanded={$sidebarOpen}
        onclick={() => sidebarOpen.update((open) => !open)}>
        <svg width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <rect x="2" y="2.5" width="12" height="11" rx="2" />
          <line x1="6" y1="2.5" x2="6" y2="13.5" />
        </svg>
      </button>
    {/if}
    <strong>lchat</strong>
  </div>
  <nav aria-label="Main navigation">
    {#each tabs as tab}
      <a href={'/' + tab.toLowerCase()} aria-current={section === tab.toLowerCase() ? 'page' : undefined}>
        {tab}{#if tab === 'Weights' && $activeDownload}<i role="img" aria-label="Download in progress"></i>{/if}
      </a>
    {/each}
  </nav>
</header>
<main>{@render children()}</main>

<style>
  header, .brand, nav, a, .sidebar { display: flex; align-items: center; }
  header {
    height: var(--topbar-height);
    padding: 0 18px;
    justify-content: space-between;
    gap: 12px;
    background: var(--canvas);
  }
  .brand { gap: 10px; }
  strong { font-size: var(--text-heading); font-weight: 700; letter-spacing: -0.015em; }
  nav { gap: 4px; }
  a {
    gap: 6px;
    padding: 6px 14px;
    border-radius: var(--control-radius);
    font-size: var(--text-meta);
    font-weight: 600;
    text-decoration: none;
    color: var(--muted);
  }
  a:hover, .sidebar:hover { background: var(--elevated); color: var(--text); }
  a[aria-current], .sidebar[aria-expanded=true] { background: var(--elevated); color: var(--text); }
  i { width: 6px; height: 6px; border-radius: var(--round-radius); background: var(--live); }
  .sidebar {
    justify-content: center;
    width: 32px;
    height: 32px;
    padding: 0;
    background: transparent;
    color: var(--muted);
    border: 0;
    border-radius: var(--control-radius);
  }
  main { height: calc(100dvh - var(--topbar-height)); overflow: auto; }
  @media (width < 760px) {
    header { padding: 0 12px; gap: 8px; }
    a { padding: 6px 10px; }
  }
</style>
