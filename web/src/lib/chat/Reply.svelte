<!-- Show the last three rendered thinking lines until the reader expands them. -->
<script lang="ts">
  import { parseReply } from './protocol.js';
  let { content, live }: { content: string; live: boolean } = $props();
  let parsed = $derived(parseReply(content));
  let expanded = $state(false);
  let height = $state(0);
  let clipped = $derived(height > 57);
</script>
<div class="reply">
  {#if parsed.thinking || (live && parsed.open)}
    <button class="thought" aria-expanded={clipped ? expanded : undefined} disabled={!clipped} onclick={() => expanded = !expanded}>
      <span class="heading">
        {#if live && parsed.open}<i class="live"></i>Thinking...
        {:else if clipped}{expanded ? '−' : '+'} Thinking
        {:else}<i></i>Thinking{/if}
      </span>
      {#if parsed.thinking}
        <span class="preview" class:collapsed={!expanded}><span bind:clientHeight={height}>{parsed.thinking}</span></span>
      {/if}
    </button>
  {/if}
  {parsed.answer || (live && !parsed.thinking && !parsed.open ? '...' : '')}
</div>
<style>
  .reply { width:100%; white-space:pre-wrap; overflow-wrap:anywhere; line-height:22px; }
  .thought { display:block; width:100%; margin-bottom:6px; text-align:left; padding:0; border:0; background:none; color:var(--muted); white-space:pre-wrap; overflow-wrap:anywhere; font-size:13px; }
  .thought:disabled { cursor:default; }
  .heading { display:flex; gap:6px; align-items:center; font-weight:bold; min-height:24px; }
  i { width:5px; height:5px; border-radius:50%; background:var(--muted); }
  i.live { background:var(--live); }
  .preview { display:flex; flex-direction:column; justify-content:flex-end; overflow:hidden; margin-left:5px; padding-left:12px; border-left:2px solid var(--border); line-height:19px; }
  .preview > span { flex:none; }
  .collapsed { max-height:57px; }
</style>
