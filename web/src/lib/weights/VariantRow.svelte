<script lang="ts">
  import {act, pending} from './monitor';
  import {bytes, transferProgress} from './format';
  import type {Variant, Group, Action} from './types';
  let {row, group, showRepo = false}: {row: Variant; group?: Group; showRepo?: boolean} = $props();
  let transfer = $derived(row.download);
  let progress = $derived(transfer.state === 'downloading' || transfer.state === 'paused'
    ? transferProgress(transfer, row.size_bytes) : null);
  let percent = $derived(progress ? Math.round(progress.ratio * 100) : 0);
  let size = $derived(!group && transfer.state === 'downloaded' ? transfer.size_bytes : row.size_bytes);
  const working = {download:'Starting...', pause:'Pausing...', cancel:'Cancelling...', delete:'Deleting...', load:'Loading...'};
</script>

{#snippet button(action: Action, label: string, primary = false)}
  <button class:primary disabled={!!$pending[row.id]} onclick={() => act(action, row, group)}>
    {$pending[row.id] === action ? working[action] : label}
  </button>
{/snippet}
<div class="variant">
  <div class="line">
    <strong>{row.quantization}</strong>
    <span class="size">{bytes(size)}{group && row.files.length > 1 ? ' · ' + row.files.length + ' shards' : ''}</span>
    {#if (showRepo && row.repo.trim()) || group}
      <div class="repo">{row.repo}{#if group}<small>{row.files[0] ?? 'weights.gguf'}{row.files.length > 1 ? ' (+' + (row.files.length - 1) + ' more)' : ''}</small>{/if}</div>
    {/if}
    <div class="actions">
      {#if row.active}
        <span class="active"><i></i>Active</span>
      {:else if transfer.state === 'downloaded'}
        {@render button('load', 'Use in chat', true)}{@render button('delete', 'Delete')}
      {:else if transfer.state === 'downloading'}
        {@render button('pause', 'Pause')}{@render button('cancel', 'Cancel')}
      {:else if transfer.state === 'paused'}
        {@render button('download', 'Resume', true)}{@render button('cancel', 'Cancel')}
      {:else}
        {@render button('download', transfer.state === 'failed' ? 'Retry' : 'Download', true)}
      {/if}
    </div>
  </div>
  {#if progress}
    <div class="track" role="progressbar" aria-label="Download progress" aria-valuemin="0" aria-valuemax="100" aria-valuenow={percent}>
      <div class="fill" class:paused={transfer.state === 'paused'} style:width={`${percent}%`}></div>
    </div>
    <div class="stats"><span>{progress.amount}</span><span>{progress.status}</span></div>
  {:else if transfer.state === 'failed'}<p role="alert">{transfer.message}</p>{/if}
</div>

<style>
  .variant {
    background: var(--canvas);
    border-radius: var(--control-radius);
    padding: 12px 14px;
  }
  .line, .actions, .stats { display: flex; align-items: center; gap: 12px; }
  .line { flex-wrap: wrap; }
  strong { min-width: 88px; font-weight: 700; }
  .size { font-size: var(--text-meta); color: var(--muted); font-variant-numeric: tabular-nums; }
  .actions { margin-left: auto; gap: 8px; }
  .active {
    display: inline-flex;
    align-items: center;
    gap: 7px;
    padding: 0 6px;
    font-size: var(--text-meta);
    font-weight: 600;
    color: var(--text);
  }
  .active i { width: 6px; height: 6px; border-radius: var(--round-radius); background: var(--live); display: inline-block; }
  .repo { flex: 1; min-width: 80px; overflow-wrap: anywhere; font-size: var(--text-meta); color: var(--muted); }
  small { display: block; font-size: inherit; }
  .track {
    width: 100%;
    height: 4px;
    border-radius: 3px;
    background: var(--elevated);
    overflow: hidden;
    margin: 12px 0 8px;
  }
  .fill { height: 100%; background: var(--text); border-radius: 3px; }
  .fill.paused { background: var(--muted); }
  .stats {
    justify-content: space-between;
    flex-wrap: wrap;
    font-size: var(--text-meta);
    color: var(--muted);
    font-variant-numeric: tabular-nums;
  }
  @media (max-width: 759px) {
    strong { min-width: 56px; }
    .repo { flex-basis: 100%; }
  }
</style>
