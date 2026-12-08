<script lang="ts">
  import {onMount, tick} from 'svelte';
  import {requestJson} from '$lib/shared/api.js';
  import {catalog} from './monitor';
  import {contextLength, groupMetadata} from './format.js';
  import VariantRow from './VariantRow.svelte';
  import type {Group, Details, Variant} from './types';

  type Result<T> = {state:'idle'|'loading'} | {state:'error'; message:string} | {state:'ready'; data:T};
  let input: HTMLInputElement;
  let back = $state<HTMLButtonElement>();
  let query = $state(''), submitted = $state(''), sort = $state('downloads');
  let results = $state<Result<Group[]>>({state:'idle'});
  let detail = $state<Result<Details>>({state:'idle'});
  let selected = $state<Group>();
  let expanded = $state(false);
  let searchRead: AbortController | undefined, detailRead: AbortController | undefined;
  let live = $derived(new Map(($catalog ?? []).flatMap(m => m.variants.map(v => [v.id,v] as const))));
  let selectedMeta = $derived(selected && groupMetadata(selected));
  onMount(() => {
    input.focus();
    return () => { searchRead?.abort(); detailRead?.abort(); };
  });

  function clear() {
    searchRead?.abort();
    detailRead?.abort();
    query = submitted = '';
    selected = undefined;
    results = {state:'idle'};
    input.focus();
  }

  async function search() {
    searchRead?.abort();
    detailRead?.abort();
    selected = undefined;
    submitted = query.trim();
    if (!submitted) return clear();
    const controller = searchRead = new AbortController();
    results = {state:'loading'};
    try {
      const params = new URLSearchParams({q:submitted,sort});
      const data = await requestJson<{results:Group[]}>(`/api/weights/search?${params}`, {signal:controller.signal});
      if (controller.signal.aborted) return;
      const groups = data?.results ?? [];
      results = {state:'ready',data:groups};
      if (groups[0]) void select(groups[0]);
    } catch (err) {
      if (!controller.signal.aborted) results = {state:'error',message:String(err)};
    }
  }

  function changeSort(value: string) {
    if (sort === value) return;
    sort = value;
    if (!query.trim()) query = submitted;
    if (query) void search();
  }

  async function select(group: Group, focus = false) {
    detailRead?.abort();
    const controller = detailRead = new AbortController();
    selected = group;
    expanded = false;
    detail = {state:'loading'};
    if (focus) {await tick(); if (back?.offsetWidth) back.focus();}
    const params = new URLSearchParams({repos:group.sources.map(s => s.repo).join(',')});
    if (group.base_repo) params.set('base_repo',group.base_repo);
    try {
      const data = await requestJson<Details>(`/api/weights/search/files?${params}`, {signal:controller.signal});
      if (!controller.signal.aborted && data) detail = {state:'ready',data};
    } catch (err) {
      if (!controller.signal.aborted) detail = {state:'error',message:String(err)};
    }
  }

  async function list() {
    const id = selected?.id;
    detailRead?.abort();
    selected = undefined;
    await tick();
    document.getElementById('hub-' + id)?.focus();
  }

  function precision(v:Details['variants'][number], repo:string): Variant {
    const local = live.get(v.weight_id);
    return {...v, repo:v.repo || repo, id:v.weight_id, active:local?.active ?? false,
      download:local?.download ?? ($catalog ? {state:'not_downloaded'} : v.download)};
  }
  function preview(summary: string) {
    const chars = Array.from(summary);
    if (expanded || chars.length <= 300) return summary;
    const part = chars.slice(0,300).join('');
    const end = part.search(/\s+\S*$/u);
    return (end > part.length / 2 ? part.slice(0,end) : part) + '…';
  }

</script>

