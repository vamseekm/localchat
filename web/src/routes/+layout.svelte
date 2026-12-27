<!-- Root Option A shell owning the full-height workspace rail, navigation, and narrow drawer. -->
<script lang="ts">
  import { onMount, setContext } from 'svelte';
  import { monitorDownloads } from '$lib/weights/monitor';
  import { page } from '$app/state';
  import {
    SHELL_CONTEXT,
    sidebarOpen,
    narrow,
    activeDownload,
    closeNarrowDrawer,
    type ShellSlots
  } from '$lib/shared/shell';
  import '../app.css';

  const slots = $state<ShellSlots>({
    railBody: null,
    mobileTitle: '',
    mobileAction: null
  });
  setContext(SHELL_CONTEXT, slots);

  onMount(monitorDownloads);

  let { children } = $props();
  const sections = [
    { key: 'chat', label: 'Chat', href: '/chat' },
    { key: 'weights', label: 'Weights', href: '/weights' },
    { key: 'settings', label: 'Settings', href: '/settings' }
  ] as const;

  let section = $derived(page.url.pathname.split('/')[1] || 'chat');
  let currentSection = $derived(sections.find((item) => item.key === section));
  let collapsed = $derived(!$narrow && !$sidebarOpen);
  let drawerOpen = $derived($narrow && $sidebarOpen);
  let headerTitle = $derived(slots.mobileTitle || (currentSection?.label ?? 'localchat'));
  let pageTitle = $derived(currentSection ? `${currentSection.label} - localchat` : 'localchat');

  /** Close only the narrow slide-over drawer when Escape is not handled by a child control. */
  function handleKeydown(event: KeyboardEvent) {
    if (event.key === 'Escape' && !event.defaultPrevented && drawerOpen) {
      sidebarOpen.set(false);
    }
  }
</script>

<svelte:head><title>{pageTitle}</title></svelte:head>
<svelte:window onkeydown={handleKeydown} />

