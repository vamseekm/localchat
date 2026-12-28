<!-- Weights pairs a compact local weights strip with an inline expandable Hugging Face table. -->
<script lang="ts">
  import { onMount, tick } from 'svelte';
  import Hub from '$lib/weights/Hub.svelte';
  import VariantRow from '$lib/weights/VariantRow.svelte';
  import {
    actionError,
    catalog,
    catalogError,
    hostMemory,
    linkLocal,
    monitorDownloads,
    refresh
  } from '$lib/weights/monitor';
  import { formatHostMemory, variantRank } from '$lib/weights/format';
  import type { Model, Variant } from '$lib/weights/types';
  import './weights.css';

  onMount(monitorDownloads);

  type LocalRow = { model: Model; row: Variant };

  let linkOpen = $state(false);
  let linkPath = $state('');
  let linkError = $state('');
  let linking = $state(false);
  let linkInput = $state<HTMLInputElement>();
  let linkToggleBtn = $state<HTMLButtonElement>();

  let localRows = $derived.by<LocalRow[]>(() => {
    const models = $catalog ?? [];
    const all: LocalRow[] = models.flatMap(model => model.variants.map(row => ({ model, row })));
    const active = all.filter(item => item.row.download.state !== 'not_downloaded');
    const chosen = active.length
      ? active
      : models.flatMap(model => (model.variants[0] ? [{ model, row: model.variants[0] }] : []));
    const queuePos = (variant: Variant) => (variant.download.state === 'queued' ? variant.download.position : 0);
    return [...chosen].sort(
      (a, b) =>
        variantRank(a.row) - variantRank(b.row) ||
        queuePos(a.row) - queuePos(b.row) ||
        a.model.name.localeCompare(b.model.name) ||
        a.row.size_bytes - b.row.size_bytes
    );
  });
  let hostLabel = $derived(formatHostMemory($hostMemory));
  let showFitColumn = $derived(Boolean($hostMemory) || localRows.some(item => Boolean(item.row.fit)));

  /** Toggle the inline local-file path bar and move focus cleanly. */
  async function toggleLinkBar() {
    if (linking) return;
    if (linkOpen) {
      await closeLinkBar();
      return;
    }
    linkOpen = true;
    linkError = '';
    await tick();
    linkInput?.focus();
  }

  /** Close the inline path bar, clear draft/error, and restore focus to the header toggle. */
  async function closeLinkBar() {
    if (linking) return;
    linkOpen = false;
    linkPath = '';
    linkError = '';
    await tick();
    linkToggleBtn?.focus();
  }

  /** Submit the entered local `.gguf` path, keeping the bar open with an inline alert on error. */
  async function submitLink(event: SubmitEvent) {
    event.preventDefault();
    const trimmed = linkPath.trim();
    if (linking || !trimmed) return;
    linking = true;
    linkError = '';
    try {
      await linkLocal(trimmed);
      linkOpen = false;
      linkPath = '';
      linkError = '';
    } catch (error) {
      linkError = error instanceof Error ? error.message : String(error);
      await tick();
      linkInput?.focus();
    } finally {
      linking = false;
    }
  }

  function onLinkKeydown(event: KeyboardEvent) {
    if (event.key === 'Escape') {
      event.preventDefault();
      void closeLinkBar();
    }
  }
</script>

<section class="weights">
  <div class="weights-head">
    <h1>Weights</h1>
    <div class="weights-head-right">
      {#if hostLabel}<span class="host-mem">{hostLabel}</span>{/if}
      <button
        type="button"
        class="link-toggle"
        bind:this={linkToggleBtn}
        aria-expanded={linkOpen}
        disabled={linking}
        onclick={toggleLinkBar}
      >+ Link local file</button>
    </div>
  </div>
  {#if $actionError}<p role="alert">{$actionError}</p>{/if}
  {#if $catalogError}
    <p role="alert">{$catalogError} <button type="button" onclick={refresh}>Retry</button></p>
  {:else if localRows.length || linkOpen}
    <div class="local-box" aria-label="Installed weights">
      {#if linkOpen}
        <form class="link-bar" onsubmit={submitLink}>
          <div class="link-row">
            <div class="link-field">
              <input
                type="text"
                bind:this={linkInput}
                bind:value={linkPath}
                aria-label="Local GGUF file path"
                placeholder="/path/to/model.gguf"
                autocomplete="off"
                spellcheck="false"
                disabled={linking}
                onkeydown={onLinkKeydown}
              />
            </div>
            <div class="link-actions">
              <button type="submit" class="primary" disabled={linking || !linkPath.trim()}>
                {linking ? 'Linking...' : 'Link'}
              </button>
              <button type="button" disabled={linking} onclick={closeLinkBar}>Cancel</button>
            </div>
          </div>
          {#if linkError}
            <p class="link-error" role="alert">{linkError}</p>
          {/if}
        </form>
      {/if}
      {#each localRows as item (item.row.id)}
        <VariantRow mode="local" modelName={item.model.name} row={item.row} showFit={showFitColumn} />
      {/each}
    </div>
  {/if}
  <Hub />
</section>
