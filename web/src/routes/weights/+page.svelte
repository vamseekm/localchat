<script lang="ts">
  import {onMount} from 'svelte';
  import Hub from '$lib/weights/Hub.svelte';
  import VariantRow from '$lib/weights/VariantRow.svelte';
  import {actionError, catalog, catalogError, monitorDownloads, refresh} from '$lib/weights/monitor';
  import {rank} from '$lib/weights/format';
  import './weights.css';
  onMount(monitorDownloads);
  let models = $derived([...($catalog ?? [])].sort((a,b) => rank(a)-rank(b)));
</script>

<section class="weights">
  <h1>Weights</h1>
  <Hub />
  {#if $actionError}<p role="alert">{$actionError}</p>{/if}
  <h2>Your weights</h2>
  {#if $catalogError}<p role="alert">{$catalogError} <button onclick={refresh}>Retry</button></p>{/if}
  {#if !$catalog && !$catalogError}<p>Loading...</p>{:else if $catalog && !models.length}<p>No weights available.</p>{/if}
  {#each models as model (model.id)}
    {@const repo = model.variants[0]?.repo.trim()}
    {@const shared = repo && model.variants.every(v => v.repo.trim() === repo)}
    {@const metadata = [model.parameters.trim(),model.license.trim()].filter(Boolean).join(' · ')}
    <article>
      <div class="model"><h3>{model.name}</h3>{#if metadata}<span>{metadata}</span>{/if}</div>
      {#if shared && repo}<p>{repo}</p>{/if}
      {#each model.variants as row (row.id)}<VariantRow {row} showRepo={!shared}/>{/each}
    </article>
  {/each}
</section>