<div class="shell" class:narrow={$narrow}>
  {#if drawerOpen}
    <button class="backdrop" aria-label="Close workspace menu" onclick={() => sidebarOpen.set(false)}></button>
  {/if}

  {#if !$narrow || $sidebarOpen}
    <aside class="rail" class:collapsed aria-label="Workspace">
      <div class="rail-top">
        {#if !collapsed}
          <a class="brand" href="/chat" onclick={closeNarrowDrawer}>localchat</a>
        {/if}
        <button
          class="toggle"
          aria-label="Toggle sidebar"
          aria-expanded={$sidebarOpen}
          title={$sidebarOpen ? 'Collapse sidebar' : 'Expand sidebar'}
          onclick={() => sidebarOpen.update((open) => !open)}
        >
          <svg width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <rect x="2" y="2.5" width="12" height="11" rx="2" />
            <line x1="6" y1="2.5" x2="6" y2="13.5" />
          </svg>
        </button>
      </div>

      <nav class="rail-nav" aria-label="Main navigation">
        {#each sections as item}
          <a
            href={item.href}
            aria-current={section === item.key ? 'page' : undefined}
            aria-label={collapsed ? item.label : undefined}
            title={collapsed ? item.label : undefined}
            onclick={closeNarrowDrawer}
          >
            {#if item.key === 'chat'}
              <svg width="15" height="15" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                <path d="M3 4.5A2.5 2.5 0 0 1 5.5 2h5A2.5 2.5 0 0 1 13 4.5v4A2.5 2.5 0 0 1 10.5 11H6.5L3 13.5V4.5Z" />
              </svg>
            {:else if item.key === 'weights'}
              <svg width="15" height="15" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                <path d="M8 2 13.5 5 8 8 2.5 5 8 2Z" />
                <path d="M2.5 8 8 11 13.5 8" />
                <path d="M2.5 11 8 14 13.5 11" />
              </svg>
            {:else}
              <svg width="15" height="15" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                <circle cx="8" cy="8" r="2.2" />
                <path d="M8 2v1.6M8 12.4V14M2 8h1.6M12.4 8H14M3.8 3.8l1.1 1.1M11.1 11.1l1.1 1.1M12.2 3.8l-1.1 1.1M4.9 11.1l-1.1 1.1" />
              </svg>
            {/if}
            {#if !collapsed}<span>{item.label}</span>{/if}
            {#if item.key === 'weights' && $activeDownload}
              <i class="live-dot" class:pin={collapsed} role="img" aria-label="Download in progress"></i>
            {/if}
          </a>
        {/each}
      </nav>

      {#if !collapsed && slots.railBody}
        <div class="rail-body">{@render slots.railBody()}</div>
      {/if}
    </aside>
  {/if}

  <div class="stage" inert={drawerOpen}>
    {#if $narrow}
      <header class="mobile-bar">
        <button
          class="toggle"
          aria-label="Toggle sidebar"
          aria-expanded={$sidebarOpen}
          onclick={() => sidebarOpen.update((open) => !open)}
        >
          <svg width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <rect x="2" y="2.5" width="12" height="11" rx="2" />
            <line x1="6" y1="2.5" x2="6" y2="13.5" />
          </svg>
          {#if $activeDownload}<i class="live-dot badge" aria-hidden="true"></i>{/if}
        </button>
        <span class="mobile-title">{headerTitle}</span>
        {#if slots.mobileAction}
          <div class="mobile-action">{@render slots.mobileAction()}</div>
        {/if}
      </header>
    {/if}
    <main>{@render children()}</main>
  </div>
</div>

<style>
  .shell {
    position: relative;
    display: flex;
    height: 100dvh;
    width: 100%;
    overflow: hidden;
    background: var(--canvas);
  }
  .rail {
    position: relative;
    z-index: 2;
    width: var(--rail-width);
    flex: none;
    height: 100%;
    background: var(--surface);
    box-shadow: var(--shadow-rail);
    padding: 14px;
    display: flex;
    flex-direction: column;
    gap: 14px;
    overflow: hidden;
  }
  .rail.collapsed {
    width: var(--rail-collapsed);
    padding: 14px 8px;
    align-items: center;
  }
  .rail-top {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    padding: 2px 2px 2px 8px;
  }
  .rail.collapsed .rail-top {
    justify-content: center;
    padding: 2px 0;
  }
  .brand {
    font-size: var(--text-heading);
    font-weight: 700;
    letter-spacing: -0.02em;
    color: var(--text);
    text-decoration: none;
  }
  .toggle {
    position: relative;
    width: 32px;
    height: 32px;
    padding: 0;
    border: 0;
    border-radius: var(--control-radius);
    background: transparent;
    color: var(--muted);
    display: inline-flex;
    align-items: center;
    justify-content: center;
    flex: none;
  }
  .toggle:hover { background: var(--elevated); color: var(--text); }
  .rail-nav {
    display: flex;
    flex-direction: column;
    gap: 2px;
    width: 100%;
  }
  .rail-nav a {
    position: relative;
    display: flex;
    align-items: center;
    gap: 10px;
    height: 34px;
    padding: 0 10px;
    border-radius: var(--control-radius);
    font-size: var(--text-meta);
    font-weight: 600;
    text-decoration: none;
    color: var(--muted);
  }
  .rail.collapsed .rail-nav a {
    justify-content: center;
    padding: 0;
    width: 36px;
    height: 36px;
  }
  .rail-nav a:hover {
    background: var(--elevated);
    color: var(--text);
  }
  .rail-nav a[aria-current],
  .rail-nav a[aria-current]:hover {
    background: var(--surface-inset);
    color: var(--text);
    box-shadow: var(--shadow-inset-sm);
  }
  .live-dot {
    width: 6px;
    height: 6px;
    border-radius: var(--round-radius);
    background: var(--live);
    margin-left: auto;
    flex: none;
  }
  .live-dot.pin {
    position: absolute;
    top: 7px;
    right: 7px;
    margin-left: 0;
  }
  .live-dot.badge {
    position: absolute;
    top: 5px;
    right: 5px;
    margin-left: 0;
  }
  .rail-body {
    flex: 1;
    min-height: 0;
    display: flex;
    flex-direction: column;
    gap: 12px;
    overflow: visible;
  }
  .stage {
    flex: 1;
    min-width: 0;
    height: 100%;
    display: flex;
    flex-direction: column;
    overflow: hidden;
  }
  main {
    flex: 1;
    min-height: 0;
    overflow: auto;
  }
  .mobile-bar {
    height: var(--mobile-bar-height);
    flex: none;
    padding: 0 12px;
    display: flex;
    align-items: center;
    gap: 10px;
    background: var(--canvas);
  }
  .mobile-title {
    flex: 1;
    min-width: 0;
    font-size: var(--text-body);
    font-weight: 700;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .mobile-action {
    display: flex;
    align-items: center;
    flex: none;
  }
  .backdrop {
    position: fixed;
    inset: 0;
    z-index: 20;
    border: 0;
    padding: 0;
    background: rgba(0, 0, 0, 0.65);
  }
  .shell.narrow .rail {
    position: fixed;
    top: 0;
    bottom: 0;
    left: 0;
    z-index: 30;
    width: min(280px, 85vw);
    border-top-right-radius: var(--card-radius);
    border-bottom-right-radius: var(--card-radius);
    box-shadow: 8px 0 28px rgba(0, 0, 0, 0.55);
  }
</style>
