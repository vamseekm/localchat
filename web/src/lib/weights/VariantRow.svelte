<!-- Render one local weights strip row or one Hub quantization grid cell with memory-fit and transfer progress. -->
<script lang="ts">
  import { act, hostMemory, pending } from './monitor';
  import { bytes, fitLabel, fitSummary, localRowMeta, transferProgress } from './format';
  import type { Variant, HubRepo, Action, VisionDownloadOption } from './types';

  let {
    row,
    modelName = '',
    hubRepo,
    visionOption = null,
    mode = 'local',
    showFit = false
  }: {
    row: Variant;
    modelName?: string;
    hubRepo?: HubRepo;
    visionOption?: VisionDownloadOption | null;
    mode?: 'local' | 'hub';
    showFit?: boolean;
  } = $props();

  let transfer = $derived(row.download);
  let progress = $derived(
    transfer.state === 'downloading' ||
      transfer.state === 'paused' ||
      (transfer.state === 'queued' && transfer.downloaded_bytes > 0)
      ? transferProgress(transfer, row.size_bytes)
      : null
  );
  let percent = $derived(progress ? Math.round(progress.ratio * 100) : 0);
  let baseSize = $derived(mode === 'local' && transfer.state === 'downloaded' ? transfer.size_bytes : row.size_bytes);
  let pairedVisionSize = $derived(
    mode === 'local' && row.supports_vision && (row.vision_size_bytes ?? 0) > 0 ? row.vision_size_bytes! : 0
  );
  let size = $derived(baseSize + pairedVisionSize);
  let sizeTitle = $derived(
    pairedVisionSize > 0 ? `${bytes(baseSize)} weights + ${bytes(pairedVisionSize)} Vision` : undefined
  );
  let isLocal = $derived(row.source === 'local');
  let isMissing = $derived(transfer.state === 'missing');
  let metaText = $derived(localRowMeta(row));
  let metaTitle = $derived(
    isLocal
      ? [row.local_path, row.vision_path].filter(Boolean).join('\n') || undefined
      : undefined
  );
  let fit = $derived(row.fit ?? null);
  let tooLarge = $derived(fit?.level === 'too_large');
  let fitText = $derived(fit ? fitLabel(fit) : '');
  let fitEst = $derived(fit && fit.level !== 'fits' ? `(~${bytes(fit.estimated_bytes)})` : '');
  let fitTitle = $derived(fit ? fitSummary(fit, $hostMemory) : undefined);
  let hasFitCol = $derived(mode === 'local' && (showFit || Boolean(fit)));
  const working = {
    download: 'Starting...',
    pause: 'Pausing...',
    cancel: 'Cancelling...',
    delete: 'Deleting...',
    load: 'Loading...',
    unload: 'Unloading...'
  };
  function pendingLabel(action: Action): string {
    return action === 'delete' && isLocal ? 'Unlinking...' : working[action];
  }
</script>