<form onsubmit={(e) => {e.preventDefault();void search();}}>
  <div class="field">
    <svg width="15" height="15" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" aria-hidden="true">
      <circle cx="7" cy="7" r="4.5" /><line x1="10.5" y1="10.5" x2="14" y2="14" />
    </svg>
    <input bind:this={input} bind:value={query} aria-label="Search Hugging Face" placeholder="Search Hugging Face..." onkeydown={(e) => {if (e.key === 'Escape') clear()}}/>
    {#if query || submitted}<button class="clear" type="button" onclick={clear}>Clear</button>{/if}
  </div>
  <button class="primary">Search</button>
</form>
<div class="sort" role="group" aria-label="Sort results">
  {#each ['downloads','trending','likes','recent'] as item}
    <button aria-pressed={sort === item} onclick={() => changeSort(item)}>{item}</button>
  {/each}
</div>
{#if results.state === 'loading'}<p>Searching...</p>
{:else if results.state === 'error'}<p role="alert">{results.message}</p>
{:else if results.state === 'ready'}
  {#if !results.data.length}<p>No GGUF models found for “{submitted}”.</p>
  {:else}
    <div class="split" class:chosen={!!selected}>
      <div class="list" aria-label="Search results">
        {#each results.data as group (group.id)}
          {@const meta = groupMetadata(group)}
          <button id={'hub-'+group.id} aria-pressed={selected?.id === group.id} onclick={() => select(group,true)}>
            <strong>{group.display_name}</strong><span>{meta.repo}</span>
            <span>{meta.list}</span>
          </button>
        {/each}
      </div>
      {#if selected && selectedMeta}
        <section class="detail">
          <button class="back" bind:this={back} onclick={list}>Back</button>
          <h3>{selected.display_name}</h3>
          {#if selectedMeta.detail}<p>{selectedMeta.detail}</p>{/if}
          <p>{selectedMeta.stats}</p>
          {#if detail.state === 'loading'}<p>Loading...</p>
          {:else if detail.state === 'error'}<p role="alert">{detail.message} <button onclick={() => selected && select(selected)}>Retry</button></p>
          {:else if detail.state === 'ready'}
            {@const card = detail.data.card}
            {#if card}
              <div class="card">
                <strong>Model card</strong>
                {#if card.source_url.startsWith('https://')}<a href={card.source_url} target="_blank" rel="noreferrer">{card.source_url.replace('https://huggingface.co/','')}</a>{/if}
                <p>{[card.architecture,card.parameters,card.context_length != null && contextLength(card.context_length)+' context',card.license,card.last_modified?.slice(0,10)].filter(Boolean).join(' · ')}</p>
                <p class="summary">{preview(card.summary)}</p>
                {#if Array.from(card.summary).length > 300}<button aria-expanded={expanded} onclick={() => expanded=!expanded}>{expanded?'Show less':'Show full'}</button>{/if}
              </div>
            {/if}
            <h3>Precisions</h3>
            {#each detail.data.variants as variant (variant.weight_id)}
              <VariantRow row={precision(variant, detail.data.repo)} group={selected}/>
            {:else}<p>No loadable GGUF weight files found for this model.</p>{/each}
          {/if}
        </section>
      {/if}
    </div>
  {/if}
{/if}

<style>
  form, .field, .sort { display: flex; align-items: center; }
  form { gap: 10px; }
  .field {
    flex: 1;
    min-width: 0;
    height: 42px;
    padding: 0 10px 0 14px;
    gap: 10px;
    background: var(--surface);
    color: var(--muted);
    border-radius: var(--control-radius);
    box-shadow: inset 0 0 0 1px var(--hairline);
  }
  .field:focus-within { box-shadow: inset 0 0 0 1px var(--hairline-focus); }
  input {
    background: transparent;
    border: 0;
    color: var(--text);
    height: 100%;
    padding: 0;
    min-width: 0;
    flex: 1;
    font-size: var(--text-body);
  }
  input::placeholder { color: var(--muted); }
  input:focus-visible { outline: none; }
  .clear { height: 28px; padding: 0 10px; }
  form > .primary { height: 42px; padding: 0 18px; }
  .sort { gap: 6px; margin: 12px 0 18px; flex-wrap: wrap; }
  .sort button {
    height: 30px;
    padding: 0 12px;
    background: transparent;
    color: var(--muted);
    text-transform: capitalize;
  }
  .sort button:hover:enabled { background: var(--surface); color: var(--text); }
  .sort button[aria-pressed=true] { background: var(--elevated); color: var(--text); }
  .split { display: grid; grid-template-columns: minmax(190px, 29%) minmax(0, 1fr); margin-bottom: 16px; overflow: hidden; }
  .list { padding: 10px; max-height: 600px; overflow: auto; display: flex; flex-direction: column; gap: 4px; background: var(--surface); }
  .list button {
    height: auto;
    padding: 10px 12px;
    display: block;
    text-align: left;
    width: 100%;
    background: transparent;
    color: var(--muted);
    font-weight: 400;
    overflow-wrap: anywhere;
  }
  .list button:hover:enabled { background: var(--elevated); color: var(--text); }
  .list button[aria-pressed=true] { background: var(--elevated); color: var(--text); }
  .list strong { display: block; color: var(--text); font-weight: 600; margin-bottom: 2px; }
  .list span { display: block; font-size: var(--text-meta); line-height: 1.45; }
  .detail { padding: 18px 20px; min-width: 0; overflow-wrap: anywhere; background: var(--surface); }
  .detail p { margin: 6px 0; }
  .card { margin: 14px 0 18px; background: var(--canvas); padding: 14px 16px; border-radius: var(--control-radius); }
  .summary { white-space: pre-line; line-height: 1.55; }
  .card button { margin-top: 8px; height: 30px; }
  a { color: var(--muted); margin-left: 8px; font-size: var(--text-meta); }
  a:hover { color: var(--text); }
  .back { display: none; }
  @media (width < 760px) {
    .split { display: block; }
    .chosen .list { display: none; }
    .detail { padding: 14px; }
    .back { display: inline-flex; margin-bottom: 12px; }
  }
</style>
