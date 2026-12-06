<script lang="ts">
  import { onMount } from 'svelte';
  import { requestJson } from '$lib/shared/api.js';
  import { defaults, ordered, step } from '$lib/settings/editor.js';
  import type { Settings } from '$lib/settings/types';

  type Toggle = 'auto_load_last_weights' | 'enable_thinking';
  type Weight = {name: string, variants: {id: string, quantization: string, download: {state: string}}[]};
  const ranges = [{field: 'temperature', label: 'Temperature'}, {field: 'top_p', label: 'Top-p'}] as const;
  let draft = $state({...defaults});
  let stored = $state<Settings>();
  let catalog = $state<Weight[]>([]);
  let status = $state<'loading' | 'failed' | 'clean' | 'saving' | 'saved' | 'dirty'>('loading');
  let revision = 0;
  let error = $state('');
  let busy = $derived(!stored || status === 'saving');
  let active = $derived.by(() => {
    const id = stored?.active_weight_id;
    if (!id) return '';
    for (const weights of catalog) {
      const variant = weights.variants.find(v => v.id === id);
      if (variant) return [weights.name, variant.quantization.trim(), variant.download.state === 'downloaded' ? '' : 'Not downloaded'].filter(Boolean).join(' · ');
    }
    return id;
  });

  function fields(s: Settings) {
    return {auto_load_last_weights: s.auto_load_last_weights, enable_thinking: s.enable_thinking,
      temperature: s.temperature, top_p: s.top_p, system_prompt: s.system_prompt ?? ''};
  }

  async function read() {
    status = 'loading';
    error = '';
    try {
      const response: Settings | undefined = await ordered(() => requestJson('/api/settings'));
      if (!response) throw new Error('Empty settings response');
      stored = response;
      draft = fields(response);
      status = 'clean';
    } catch (cause) {
      error = String(cause);
      status = 'failed';
    }
  }

  onMount(() => {
    const controller = new AbortController();
    read();
    requestJson<{weights: Weight[]}>('/api/weights', {signal: controller.signal})
      .then(response => { catalog = response?.weights ?? []; })
      .catch(() => {}); // Use the saved ID when the catalog is unavailable.
    return () => controller.abort();
  });

  function edit() {
    revision++;
    if (status !== 'saving') status = 'dirty';
  }

  async function persist(toggle?: Toggle, reset = false) {
    if (busy || !stored) return;
    const wasDirty = status === 'dirty';
    const submitted = revision;
    if (reset) draft = {...defaults};
    if (toggle) draft[toggle] = !draft[toggle];
    const patch = toggle ? {[toggle]: draft[toggle]} : {...draft, system_prompt: draft.system_prompt.trim() || null};
    status = 'saving';
    error = '';
    try {
      const response: Settings | undefined = await ordered(() => requestJson('/api/settings', {method: 'PATCH', body: patch}));
      if (!response) throw new Error('Empty settings response');
      stored = response;
      if (toggle) draft[toggle] = response[toggle];
      else if (revision === submitted) draft = fields(response);
      status = revision !== submitted || (toggle && wasDirty) ? 'dirty' : 'saved';
    } catch (cause) {
      error = String(cause);
      if (toggle) draft[toggle] = stored[toggle];
      status = !toggle || wasDirty || revision !== submitted ? 'dirty' : 'clean';
    }
  }
</script>

{#snippet toggle(field: Toggle, label: string)}
  <div class="row">
    <strong>{label}</strong>
    <button type="button" role="switch" aria-label={label} aria-checked={draft[field]} disabled={busy}
      onclick={() => persist(field)}><span></span></button>
  </div>
{/snippet}

<div class="page">
  <h1>Settings</h1>
  {#if error}<div role="alert">{error} {#if status === 'failed'}<button onclick={read}>Retry</button>{/if}</div>{/if}
  <section aria-label="Startup">
    {@render toggle('auto_load_last_weights', 'Auto-load last weights')}
    {#if active}<div class="row inset"><span>Last active</span><strong>{active}</strong></div>{/if}
  </section>
  <form onsubmit={event => {event.preventDefault(); persist();}}>
    <h2>Generation</h2>
    <div class="inset">{@render toggle('enable_thinking', 'Enable thinking')}</div>
    <label>System prompt
      <input placeholder="System prompt..." disabled={!stored} value={draft.system_prompt}
        oninput={event => {draft.system_prompt = event.currentTarget.value; edit();}} />
    </label>
    <div class="ranges">
      {#each ranges as {field, label}}
        <div class="row inset">
          <strong>{label}</strong>
          <div class="steps">
            <button type="button" aria-label={'Decrease ' + label} disabled={!stored}
              onclick={() => {draft[field] = step(field, draft[field], -1); edit();}}>−</button>
            <output aria-label={label}>{draft[field].toFixed(2)}</output>
            <button type="button" aria-label={'Increase ' + label} disabled={!stored}
              onclick={() => {draft[field] = step(field, draft[field], 1); edit();}}>+</button>
          </div>
        </div>
      {/each}
    </div>
    <div class="row">
      <div class="steps"><button class="primary" disabled={busy}>Save</button>
        <button type="button" disabled={busy} onclick={() => persist(undefined, true)}>Reset</button></div>
      <span role="status" class:saved={status === 'saved'}>{status === 'dirty' ? 'Unsaved' : status === 'saving' ? 'Saving...' : status === 'saved' ? 'Saved' : ''}</span>
    </div>
  </form>
  <section><h2>Storage</h2><div class="row storage"><span>Database</span>
    <span>{stored?.storage_path ?? (status === 'failed' ? 'Unavailable' : 'Loading...')}</span></div></section>
</div>

<style>
  .page { max-width: 768px; margin: auto; padding: 24px; display: grid; gap: 20px; font-size: 14px; }
  h1, h2 { margin: 0; }
  h1 { font-size: 18px; }
  h2 { font-size: 16px; }
  section, form { min-width: 0; display: grid; gap: 14px; background: var(--surface); border: 1px solid var(--border); padding: 16px; border-radius: var(--card-radius); }
  .row, .steps { display: flex; justify-content: space-between; align-items: center; gap: 8px; }
  .row { flex-wrap: wrap; overflow-wrap: anywhere; }
  .inset { padding: 8px 10px; border-radius: var(--card-radius); background: var(--elevated); }
  .ranges { display: grid; grid-template-columns: repeat(auto-fit, minmax(min(100%, 220px), 1fr)); gap: 12px; }
  label { display: grid; gap: 6px; font-weight: bold; }
  button, input { border: 1px solid var(--border-strong); border-radius: var(--control-radius); color: var(--text); background: var(--surface); padding: 5px 10px; }
  input { width: 100%; background: var(--canvas); border-radius: var(--composer-radius); font-weight: normal; }
  button:hover:enabled { border-color: var(--muted); }
  button:disabled { opacity: .55; cursor: default; }
  .primary { background: var(--text); color: var(--canvas); font-weight: bold; }
  output { font-variant-numeric: tabular-nums; }
  [role=switch] { width: 36px; height: 22px; border-radius: var(--switch-radius); padding: 3px; background: var(--selected); }
  [role=switch] span { display: block; border-radius: 50%; width: 14px; height: 14px; background: var(--muted); }
  [aria-checked=true] { background: var(--text); }
  [aria-checked=true] span { margin-left: auto; background: var(--canvas); }
  .storage, [role=status] { color: var(--muted); }
  .saved::before { content: ''; display: inline-block; width: 6px; height: 6px; margin-right: 6px; border-radius: 50%; background: var(--live); }
  @media (width < 760px) { .page { padding: 16px 12px; } }
</style>
