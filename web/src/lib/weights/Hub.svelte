<!-- Browse and search Hugging Face GGUF repositories in a full-width expandable table. -->
<script lang="ts">
  import { onMount } from 'svelte';
  import { requestJson } from '$lib/shared/api.js';
  import { actVision, catalog, downloadVision, hostMemory, pending, visionSidecars } from './monitor';
  import {
    adjustFitForVision,
    auxiliaryRoleLabel,
    bytes,
    compactCount,
    contextLength,
    formatAge,
    repoScale,
    transferProgress
  } from './format.js';
  import VariantRow from './VariantRow.svelte';
  import type {
    AuxiliaryFile,
    Details,
    HubRepo,
    Transfer,
    Variant,
    VisionDownloadOption
  } from './types';

  type Result<T> = { state: 'idle' | 'loading' } | { state: 'error'; message: string } | { state: 'ready'; data: T };

  const SORTS = [
    { id: 'trending', label: 'Trending' },
    { id: 'newest', label: 'Newest' },
    { id: 'downloads', label: 'Downloads' },
    { id: 'likes', label: 'Likes' }
  ] as const;

  let input: HTMLInputElement;
  let query = $state('');
  let submitted = $state('');
  let sort = $state<string>('trending');
  let results = $state<Result<HubRepo[]>>({ state: 'loading' });
  let openRepo = $state('');
  let detail = $state<Result<Details>>({ state: 'idle' });
  let cardOpen = $state(false);
  let auxOpen = $state(false);
  let expandedSummary = $state(false);
  let includeVision = $state(true);
  let selectedVisionKey = $state('');
  let searchRead: AbortController | undefined;
  let detailRead: AbortController | undefined;
  const repoCache = new Map<string, Details>();

  let live = $derived(new Map(($catalog ?? []).flatMap(m => m.variants.map(v => [v.id, v] as const))));
  let liveVision = $derived(new Map($visionSidecars.map(s => [s.id, s] as const)));

  onMount(() => {
    void loadList();
    return () => { searchRead?.abort(); detailRead?.abort(); };
  });

  /** Extract a fallback Vision precision label from a filename when omitted in payload metadata. */
  function inferVisionQuant(aux: AuxiliaryFile): string {
    if (aux.quantization?.trim()) return aux.quantization.trim();
    const match = aux.path.match(/(?:^|[-_./])(BF16|F16|FP16|F32|FP32|Q8_0|Q8_K|Q4_K_M|Q4_0)(?:[-_.]|\.gguf$)/i);
    return match ? match[1].toUpperCase() : 'GGUF';
  }

  /** Build a stable UI key for one Vision auxiliary entry. */
  function visionKey(aux: AuxiliaryFile): string {
    return aux.weight_id?.trim() || aux.path;
  }

  /** Overlay live local transfer and in-use status onto one Vision auxiliary entry. */
  function resolveVisionEntry(aux: AuxiliaryFile) {
    const id = aux.weight_id?.trim() || '';
    const tracked = id ? liveVision.get(id) : undefined;
    const activeTransfer: Transfer =
      tracked?.download ??
      (id && $catalog ? { state: 'not_downloaded' } : (aux.download ?? { state: 'not_downloaded' }));
    const sizeBytes = activeTransfer.state === 'downloaded' ? activeTransfer.size_bytes : aux.size_bytes;
    return {
      key: visionKey(aux),
      id,
      aux,
      quantization: tracked?.quantization || inferVisionQuant(aux),
      sizeBytes,
      download: activeTransfer,
      inUse: Boolean(tracked?.in_use),
      tracked: Boolean(tracked)
    };
  }

  /** Pick the default Vision precision when opening a repository, preferring cached/active sidecars. */
  function initVisionSelection(data: Details) {
    includeVision = true;
    const visionAux = (data.auxiliary_files ?? []).filter(file => file.role === 'vision');
    if (!visionAux.length) {
      selectedVisionKey = '';
      return;
    }
    const resolved = visionAux.map(resolveVisionEntry);
    const active = resolved.find(item =>
      item.download.state === 'downloaded' ||
      item.download.state === 'downloading' ||
      item.download.state === 'queued' ||
      item.download.state === 'paused'
    );
    selectedVisionKey = (active ?? resolved[0]).key;
  }

  /** Load live Hugging Face GGUF repositories for the current query and sort order. */
  async function loadList() {
    searchRead?.abort();
    detailRead?.abort();
    openRepo = '';
    cardOpen = auxOpen = expandedSummary = false;
    includeVision = true;
    selectedVisionKey = '';
    detail = { state: 'idle' };
    submitted = query.trim();
    const controller = searchRead = new AbortController();
    results = { state: 'loading' };
    try {
      const params = new URLSearchParams({ sort });
      if (submitted) params.set('q', submitted);
      const data = await requestJson<{ results: HubRepo[] }>(`/api/weights/search?${params}`, { signal: controller.signal });
      if (controller.signal.aborted) return;
      results = { state: 'ready', data: data?.results ?? [] };
    } catch (err) {
      if (!controller.signal.aborted) results = { state: 'error', message: String(err) };
    }
  }

  /** Clear the search query, reload live browse results, and focus the search field. */
  function clear() {
    query = '';
    void loadList();
    input?.focus();
  }

  /** Switch sort order and immediately refresh the repository table. */
  function changeSort(value: string) {
    if (sort === value) return;
    sort = value;
    void loadList();
  }

  /** Expand or collapse one repository row in place and load its GGUF files on open. */
  function toggle(item: HubRepo) {
    if (openRepo === item.repo) {
      detailRead?.abort();
      openRepo = '';
      cardOpen = auxOpen = expandedSummary = false;
      includeVision = true;
      selectedVisionKey = '';
      detail = { state: 'idle' };
      return;
    }
    openRepo = item.repo;
    cardOpen = auxOpen = expandedSummary = false;
    void loadFiles(item);
  }

  /** Fetch loadable GGUF quantizations, auxiliary sidecars, and model card for one repository. */
  async function loadFiles(item: HubRepo) {
    detailRead?.abort();
    const cacheKey = `${item.repo}::${item.base_repo ?? ''}`;
    const cached = repoCache.get(cacheKey);
    if (cached) {
      initVisionSelection(cached);
      detail = { state: 'ready', data: cached };
      return;
    }
    const controller = detailRead = new AbortController();
    detail = { state: 'loading' };
    const params = new URLSearchParams({ repos: item.repo });
    if (item.base_repo) params.set('base_repo', item.base_repo);
    try {
      const data = await requestJson<Details>(`/api/weights/search/files?${params}`, { signal: controller.signal });
      if (!controller.signal.aborted && data) {
        repoCache.set(cacheKey, data);
        initVisionSelection(data);
        detail = { state: 'ready', data };
      }
    } catch (err) {
      if (!controller.signal.aborted) detail = { state: 'error', message: String(err) };
    }
  }

  /** Overlay live local transfer, active status, and additive Vision memory fit onto a remote precision entry. */
  function precision(v: Details['variants'][number], repo: string, targetVisionBytes: number): Variant {
    const local = live.get(v.weight_id);
    const baseFit = local?.fit ?? v.fit ?? null;
    const adjustedFit = adjustFitForVision(baseFit, targetVisionBytes, $hostMemory);
    return {
      ...v,
      repo: v.repo || repo,
      id: v.weight_id,
      active: local?.active ?? false,
      download: local?.download ?? ($catalog ? { state: 'not_downloaded' } : v.download),
      fit: adjustedFit
    };
  }

  /** Build structured key-value specs for the collapsible model card disclosure. */
  function cardSpecs(card: NonNullable<Details['card']>) {
    const items: { label: string; value: string }[] = [];
    if (card.architecture) items.push({ label: 'Architecture', value: card.architecture });
    if (card.parameters) items.push({ label: 'Parameters', value: card.parameters });
    if (card.context_length != null) items.push({ label: 'Context', value: contextLength(card.context_length) });
    if (card.license) items.push({ label: 'License', value: card.license });
    return items;
  }

  /** Truncate long README summaries on a word boundary until expanded. */
  function preview(summary: string) {
    const chars = Array.from(summary);
    if (expandedSummary || chars.length <= 320) return summary;
    const part = chars.slice(0, 320).join('');
    const end = part.search(/\s+\S*$/u);
    return (end > part.length / 2 ? part.slice(0, end) : part) + '…';
  }
