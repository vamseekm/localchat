<!-- Weights pairs a compact local weights strip with an inline expandable Hugging Face table. -->
<script lang="ts">
  import { onMount } from 'svelte';
  import Hub from '$lib/weights/Hub.svelte';
  import VariantRow from '$lib/weights/VariantRow.svelte';
  import { actionError, catalog, catalogError, hostMemory, monitorDownloads, refresh } from '$lib/weights/monitor';
  import { formatHostMemory, variantRank } from '$lib/weights/format';
  import type { Model, Variant } from '$lib/weights/types';
  import './weights.css';

  onMount(monitorDownloads);

  type LocalRow = { model: Model; row: Variant };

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
  let hostLabel = $derived(formatHostMemory($hostMemory));
  let showFitColumn = $derived(Boolean($hostMemory) || localRows.some(item => Boolean(item.row.fit)));
</script>

<section class="weights">
  <div class="weights-head">
    <h1>Weights</h1>
    {#if hostLabel}<span class="host-mem">{hostLabel}</span>{/if}
  </div>
  {#if $actionError}<p role="alert">{$actionError}</p>{/if}
  {#if $catalogError}
    <p role="alert">{$catalogError} <button type="button" onclick={refresh}>Retry</button></p>
  {:else if localRows.length}
    <div class="local-box" aria-label="Installed weights">
      {#each localRows as item (item.row.id)}
        <VariantRow mode="local" modelName={item.model.name} row={item.row} showFit={showFitColumn} />
      {/each}
    </div>
  {/if}
  <Hub />
</section>
