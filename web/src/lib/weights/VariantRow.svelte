<!-- Render one local weights strip row or one Hub quantization grid cell with transfer progress. -->
<script lang="ts">
  import { act, pending } from './monitor';
  import { bytes, repoAuthor, transferProgress } from './format';
  import type { Variant, HubRepo, Action } from './types';

  let {
    row,
    modelName = '',
    hubRepo,
    mode = 'local'
  }: { row: Variant; modelName?: string; hubRepo?: HubRepo; mode?: 'local' | 'hub' } = $props();

  let transfer = $derived(row.download);
  let progress = $derived(
    transfer.state === 'downloading' ||
      transfer.state === 'paused' ||
      (transfer.state === 'queued' && transfer.downloaded_bytes > 0)
      ? transferProgress(transfer, row.size_bytes)
      : null
  );
  let percent = $derived(progress ? Math.round(progress.ratio * 100) : 0);
  let size = $derived(mode === 'local' && transfer.state === 'downloaded' ? transfer.size_bytes : row.size_bytes);
  let author = $derived(repoAuthor(row.repo.trim()));
  const working = {
    download: 'Starting...',
    pause: 'Pausing...',
    cancel: 'Cancelling...',
    delete: 'Deleting...',
    load: 'Loading...',
    unload: 'Unloading...'
  };
</script>

{#snippet button(action: Action, label: string, primary = false)}
  <button
    type="button"
    class:primary
    class:quiet={mode === 'hub' && !primary}
    disabled={!!$pending[row.id]}
    onclick={() => act(action, row, hubRepo)}
  >
    {$pending[row.id] === action ? working[action] : label}
  </button>
{/snippet}

<div class="variant" class:hub={mode === 'hub'} class:local={mode === 'local'}>
  <div class="grid">
    {#if mode === 'hub'}
      <div class="label">
        <strong class="quant">{row.quantization}</strong>
        {#if row.files.length > 1}
          <span class="meta">· {row.files.length} shards</span>
        {/if}
      </div>
    {:else}
      <div class="label">
        <strong class="model-name">{modelName}</strong>
        <span class="meta">{row.quantization}{author ? ' · ' + author : ''}</span>
      </div>
    {/if}
    <span class="size">{bytes(size)}</span>
    <div class="actions">
      {#if row.active}
        <span class="active"><i></i>Active</span>{@render button('unload', 'Unload')}
      {:else if transfer.state === 'downloaded'}
        {@render button('load', 'Use in chat', true)}{@render button('delete', 'Delete')}
      {:else if transfer.state === 'downloading'}
        {@render button('pause', 'Pause')}{@render button('cancel', 'Cancel')}
      {:else if transfer.state === 'queued'}
        {#if transfer.downloaded_bytes > 0}
          {@render button('pause', 'Pause')}{@render button('cancel', 'Cancel')}
        {:else}
          <span class="queued">Queued #{transfer.position}</span>{@render button('cancel', 'Cancel')}
        {/if}
      {:else if transfer.state === 'paused'}
        {@render button('download', 'Resume', true)}{@render button('cancel', 'Cancel')}
      {:else}
        {@render button('download', transfer.state === 'failed' ? 'Retry' : 'Download', mode === 'local')}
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
    padding: 7px 10px;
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
  .variant.hub .grid {
    grid-template-columns: minmax(0, 1fr) 68px auto;
    gap: 10px;
    min-height: 30px;
  }
  .label {
    min-width: 0;
    display: flex;
    align-items: baseline;
    gap: 8px;
    overflow: hidden;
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
  @media (width < 760px) {
    .variant.local .grid,
    .variant.hub .grid {
      grid-template-columns: minmax(0, 1fr) auto;
      gap: 6px 10px;
    }
    .label { flex-wrap: wrap; gap: 2px 8px; }
    .actions { grid-column: 1 / -1; justify-content: flex-start; }
  }
</style>