</script>

<section class="hub" aria-label="Hugging Face repositories">
  <form class="toolbar" onsubmit={e => { e.preventDefault(); void loadList(); }}>
    <div class="field">
      <svg width="15" height="15" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" aria-hidden="true">
        <circle cx="7" cy="7" r="4.5" /><line x1="10.5" y1="10.5" x2="14" y2="14" />
      </svg>
      <input
        bind:this={input}
        bind:value={query}
        aria-label="Search Hugging Face"
        placeholder="Search Hugging Face GGUF models..."
        onkeydown={e => { if (e.key === 'Escape' && (query || submitted)) clear(); }}
      />
      {#if query || submitted}
        <button class="clear" type="button" onclick={clear}>Clear</button>
      {/if}
    </div>
    <div class="sort" role="group" aria-label="Sort results">
      {#each SORTS as item (item.id)}
        <button type="button" aria-pressed={sort === item.id} onclick={() => changeSort(item.id)}>
          {item.label}
        </button>
      {/each}
    </div>
  </form>

  {#if results.state === 'loading'}
    <p class="status">Loading repositories...</p>
  {:else if results.state === 'error'}
    <p role="alert">{results.message} <button type="button" onclick={loadList}>Retry</button></p>
  {:else if results.state === 'ready'}
    {#if !results.data.length}
      <p class="status">No GGUF repositories found{submitted ? ` for “${submitted}”` : ''}.</p>
    {:else}
      <div class="feed">
        <div class="thead" aria-hidden="true">
          <span>Repository</span>
          <span>Scale</span>
          <span>Published</span>
          <span>Downloads</span>
          <span></span>
        </div>

        {#each results.data as item (item.repo)}
          {@const isOpen = openRepo === item.repo}
          {@const age = formatAge(item.created_at ?? item.last_modified)}
          {@const scale = repoScale(item)}
          <div class="repo-card" class:open={isOpen}>
            <button
              type="button"
              class="repo-head"
              aria-expanded={isOpen}
              onclick={() => toggle(item)}
            >
              <span class="repo-id">
                <strong>{item.name}</strong>
                <span class="author">
                  {item.author}{item.gated ? ' · Gated' : ''}<span class="mobile-meta">{[scale, compactCount(item.downloads)].filter(Boolean).map(v => ` · ${v}`).join('')}</span>
                </span>
              </span>
              <span class="col scale">{scale}</span>
              <span class="col age" class:fresh={age?.fresh} title={age ? `Published ${age.fullDate}` : undefined}>
                {age?.label ?? ''}
              </span>
              <span class="col downloads">{compactCount(item.downloads)}</span>
              <span class="chev" aria-hidden="true">{isOpen ? '▾' : '▸'}</span>
            </button>

            {#if isOpen}
              <div class="repo-body">
                {#if detail.state === 'loading'}
                  <p class="status">Loading files...</p>
                {:else if detail.state === 'error'}
                  <p role="alert">{detail.message} <button type="button" onclick={() => loadFiles(item)}>Retry</button></p>
                {:else if detail.state === 'ready'}
                  {@const detailRepo = detail.data.repo}
                  {@const card = detail.data.card}
                  {@const auxFiles = detail.data.auxiliary_files ?? []}
                  {@const visionEntries = auxFiles.filter(file => file.role === 'vision').map(resolveVisionEntry)}
                  {@const selectedVision = visionEntries.find(v => v.key === selectedVisionKey) ?? visionEntries[0] ?? null}
                  {@const cachedVisionBytes = visionEntries.find(v => v.download.state === 'downloaded')?.sizeBytes ?? 0}
                  {@const visionState = selectedVision?.download.state ?? 'not_downloaded'}
                  {@const visionLocked = visionState === 'downloaded' || visionState === 'downloading' || visionState === 'queued'}
                  {@const targetVisionBytes = selectedVision ? (visionLocked || includeVision ? selectedVision.sizeBytes : cachedVisionBytes) : 0}
                  {@const visionOption: VisionDownloadOption | null =
                    selectedVision && includeVision && !visionLocked
                      ? {
                          files: selectedVision.aux.files,
                          size_bytes: selectedVision.aux.size_bytes,
                          quantization: selectedVision.quantization
                        }
                      : null}
                  {@const visionProgress =
                    selectedVision &&
                    (selectedVision.download.state === 'downloading' ||
                      selectedVision.download.state === 'paused' ||
                      (selectedVision.download.state === 'queued' && selectedVision.download.downloaded_bytes > 0))
                      ? transferProgress(selectedVision.download, selectedVision.aux.size_bytes)
                      : null}
                  {@const visionPercent = visionProgress ? Math.round(visionProgress.ratio * 100) : 0}
                  {@const visionPendingKey = selectedVision ? (selectedVision.id || selectedVision.key) : ''}
                  {@const visionPending = visionPendingKey ? $pending[visionPendingKey] : undefined}
                  {@const exactDate = formatAge(item.created_at ?? card?.created_at ?? item.last_modified)?.fullDate}
                  {@const license = card?.license ?? item.license}
                  {@const factText = [exactDate && `Published ${exactDate}`, license].filter(Boolean).join(' · ')}
                  <div class="subbar">
                    <span class="facts">{factText}</span>
                    <div class="subbar-links">
                      {#if card}
                        <button type="button" class="link-btn" aria-expanded={cardOpen} onclick={() => { cardOpen = !cardOpen; }}>
                          Model card {cardOpen ? '▴' : '▾'}
                        </button>
                      {/if}
                      {#if auxFiles.length > 0}
                        <button type="button" class="link-btn" aria-expanded={auxOpen} onclick={() => { auxOpen = !auxOpen; }}>
                          Other files ({auxFiles.length}) {auxOpen ? '▴' : '▾'}
                        </button>
                      {/if}
                      <a href={`https://huggingface.co/${item.repo}`} target="_blank" rel="noreferrer">
                        Hugging Face ↗
                      </a>
                    </div>
                  </div>

                  {#if cardOpen && card}
                    {@const specs = cardSpecs(card)}
                    <div class="panel">
                      {#if specs.length}
                        <div class="specs">
                          {#each specs as spec}
                            <div class="spec">
                              <span class="spec-label">{spec.label}</span>
                              <span class="spec-val">{spec.value}</span>
                            </div>
                          {/each}
                        </div>
                      {/if}
                      {#if card.summary}
                        <p class="summary">{preview(card.summary)}</p>
                        {#if Array.from(card.summary).length > 320}
                          <button type="button" class="link-btn" aria-expanded={expandedSummary} onclick={() => { expandedSummary = !expandedSummary; }}>
                            {expandedSummary ? 'Show less' : 'Show full'}
                          </button>
                        {/if}
                      {/if}
                    </div>
                  {/if}

                  {#if selectedVision}
                    <div class="vision-bar" aria-label="Vision sidecar">
                      <div class="vision-row">
                        <div class="vision-left">
                          {#if visionLocked}
                            <span class="vision-title">
                              {#if visionState === 'downloaded'}<i class="live"></i>{/if}
                              <strong>Vision</strong>
                            </span>
                          {:else}
                            <label class="vision-toggle">
                              <input type="checkbox" bind:checked={includeVision} />
                              <span>Include Vision</span>
                            </label>
                          {/if}
                          {#if visionEntries.length > 1}
                            <select
                              class="vision-select"
                              aria-label="Vision precision"
                              value={selectedVision.key}
                              onchange={e => { selectedVisionKey = e.currentTarget.value; }}
                            >
                              {#each visionEntries as opt (opt.key)}
                                <option value={opt.key}>{opt.quantization}</option>
                              {/each}
                            </select>
                          {:else}
                            <span class="vision-meta">{selectedVision.quantization}</span>
                          {/if}
                          <span class="vision-size">{bytes(selectedVision.sizeBytes)}</span>
                        </div>

                        <div class="vision-actions">
                          {#if selectedVision.download.state === 'downloaded'}
                            <span class="vision-ready"><i class="live"></i>Ready</span>
                            {#if selectedVision.id}
                              <button
                                type="button"
                                class="quiet"
                                disabled={Boolean(visionPending) || selectedVision.inUse}
                                title={selectedVision.inUse ? 'Unload active weights to delete Vision' : undefined}
                                onclick={() => actVision('delete', { id: selectedVision.id })}
                              >
                                {visionPending === 'delete' ? 'Deleting...' : 'Delete'}
                              </button>
                            {/if}
                          {:else if selectedVision.download.state === 'downloading' && selectedVision.id}
                            <button
                              type="button"
                              class="quiet"
                              disabled={Boolean(visionPending)}
                              onclick={() => actVision('pause', { id: selectedVision.id })}
                            >
                              {visionPending === 'pause' ? 'Pausing...' : 'Pause'}
                            </button>
                            <button
                              type="button"
                              class="quiet"
                              disabled={Boolean(visionPending)}
                              onclick={() => actVision('cancel', { id: selectedVision.id })}
                            >
                              {visionPending === 'cancel' ? 'Cancelling...' : 'Cancel'}
                            </button>
                          {:else if selectedVision.download.state === 'queued' && selectedVision.id}
                            {#if selectedVision.download.downloaded_bytes > 0}
                              <button
                                type="button"
                                class="quiet"
                                disabled={Boolean(visionPending)}
                                onclick={() => actVision('pause', { id: selectedVision.id })}
                              >
                                {visionPending === 'pause' ? 'Pausing...' : 'Pause'}
                              </button>
                            {:else}
                              <span class="vision-queued">Queued #{selectedVision.download.position}</span>
                            {/if}
                            <button
                              type="button"
                              class="quiet"
                              disabled={Boolean(visionPending)}
                              onclick={() => actVision('cancel', { id: selectedVision.id })}
                            >
                              {visionPending === 'cancel' ? 'Cancelling...' : 'Cancel'}
                            </button>
                          {:else if selectedVision.download.state === 'paused' && selectedVision.id}
                            <button
                              type="button"
                              class="quiet"
                              disabled={Boolean(visionPending)}
                              onclick={() =>
                                selectedVision.tracked
                                  ? actVision('download', { id: selectedVision.id })
                                  : downloadVision(
                                      detailRepo,
                                      item.name,
                                      {
                                        files: selectedVision.aux.files,
                                        size_bytes: selectedVision.aux.size_bytes,
                                        quantization: selectedVision.quantization
                                      },
                                      visionPendingKey
                                    )
                              }
                            >
                              {visionPending === 'download' ? 'Starting...' : 'Resume'}
                            </button>
                            <button
                              type="button"
                              class="quiet"
                              disabled={Boolean(visionPending)}
                              onclick={() => actVision('cancel', { id: selectedVision.id })}
                            >
                              {visionPending === 'cancel' ? 'Cancelling...' : 'Cancel'}
                            </button>
                          {:else}
                            <button
                              type="button"
                              class="quiet"
                              disabled={Boolean(visionPending)}
                              onclick={() =>
                                downloadVision(
                                  detailRepo,
                                  item.name,
                                  {
                                    files: selectedVision.aux.files,
                                    size_bytes: selectedVision.aux.size_bytes,
                                    quantization: selectedVision.quantization
                                  },
                                  visionPendingKey
                                )
                              }
                            >
                              {visionPending === 'download'
                                ? 'Starting...'
                                : selectedVision.download.state === 'failed'
                                  ? 'Retry'
                                  : 'Download'}
                            </button>
                          {/if}
                        </div>
                      </div>

                      {#if visionProgress}
                        <div
                          class="vision-track"
                          role="progressbar"
                          aria-label="Vision download progress"
                          aria-valuemin="0"
                          aria-valuemax="100"
                          aria-valuenow={visionPercent}
                        >
                          <div
                            class="vision-fill"
                            class:paused={selectedVision.download.state === 'paused' || selectedVision.download.state === 'queued'}
                            style:width={`${visionPercent}%`}
                          ></div>
                        </div>
                        <div class="vision-stats">
                          <span>{visionProgress.amount}</span>
                          <span>{visionProgress.status}</span>
                        </div>
                      {:else if selectedVision.download.state === 'failed'}
                        <p role="alert">{selectedVision.download.message}</p>
                      {/if}
                    </div>
                  {/if}

                  {#if detail.data.variants.length}
                    <div class="qgrid">
                      {#each detail.data.variants as variant (variant.weight_id)}
                        <VariantRow
                          mode="hub"
                          row={precision(variant, detail.data.repo, targetVisionBytes)}
                          hubRepo={item}
                          {visionOption}
                        />
                      {/each}
                    </div>
                  {:else}
                    <p class="status">No loadable GGUF weight files found in this repository.</p>
                  {/if}

                  {#if auxOpen && auxFiles.length > 0}
                    <div class="panel aux-list" aria-label="Other files">
                      {#each auxFiles as aux (aux.path)}
                        <div class="aux-row">
                          <span class="aux-path" title={aux.path}>{aux.path}</span>
                          <span class="aux-role">{auxiliaryRoleLabel(aux.role)}</span>
                          <span class="aux-size">{bytes(aux.size_bytes)}</span>
                        </div>
                      {/each}
                    </div>
                  {/if}
                {/if}
              </div>
            {/if}
          </div>
        {/each}
      </div>
    {/if}
  {/if}
</section>

<style>
  .hub { display: flex; flex-direction: column; gap: 14px; }
  .toolbar {
    display: flex;
    align-items: center;
    gap: 10px;
  }
  .field {
    flex: 1;
    min-width: 0;
    height: 40px;
    padding: 0 10px 0 14px;
    gap: 10px;
    display: flex;
    align-items: center;
    background: var(--surface-inset);
    color: var(--muted);
    border-radius: var(--control-radius);
    box-shadow: var(--shadow-inset-md);
  }
  .field:focus-within { box-shadow: var(--shadow-inset-md), inset 0 0 0 1px var(--hairline-focus); }
  input:not([type=checkbox]) {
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
  input:not([type=checkbox]):focus-visible { outline: none; }
  .clear {
    height: 26px;
    padding: 0 9px;
    font-size: var(--text-meta);
    background: transparent;
    color: var(--muted);
    box-shadow: none;
  }
  .clear:hover:enabled { background: var(--elevated); color: var(--text); }

  .sort {
    display: flex;
    align-items: center;
    gap: 4px;
    flex-shrink: 0;
  }
  .sort button {
    height: 32px;
    padding: 0 11px;
    background: transparent;
    color: var(--muted);
    box-shadow: none;
    border-radius: var(--control-radius);
  }
  .sort button:hover:enabled { background: var(--elevated); color: var(--text); }
  .sort button[aria-pressed=true],
  .sort button[aria-pressed=true]:hover:enabled {
    background: var(--surface-inset);
    color: var(--text);
    box-shadow: var(--shadow-inset-sm);
  }

  .status { font-size: var(--text-meta); color: var(--muted); padding: 6px 2px; }

  .feed { display: flex; flex-direction: column; gap: 6px; }
  .thead {
    display: grid;
    grid-template-columns: minmax(0, 1fr) 118px 92px 84px 18px;
    gap: 14px;
    padding: 0 16px 6px;
    font-size: 12px;
    color: var(--muted);
    border-bottom: 1px solid var(--hairline);
  }
  .thead span:nth-child(2),
  .thead span:nth-child(3),
  .thead span:nth-child(4) { text-align: right; }

  .repo-card {
    border-radius: var(--card-radius);
    overflow: hidden;
  }
  .repo-card.open {
    background: var(--surface);
    box-shadow: var(--shadow-raise-lg);
  }
  .repo-head {
    width: 100%;
    height: auto;
    padding: 11px 16px;
    background: transparent;
    box-shadow: none;
    border-radius: var(--card-radius);
    display: grid;
    grid-template-columns: minmax(0, 1fr) 118px 92px 84px 18px;
    align-items: center;
    gap: 14px;
    text-align: left;
    font-weight: 400;
  }
  .repo-card:not(.open) .repo-head:hover { background: var(--elevated); }
  .repo-card.open .repo-head:hover { background: transparent; }
  .repo-id {
    min-width: 0;
    display: flex;
    align-items: baseline;
    gap: 8px;
    overflow: hidden;
  }
  .repo-id strong {
    font-size: var(--text-body);
    font-weight: 600;
    color: var(--text);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .author {
    font-size: var(--text-meta);
    color: var(--muted);
    white-space: nowrap;
    flex-shrink: 0;
  }
  .mobile-meta { display: none; }
  .col {
    text-align: right;
    font-size: var(--text-meta);
    color: var(--muted);
    font-variant-numeric: tabular-nums;
    white-space: nowrap;
  }
  .age.fresh { color: var(--text); }
  .chev {
    color: var(--muted);
    font-size: 12px;
    text-align: right;
  }

  .repo-body {
    padding: 0 16px 16px;
    display: flex;
    flex-direction: column;
    gap: 12px;
  }
  .subbar {
    display: flex;
    align-items: center;
    justify-content: space-between;
    flex-wrap: wrap;
    gap: 8px 14px;
    font-size: var(--text-meta);
    color: var(--muted);
  }
  .subbar-links {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 6px 14px;
  }
  .subbar a, .link-btn {
    color: var(--muted);
    text-decoration: none;
    background: transparent;
    box-shadow: none;
    height: auto;
    padding: 2px 4px;
    font-size: var(--text-meta);
    font-weight: 400;
    border-radius: 5px;
  }
  .subbar a:hover, .link-btn:hover:enabled { color: var(--text); background: transparent; box-shadow: none; }

  .vision-bar {
    background: var(--surface-inset);
    border-radius: var(--control-radius);
    box-shadow: var(--shadow-inset-sm);
    padding: 8px 12px;
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .vision-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    flex-wrap: wrap;
    gap: 8px 12px;
    min-height: 30px;
  }
  .vision-left {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 8px 10px;
    min-width: 0;
  }
  .vision-toggle {
    display: inline-flex;
    align-items: center;
    gap: 8px;
    cursor: pointer;
    font-size: var(--text-meta);
    font-weight: 600;
    color: var(--text);
    user-select: none;
  }
  .vision-toggle input[type=checkbox] {
    width: 15px;
    height: 15px;
    margin: 0;
    accent-color: var(--text);
    cursor: pointer;
  }
  .vision-title {
    display: inline-flex;
    align-items: center;
    gap: 7px;
    font-size: var(--text-meta);
    color: var(--text);
  }
  .vision-title strong { font-weight: 600; }
  .vision-select {
    height: 28px;
    padding: 0 8px;
    border: 0;
    border-radius: 7px;
    background: var(--surface-deep);
    color: var(--text);
    box-shadow: var(--shadow-inset-sm);
    font-size: var(--text-meta);
    font-weight: 600;
    cursor: pointer;
  }
  .vision-meta, .vision-size, .vision-queued {
    font-size: var(--text-meta);
    color: var(--muted);
    font-variant-numeric: tabular-nums;
    white-space: nowrap;
  }
  .vision-actions {
    display: flex;
    align-items: center;
    gap: 6px;
    flex: none;
  }
  .vision-actions button {
    height: 28px;
    padding: 0 11px;
    border-radius: 7px;
  }
  .vision-actions button.quiet {
    background: var(--elevated);
    color: var(--text);
  }
  .vision-actions button.quiet:hover:enabled {
    background: var(--text);
    color: var(--on-primary);
    box-shadow: var(--shadow-primary);
  }
  .vision-actions button:disabled {
    opacity: 0.45;
    cursor: default;
  }
  .vision-ready {
    display: inline-flex;
    align-items: center;
    gap: 7px;
    padding: 0 4px;
    font-size: var(--text-meta);
    font-weight: 600;
    color: var(--text);
    white-space: nowrap;
  }
  .vision-bar i.live {
    width: 6px;
    height: 6px;
    border-radius: var(--round-radius);
    background: var(--live);
    display: inline-block;
    flex-shrink: 0;
  }
  .vision-track {
    width: 100%;
    height: 4px;
    border-radius: 3px;
    background: var(--surface-deep);
    box-shadow: var(--shadow-inset-sm);
    overflow: hidden;
  }
  .vision-fill { height: 100%; background: var(--text); border-radius: 3px; }
  .vision-fill.paused { background: var(--muted); }
  .vision-stats {
    display: flex;
    align-items: center;
    justify-content: space-between;
    flex-wrap: wrap;
    gap: 8px;
    font-size: var(--text-meta);
    color: var(--muted);
    font-variant-numeric: tabular-nums;
  }

  .qgrid {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: 8px;
  }

  .panel {
    background: var(--surface-inset);
    border-radius: var(--control-radius);
    box-shadow: var(--shadow-inset-sm);
    padding: 12px 14px;
    display: flex;
    flex-direction: column;
    gap: 10px;
  }
  .specs {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(110px, 1fr));
    gap: 10px;
  }
  .spec { display: flex; flex-direction: column; gap: 2px; }
  .spec-label { font-size: var(--text-meta); color: var(--muted); }
  .spec-val { font-size: var(--text-meta); font-weight: 600; color: var(--text); font-variant-numeric: tabular-nums; }
  .summary { white-space: pre-line; line-height: 1.55; color: var(--text); font-size: var(--text-meta); }

  .aux-list { padding: 6px 12px; gap: 0; }
  .aux-row {
    display: grid;
    grid-template-columns: minmax(0, 1fr) auto 74px;
    align-items: center;
    gap: 12px;
    padding: 6px 0;
    font-size: var(--text-meta);
    color: var(--muted);
  }
  .aux-path {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .aux-role { white-space: nowrap; }
  .aux-size {
    text-align: right;
    font-variant-numeric: tabular-nums;
    white-space: nowrap;
  }

  @media (pointer: coarse) {
    .sort button,
    .vision-actions button,
    .vision-select {
      min-height: 40px;
    }
    .vision-toggle {
      min-height: 40px;
      padding: 4px 0;
    }
    .vision-toggle input[type=checkbox] {
      width: 20px;
      height: 20px;
    }
    .subbar a, .link-btn {
      min-height: 36px;
      padding: 6px 8px;
      display: inline-flex;
      align-items: center;
    }
  }

  @media (width < 760px) {
    .toolbar { flex-direction: column; align-items: stretch; }
    .field { flex: none; }
    .sort { flex-wrap: wrap; }
    .thead { display: none; }
    .repo-head {
      padding: 10px 12px;
      grid-template-columns: minmax(0, 1fr) auto 14px;
      gap: 4px 10px;
    }
    .repo-id {
      grid-column: 1;
      flex-direction: column;
      gap: 2px;
    }
    .repo-id strong { white-space: normal; overflow-wrap: anywhere; }
    .author { white-space: normal; overflow-wrap: anywhere; }
    .mobile-meta { display: inline; }
    .scale, .downloads { display: none; }
    .age { grid-column: 2; align-self: start; }
    .chev { grid-column: 3; align-self: start; }
    .repo-body { padding: 0 12px 12px; }
    .qgrid { grid-template-columns: 1fr; }
    .aux-row {
      grid-template-columns: minmax(0, 1fr) auto;
      gap: 2px 10px;
    }
    .aux-path {
      grid-column: 1 / -1;
      white-space: normal;
      overflow-wrap: anywhere;
    }
  }
</style>
