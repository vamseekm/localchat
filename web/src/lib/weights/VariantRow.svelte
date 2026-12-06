<script lang="ts">
  import {act, pending} from './monitor';
  import {bytes, transferProgress} from './format';
  import type {Variant, Group, Action} from './types';
  let {row, group, showRepo = false}: {row: Variant; group?: Group; showRepo?: boolean} = $props();
  let transfer = $derived(row.download);
  let progress = $derived(transfer.state === 'downloading' || transfer.state === 'paused'
    ? transferProgress(transfer, row.size_bytes) : null);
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
    <span>{bytes(size)}{group && row.files.length > 1 ? ' · ' + row.files.length + ' shards' : ''}</span>
    {#if (showRepo && row.repo.trim()) || group}
      <div class="repo">{row.repo}{#if group}<small>{row.files[0] ?? 'weights.gguf'}{row.files.length > 1 ? ' (+' + (row.files.length - 1) + ' more)' : ''}</small>{/if}</div>
    {/if}
    <div class="actions">
      {#if row.active}Active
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
    <progress aria-label="Download progress" class:paused={transfer.state === 'paused'} value={progress.ratio} max="1"></progress>
    <div class="stats"><span>{progress.amount}</span><span>{progress.status}</span></div>
  {:else if transfer.state === 'failed'}<p role="alert">{transfer.message}</p>{/if}
</div>

<style>
  .variant {background:var(--canvas);border-radius:var(--control-radius);padding:8px 10px}
  .line,.actions,.stats {display:flex;align-items:center;gap:10px}
  .line {flex-wrap:wrap}
  strong {min-width:80px}
  .actions {margin-left:auto;gap:6px}
  .repo {flex:1;min-width:80px;overflow-wrap:anywhere;color:var(--muted)}
  small {display:block;font-size:inherit}
  .stats {justify-content:space-between;flex-wrap:wrap;color:var(--muted)}
  progress {width:100%;height:4px;accent-color:var(--text);display:block;margin:9px 0 5px}
  .paused {accent-color:var(--muted)}
  @media(max-width:759px){strong{min-width:50px}.repo{flex-basis:100%}}
</style>
