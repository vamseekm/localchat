<!-- Weights pairs a compact local weights strip with an inline expandable Hugging Face table. -->
<script lang="ts">
  import { onMount, tick } from 'svelte';
  import Hub from '$lib/weights/Hub.svelte';
  import VariantRow from '$lib/weights/VariantRow.svelte';
  import {
    actionError,
    actVision,
    catalog,
    catalogError,
    hostMemory,
    linkLocal,
    monitorDownloads,
    pending,
    refresh,
    visionSidecars
  } from '$lib/weights/monitor';
  import {
    bytes,
    formatHostMemory,
    transferProgress,
    variantRank,
    visionRowMeta
  } from '$lib/weights/format';
  import type { Model, Variant, VisionAction, VisionSidecar } from '$lib/weights/types';
  import './weights.css';

  onMount(monitorDownloads);

  type LocalRow = { model: Model; row: Variant };

  let linkOpen = $state(false);
  let linkPath = $state('');
  let linkVisionPath = $state('');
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
  let localVisionRows = $derived.by<VisionSidecar[]>(() => {
    const downloadedRepos = new Set(
      ($catalog ?? []).flatMap(model =>
        model.variants
          .filter(v => v.download.state === 'downloaded' && v.repo)
          .map(v => v.repo)
      )
    );
    const visible = $visionSidecars.filter(
      sidecar => sidecar.download.state !== 'downloaded' || !downloadedRepos.has(sidecar.repo)
    );
    const rank = (sidecar: VisionSidecar) => variantRank({ active: false, download: sidecar.download });
    const queuePos = (sidecar: VisionSidecar) =>
      sidecar.download.state === 'queued' ? sidecar.download.position : 0;
    return [...visible].sort(
      (a, b) =>
        rank(a) - rank(b) ||
        queuePos(a) - queuePos(b) ||
        a.model_name.localeCompare(b.model_name) ||
        a.size_bytes - b.size_bytes
    );
  });
  let hostLabel = $derived(formatHostMemory($hostMemory));
  let showFitColumn = $derived(Boolean($hostMemory) || localRows.some(item => Boolean(item.row.fit)));

  const visionWorking: Record<VisionAction, string> = {
    download: 'Starting...',
    pause: 'Pausing...',
    cancel: 'Cancelling...',
    delete: 'Deleting...'
  };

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
    linkVisionPath = '';
    linkError = '';
    await tick();
    linkToggleBtn?.focus();
  }

  /** Submit the entered local `.gguf` path (plus optional Vision projector), keeping the bar open on error. */
  async function submitLink(event: SubmitEvent) {
    event.preventDefault();
    const trimmed = linkPath.trim();
    const trimmedVision = linkVisionPath.trim();
    if (linking || !trimmed) return;
    linking = true;
    linkError = '';
    try {
      await linkLocal(trimmed, trimmedVision || undefined);
      linkOpen = false;
      linkPath = '';
      linkVisionPath = '';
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
  {:else if localRows.length || localVisionRows.length || linkOpen}
    <div class="local-box" aria-label="Installed weights">
      {#if linkOpen}
        <form class="link-bar" onsubmit={submitLink}>
          <div class="link-row">
            <div class="link-fields">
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
              <div class="link-field">
                <input
                  type="text"
                  bind:value={linkVisionPath}
                  aria-label="Local Vision projector path"
                  placeholder="Vision projector path (/path/to/mmproj.gguf)"
                  autocomplete="off"
                  spellcheck="false"
                  disabled={linking}
                  onkeydown={onLinkKeydown}
                />
              </div>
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
      {#each localVisionRows as sidecar (sidecar.id)}
        {@const transfer = sidecar.download}
        {@const progress =
          transfer.state === 'downloading' ||
          transfer.state === 'paused' ||
          (transfer.state === 'queued' && transfer.downloaded_bytes > 0)
            ? transferProgress(transfer, sidecar.size_bytes)
            : null}
        {@const percent = progress ? Math.round(progress.ratio * 100) : 0}
        {@const sidecarSize = transfer.state === 'downloaded' ? transfer.size_bytes : sidecar.size_bytes}
        {@const busy = $pending[sidecar.id]}
        <div class="vision-local" class:has-fit={showFitColumn}>
          <div class="vision-local-grid">
            <div class="vision-local-label">
              <strong>{sidecar.model_name}</strong>
              <span class="vision-local-meta">{visionRowMeta(sidecar)}</span>
            </div>
            <span class="vision-local-size">{bytes(sidecarSize)}</span>
            {#if showFitColumn}<span class="vision-local-fit"></span>{/if}
            <div class="vision-local-actions">
              {#if transfer.state === 'downloading'}
                <button type="button" disabled={Boolean(busy)} onclick={() => actVision('pause', sidecar)}>
                  {busy === 'pause' ? visionWorking.pause : 'Pause'}
                </button>
                <button type="button" disabled={Boolean(busy)} onclick={() => actVision('cancel', sidecar)}>
                  {busy === 'cancel' ? visionWorking.cancel : 'Cancel'}
                </button>
              {:else if transfer.state === 'queued'}
                {#if transfer.downloaded_bytes > 0}
                  <button type="button" disabled={Boolean(busy)} onclick={() => actVision('pause', sidecar)}>
                    {busy === 'pause' ? visionWorking.pause : 'Pause'}
                  </button>
                {:else}
                  <span class="vision-local-queued">Queued #{transfer.position}</span>
                {/if}
                <button type="button" disabled={Boolean(busy)} onclick={() => actVision('cancel', sidecar)}>
                  {busy === 'cancel' ? visionWorking.cancel : 'Cancel'}
                </button>
              {:else if transfer.state === 'paused'}
                <button type="button" class="primary" disabled={Boolean(busy)} onclick={() => actVision('download', sidecar)}>
                  {busy === 'download' ? visionWorking.download : 'Resume'}
                </button>
                <button type="button" disabled={Boolean(busy)} onclick={() => actVision('cancel', sidecar)}>
                  {busy === 'cancel' ? visionWorking.cancel : 'Cancel'}
                </button>
              {:else if transfer.state === 'downloaded'}
                <button
                  type="button"
                  disabled={Boolean(busy) || Boolean(sidecar.in_use)}
                  title={sidecar.in_use ? 'Unload active weights to delete Vision' : undefined}
                  onclick={() => actVision('delete', sidecar)}
                >
                  {busy === 'delete' ? visionWorking.delete : 'Delete'}
                </button>
              {:else}
                <button type="button" class="primary" disabled={Boolean(busy)} onclick={() => actVision('download', sidecar)}>
                  {busy === 'download' ? visionWorking.download : 'Retry'}
                </button>
                <button type="button" disabled={Boolean(busy)} onclick={() => actVision('delete', sidecar)}>
                  {busy === 'delete' ? visionWorking.delete : 'Delete'}
                </button>
              {/if}
            </div>
          </div>
          {#if progress}
            <div class="vision-local-track" role="progressbar" aria-label="Vision download progress" aria-valuemin="0" aria-valuemax="100" aria-valuenow={percent}>
              <div class="vision-local-fill" class:paused={transfer.state === 'paused' || transfer.state === 'queued'} style:width={`${percent}%`}></div>
            </div>
            <div class="vision-local-stats"><span>{progress.amount}</span><span>{progress.status}</span></div>
          {:else if transfer.state === 'failed'}
            <p role="alert">{transfer.message}</p>
          {/if}
        </div>
      {/each}
    </div>
  {/if}
  <Hub />
</section>
