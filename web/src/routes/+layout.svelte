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
  {#if section === 'chat'}
    <button class="sidebar" aria-label="Toggle chat sidebar" aria-expanded={$sidebarOpen}
      onclick={() => sidebarOpen.update((open) => !open)}><span></span></button>
  {/if}
  <strong>lchat</strong>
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
  header, nav, a, .sidebar { display: flex; align-items: center; }
  header {
    height: var(--topbar-height); padding: 0 20px; gap: 12px;
    background: var(--surface); border-bottom: 1px solid var(--border);
  }
  strong { font-size: 15px; }
  nav { background: var(--canvas); border: 1px solid var(--border); border-radius: var(--control-radius); padding: 2px; }
  a { gap: 5px; padding: 5px 11px; border-radius: var(--control-radius); font-size: 13px; text-decoration: none; color: var(--muted); }
  a:hover, .sidebar:hover { background: var(--elevated); color: var(--text); }
  a[aria-current], .sidebar[aria-expanded=true] { background: var(--selected); color: var(--text); }
  i { width: 5px; height: 5px; border-radius: 50%; background: currentColor; }
  .sidebar { justify-content: center; width: 30px; height: 30px; padding: 0; background: transparent; color: var(--text); border: 1px solid var(--border); border-radius: var(--control-radius); }
  .sidebar span { display: block; width: 14px; height: 11px; padding-left: 3px; border: 1px solid; border-radius: 2px; }
  .sidebar span::before { content: ''; display: block; height: 100%; border-left: 1px solid; }
  main { height: calc(100dvh - var(--topbar-height)); overflow: auto; }
  @media (width < 760px) {
    header { padding: 0 12px; gap: 8px; }
    a { padding-inline: 9px; }
  }
</style>
