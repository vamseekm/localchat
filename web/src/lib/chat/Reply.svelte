<!-- Show the last three rendered thinking lines until the reader expands them. -->
<script lang="ts">
  import { parseReply } from './protocol.js';
  let { content, live }: { content: string; live: boolean } = $props();
  let parsed = $derived(parseReply(content));
  let expanded = $state(false);
  let height = $state(0);
  let clipped = $derived(height > 60);
</script>
<div class="reply">
  {#if parsed.thinking || (live && parsed.open)}
    <button class="thought" aria-expanded={clipped ? expanded : undefined} disabled={!clipped} onclick={() => expanded = !expanded}>
      <span class="heading">
        {#if live && parsed.open}
          <i class="live"></i>Thinking...
        {:else if clipped}
          <svg width="12" height="12" viewBox="0 0 12 12" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            {#if expanded}<path d="M2.5 4.5L6 8l3.5-3.5" />{:else}<path d="M4.5 2.5L8 6l-3.5 3.5" />{/if}
          </svg>
          Thinking
        {:else}
          <i></i>Thinking
        {/if}
      </span>
      {#if parsed.thinking}
        <span class="preview" class:collapsed={!expanded} class:streaming={live && parsed.open}><span bind:clientHeight={height}>{parsed.thinking}</span></span>
      {/if}
    </button>
  {/if}
  <div class="answer">{parsed.answer || (live && !parsed.thinking && !parsed.open ? '...' : '')}</div>
</div>
<style>
  .reply { width: 100%; }
  .answer { white-space: pre-wrap; overflow-wrap: anywhere; line-height: 1.68; }
  .thought {
    display: block;
    width: 100%;
    margin-bottom: 12px;
    text-align: left;
    padding: 0;
    border: 0;
    background: none;
    color: var(--muted);
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    font-size: var(--text-meta);
  }
  .thought:disabled { cursor: default; }
  .thought:not(:disabled):hover .heading { color: var(--text); }
  .heading { display: inline-flex; gap: 6px; align-items: center; font-weight: 600; min-height: 24px; margin-bottom: 4px; }
  i { width: 6px; height: 6px; border-radius: var(--round-radius); background: var(--muted); }
  i.live { background: var(--live); }
  .preview {
    display: flex;
    flex-direction: column;
    justify-content: flex-end;
    overflow: hidden;
    margin-left: 4px;
    padding-left: 14px;
    border-left: 2px solid var(--elevated);
    line-height: 20px;
  }
  .preview.streaming { border-left-color: var(--selected); }
  .preview > span { flex: none; }
  .collapsed { max-height: 60px; }
</style>