{#snippet button(action: Action, label: string, primary = false)}
  <button
    type="button"
    class:primary
    class:quiet={mode === 'hub' && !primary}
    disabled={!!$pending[row.id]}
    onclick={() => act(action, row, hubRepo, action === 'download' ? visionOption : null)}
  >
    {$pending[row.id] === action ? pendingLabel(action) : label}
  </button>
{/snippet}

{#snippet fitIndicator()}
  {#if fit}
    <span
      class="fit"
      class:fits={fit.level === 'fits'}
      class:tight={fit.level === 'tight'}
      class:too-large={fit.level === 'too_large'}
      title={fitTitle}
      aria-label={fitTitle}
    >
      <i aria-hidden="true"></i>
      <span class="fit-text"><span class="fit-word">{fitText}</span>{#if fitEst}{' '}<span class="fit-est">{fitEst}</span>{/if}</span>
    </span>
  {/if}
{/snippet}

<div
  class="variant"
  class:hub={mode === 'hub'}
  class:local={mode === 'local'}
  class:has-fit={hasFitCol}
  class:too-large={tooLarge}
  class:missing={isMissing}
>
  <div class="grid">
    {#if mode === 'hub'}
      <div class="hub-info">
        <div class="hub-top">
          <strong class="quant">{row.quantization}</strong>
          {#if row.files.length > 1}
            <span class="meta">· {row.files.length} shards</span>
          {/if}
        </div>
        <div class="hub-sub">
          <span class="size">{bytes(size)}</span>
          {#if fit}
            <span class="sep" aria-hidden="true">·</span>
            {@render fitIndicator()}
          {/if}
        </div>
      </div>
    {:else}
      <div class="label">
        <strong class="model-name">{modelName}</strong>
        <span class="meta" title={metaTitle}>{metaText}</span>
      </div>
      <span class="size" title={sizeTitle}>{bytes(size)}</span>
      {#if hasFitCol}
        <span class="fit-col">{@render fitIndicator()}</span>
      {/if}
    {/if}
    <div class="actions">
      {#if row.active}
        <span class="active"><i></i>Active</span>{@render button('unload', 'Unload')}
      {:else if transfer.state === 'downloaded'}
        {@render button('load', 'Use in chat', !tooLarge)}{@render button('delete', isLocal ? 'Unlink' : 'Delete')}
      {:else if transfer.state === 'missing'}
        <span class="missing-status">Missing</span>{@render button('delete', 'Unlink')}
      {:else if transfer.state === 'downloading'}
        {@render button('pause', 'Pause')}{@render button('cancel', 'Cancel')}
      {:else if transfer.state === 'queued'}
        {#if transfer.downloaded_bytes > 0}
          {@render button('pause', 'Pause')}{@render button('cancel', 'Cancel')}
        {:else}
          <span class="queued">Queued #{transfer.position}</span>{@render button('cancel', 'Cancel')}
        {/if}
      {:else if transfer.state === 'paused'}
        {@render button('download', 'Resume', !tooLarge)}{@render button('cancel', 'Cancel')}
      {:else}
        {@render button('download', transfer.state === 'failed' ? 'Retry' : 'Download', mode === 'local' && !tooLarge)}
      {/if}
    </div>
  </div>

  {#if progress}
    <div class="track" role="progressbar" aria-label="Download progress" aria-valuemin="0" aria-valuemax="100" aria-valuenow={percent}>
      <div class="fill" class:paused={transfer.state === 'paused' || transfer.state === 'queued'} style:width={`${percent}%`}></div>
    </div>
    <div class="stats"><span>{progress.amount}</span><span>{progress.status}</span></div>
  {:else if transfer.state === 'failed'}
    <p role="alert">{transfer.message}</p>
  {/if}
</div>

<style>
  .variant {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .variant.local {
    padding: 5px 8px;
    border-radius: 7px;
  }
  .variant.hub {
    background: var(--surface-inset);
    border-radius: var(--control-radius);
    box-shadow: var(--shadow-inset-sm);
    padding: 8px 10px;
    justify-content: center;
  }
  .grid {
    display: grid;
    align-items: center;
    gap: 12px;
  }
  .variant.local .grid {
    grid-template-columns: minmax(0, 1fr) 82px 176px;
    min-height: 34px;
  }
  .variant.local.has-fit .grid {
    grid-template-columns: minmax(0, 1fr) 72px 164px 176px;
  }
  .variant.hub .grid {
    grid-template-columns: minmax(0, 1fr) auto;
    gap: 10px;
    min-height: 36px;
  }
  .label {
    min-width: 0;
    display: flex;
    align-items: baseline;
    gap: 8px;
    overflow: hidden;
  }
  .hub-info {
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .hub-top, .hub-sub {
    min-width: 0;
    display: flex;
    align-items: center;
    gap: 6px;
    flex-wrap: wrap;
  }
  .model-name, .quant {
    font-size: var(--text-body);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .model-name { font-weight: 600; }
  .quant { font-weight: 700; font-size: 13.5px; font-variant-numeric: tabular-nums; }
  .meta {
    font-size: var(--text-meta);
    color: var(--muted);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .size {
    text-align: right;
    font-size: var(--text-meta);
    color: var(--muted);
    font-variant-numeric: tabular-nums;
    white-space: nowrap;
  }
  .variant.hub .size { text-align: left; }
  .sep { font-size: var(--text-meta); color: var(--muted); }
  .fit-col {
    display: flex;
    align-items: center;
    padding-left: 8px;
    min-width: 0;
  }
  .fit {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    font-size: var(--text-meta);
    font-variant-numeric: tabular-nums;
    white-space: nowrap;
    min-width: 0;
  }
  .fit i {
    width: 6px;
    height: 6px;
    border-radius: var(--round-radius);
    display: inline-block;
    flex-shrink: 0;
  }
  .fit.fits i { background: var(--live); opacity: 0.65; }
  .fit.fits .fit-word { color: var(--muted); }
  .fit.tight i { background: var(--warn); }
  .fit.tight .fit-word { color: var(--text); }
  .fit.tight .fit-est { color: var(--muted); }
  .fit.too-large i { background: transparent; box-shadow: inset 0 0 0 1.5px var(--fit-dim-text); }
  .fit.too-large .fit-word,
  .fit.too-large .fit-est { color: var(--fit-dim-text); }
  .variant.too-large .model-name,
  .variant.too-large .quant,
  .variant.missing .model-name { color: var(--fit-dim-title); }
  .variant.too-large .meta,
  .variant.too-large .size,
  .variant.too-large .sep,
  .variant.missing .meta,
  .variant.missing .size { color: var(--fit-dim-text); }
  .actions { display: flex; align-items: center; justify-content: flex-end; gap: 6px; }
  .actions button { height: 28px; padding: 0 11px; border-radius: 7px; }
  .actions button.quiet { background: var(--elevated); color: var(--text); }
  .actions button.quiet:hover:enabled { background: var(--text); color: var(--on-primary); box-shadow: var(--shadow-primary); }
  .active {
    display: inline-flex;
    align-items: center;
    gap: 7px;
    padding: 0 6px;
    font-size: var(--text-meta);
    font-weight: 600;
    color: var(--text);
    white-space: nowrap;
  }
  .active i { width: 6px; height: 6px; border-radius: var(--round-radius); background: var(--live); display: inline-block; }
  .missing-status {
    padding: 0 6px;
    font-size: var(--text-meta);
    font-weight: 600;
    color: var(--warn);
    white-space: nowrap;
  }
  .queued {
    padding: 0 4px;
    font-size: var(--text-meta);
    color: var(--muted);
    font-variant-numeric: tabular-nums;
    white-space: nowrap;
  }
  .track {
    width: 100%;
    height: 4px;
    border-radius: 3px;
    background: var(--surface-inset);
    box-shadow: var(--shadow-inset-sm);
    overflow: hidden;
  }
  .variant.hub .track { background: var(--surface-deep); }
  .fill { height: 100%; background: var(--text); border-radius: 3px; }
  .fill.paused { background: var(--muted); }
  .stats {
    display: flex;
    align-items: center;
    justify-content: space-between;
    flex-wrap: wrap;
    gap: 8px;
    font-size: var(--text-meta);
    color: var(--muted);
    font-variant-numeric: tabular-nums;
  }
  @media (width < 960px) {
    .variant.local.has-fit .grid {
      grid-template-columns: minmax(0, 1fr) auto;
      gap: 6px 10px;
    }
    .variant.local.has-fit .fit-col {
      grid-column: 1 / -1;
      padding-left: 0;
    }
    .variant.local.has-fit .fit-col:empty { display: none; }
    .variant.local.has-fit .actions {
      grid-column: 1 / -1;
      justify-content: flex-start;
    }
  }
  @media (width < 760px) {
    .variant.local .grid,
    .variant.hub .grid {
      grid-template-columns: minmax(0, 1fr) auto;
      gap: 6px 10px;
    }
    .label { flex-wrap: wrap; gap: 2px 8px; }
    .hub-info { grid-column: 1 / -1; }
    .actions { grid-column: 1 / -1; justify-content: flex-start; }
  }
  @media (pointer: coarse) {
    .actions button {
      min-height: 40px;
      padding: 0 14px;
    }
  }
</style>
