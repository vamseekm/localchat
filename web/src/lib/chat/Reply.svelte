<!-- Render an assistant reply with selectable clipped thinking and XSS-free Markdown blocks. -->
<script lang="ts">
  import { onDestroy } from 'svelte';
  import { copyText } from '$lib/shared/clipboard';
  import { parseReply } from './protocol.js';
  import { parseMarkdown, type InlineRun } from './markdown.js';

  type WebSource = { title: string; url: string; snippet?: string };
  type ResearchStatus = { phase: string; detail: string };

  let {
    content,
    live,
    sources = [],
    researchStatus = null
  }: {
    content: string;
    live: boolean;
    sources?: WebSource[];
    researchStatus?: ResearchStatus | null;
  } = $props();
  let parsed = $derived(parseReply(content));
  let blocks = $derived(parseMarkdown(parsed.answer));
  let safeSources = $derived(
    sources.filter(s => /^https?:\/\//i.test(s.url))
  );
  let statusText = $derived.by(() => {
    if (!researchStatus) return '';
    if (researchStatus.phase === 'searching') return `Searching: ${researchStatus.detail}`;
    if (researchStatus.phase === 'reading') return `Reading: ${researchStatus.detail}`;
    return researchStatus.detail;
  });
  let expanded = $state(false);
  let height = $state(0);
  let clipped = $derived(height > 60);
  let copiedKey = $state('');
  let copyTimer: ReturnType<typeof setTimeout> | undefined;

  /** Copy a code fence or full answer and briefly confirm with Copied feedback. */
  async function copy(key: string, value: string) {
    if (!(await copyText(value))) return;
    copiedKey = key;
    clearTimeout(copyTimer);
    copyTimer = setTimeout(() => { copiedKey = ''; }, 1500);
  }

  /** Expand a clipped thinking preview on click without interfering with text selection. */
  function expandPreview() {
    if (!clipped || expanded || window.getSelection()?.toString()) return;
    expanded = true;
  }

  onDestroy(() => clearTimeout(copyTimer));
</script>

{#snippet inline(runs: InlineRun[])}
  {#each runs as run}
    {#if run.type === 'code'}<code>{run.text}</code>
    {:else if run.type === 'strong'}<strong>{run.text}</strong>
    {:else if run.type === 'em'}<em>{run.text}</em>
    {:else if run.type === 'strike'}<del>{run.text}</del>
    {:else if run.type === 'link'}<a href={run.href} target="_blank" rel="noreferrer">{run.text}</a>
    {:else}{run.text}{/if}
  {/each}
{/snippet}

{#snippet copyIcon(copied: boolean)}
  {#if copied}
    <svg width="13" height="13" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      <path d="M3.5 8.5 6.5 11.5 12.5 4.5" />
    </svg>
  {:else}
    <svg width="13" height="13" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      <rect x="5" y="5" width="8.5" height="8.5" rx="1.5" />
      <path d="M3.5 11H3a1.5 1.5 0 0 1-1.5-1.5V3A1.5 1.5 0 0 1 3 1.5h6.5A1.5 1.5 0 0 1 11 3v.5" />
    </svg>
  {/if}
{/snippet}

<div class="reply">
  {#if live && statusText}
    <div class="research-live" role="status">
      <i class="live"></i>
      <span>{statusText}</span>
    </div>
  {/if}

  {#if parsed.thinking || (live && parsed.open)}
    <div class="thought">
      <button
        type="button"
        class="heading"
        aria-expanded={clipped ? expanded : undefined}
        disabled={!clipped}
        onclick={() => { expanded = !expanded; }}
      >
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
      </button>
      {#if parsed.thinking}
        <div
          class="preview"
          class:collapsed={!expanded}
          class:clipped={clipped && !expanded}
          class:streaming={live && parsed.open}
          role="presentation"
          onclick={expandPreview}
        >
          <span bind:clientHeight={height}>{parsed.thinking}</span>
        </div>
      {/if}
    </div>
  {/if}

  <div class="answer">
    {#if blocks.length}
      {#each blocks as block, idx}
        {#if block.type === 'heading'}
          {#if block.level === 1}<h1>{@render inline(block.runs)}</h1>
          {:else if block.level === 2}<h2>{@render inline(block.runs)}</h2>
          {:else}<h3>{@render inline(block.runs)}</h3>{/if}
        {:else if block.type === 'paragraph'}
          <p>{@render inline(block.runs)}</p>
        {:else if block.type === 'code'}
          {@const key = `code-${idx}`}
          <div class="code-block">
            <div class="code-head">
              <span>{block.language || 'code'}</span>
              <button type="button" class="copy-btn" onclick={() => copy(key, block.code)}>
                {@render copyIcon(copiedKey === key)}
                {copiedKey === key ? 'Copied' : 'Copy'}
              </button>
            </div>
            <pre><code>{block.code}</code></pre>
          </div>
        {:else if block.type === 'list'}
          {#if block.ordered}
            <ol>{#each block.items as item}<li>{@render inline(item)}</li>{/each}</ol>
          {:else}
            <ul>{#each block.items as item}<li>{@render inline(item)}</li>{/each}</ul>
          {/if}
        {:else if block.type === 'blockquote'}
          <blockquote>{@render inline(block.runs)}</blockquote>
        {:else if block.type === 'table'}
          <div class="table-wrap">
            <table>
              <thead>
                <tr>{#each block.headers as header}<th>{@render inline(header)}</th>{/each}</tr>
              </thead>
              <tbody>
                {#each block.rows as row}
                  <tr>{#each row as cell}<td>{@render inline(cell)}</td>{/each}</tr>
                {/each}
              </tbody>
            </table>
          </div>
        {:else if block.type === 'rule'}
          <hr />
        {/if}
      {/each}
    {:else if live && !parsed.thinking && !parsed.open && !statusText}
      <p>...</p>
    {/if}
  </div>

  {#if safeSources.length && (!live || parsed.answer)}
    <div class="sources" aria-label="Sources">
      <div class="sources-title">Sources</div>
      <ol class="sources-list">
        {#each safeSources as source, idx}
          <li>
            <a href={source.url} target="_blank" rel="noreferrer">
              <span class="source-idx">{idx + 1}</span>
              <span class="source-name">{source.title || source.url}</span>
            </a>
          </li>
        {/each}
      </ol>
    </div>
  {/if}

  {#if !live && parsed.answer}
    <div class="reply-actions">
      <button type="button" class="copy-btn" aria-label="Copy reply" onclick={() => copy('reply', parsed.answer)}>
        {@render copyIcon(copiedKey === 'reply')}
        {copiedKey === 'reply' ? 'Copied' : 'Copy'}
      </button>
    </div>
  {/if}
</div>

<style>
  .reply { width: 100%; display: flex; flex-direction: column; gap: 10px; }
  .research-live {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    min-height: 24px;
    font-size: var(--text-meta);
    font-weight: 600;
    color: var(--muted);
    max-width: 100%;
  }
  .research-live span {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .sources {
    display: flex;
    flex-direction: column;
    gap: 6px;
    margin-top: 2px;
  }
  .sources-title {
    font-size: var(--text-meta);
    font-weight: 600;
    color: var(--muted);
  }
  .sources-list {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
  }
  .sources-list a {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    max-width: 260px;
    height: 28px;
    padding: 0 10px;
    border-radius: var(--control-radius);
    background: var(--surface);
    color: var(--text);
    font-size: var(--text-meta);
    text-decoration: none;
  }
  .sources-list a:hover { background: var(--elevated); }
  .source-idx { color: var(--muted); font-weight: 600; flex: none; }
  .source-name { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .thought { display: flex; flex-direction: column; gap: 4px; margin-bottom: 2px; font-size: var(--text-meta); color: var(--muted); }
  .heading {
    display: inline-flex;
    align-items: center;
    align-self: flex-start;
    gap: 6px;
    min-height: 24px;
    padding: 0;
    border: 0;
    background: none;
    color: var(--muted);
    font-weight: 600;
  }
  .heading:disabled { cursor: default; }
  .heading:not(:disabled):hover { color: var(--text); }
  i { width: 6px; height: 6px; border-radius: var(--round-radius); background: var(--muted); flex: none; }
  i.live { background: var(--live); }
  .preview {
    position: relative;
    display: flex;
    flex-direction: column;
    justify-content: flex-end;
    overflow: hidden;
    margin-left: 5px;
    padding-left: 14px;
    border-left: 2px solid var(--elevated);
    line-height: 20px;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
  .preview.streaming { border-left-color: var(--selected); }
  .preview.clipped { cursor: pointer; }
  .preview.clipped::before {
    content: '';
    position: absolute;
    top: 0;
    left: 14px;
    right: 0;
    height: 22px;
    background: linear-gradient(to bottom, var(--canvas), transparent);
    pointer-events: none;
  }
  .preview > span { flex: none; }
  .collapsed { max-height: 60px; }

  .answer {
    display: flex;
    flex-direction: column;
    gap: 12px;
    line-height: 1.68;
    overflow-wrap: anywhere;
  }
  .answer p { margin: 0; white-space: pre-wrap; }
  .answer h1, .answer h2, .answer h3 {
    margin: 4px 0 0;
    font-size: var(--text-heading);
    font-weight: 700;
    letter-spacing: -0.015em;
    line-height: 1.35;
  }
  .answer h1 { font-size: var(--text-title); letter-spacing: -0.02em; }
  .answer strong { font-weight: 700; }
  .answer a { color: var(--text); text-decoration: underline; text-underline-offset: 3px; }
  .answer code {
    font-family: var(--font-mono);
    font-size: var(--text-meta);
    background: var(--surface);
    padding: 1px 6px;
    border-radius: 5px;
  }
  .answer ul, .answer ol {
    margin: 0;
    padding-left: 20px;
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .answer blockquote {
    margin: 0;
    padding: 2px 0 2px 14px;
    border-left: 2px solid var(--elevated);
    color: var(--muted);
    white-space: pre-wrap;
  }
  .answer hr {
    width: 100%;
    height: 1px;
    border: 0;
    margin: 4px 0;
    background: var(--hairline);
  }

  .code-block {
    background: var(--surface);
    border-radius: var(--card-radius);
    box-shadow: inset 0 0 0 1px var(--hairline);
    overflow: hidden;
  }
  .code-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    padding: 8px 12px 8px 14px;
    background: var(--surface-deep);
    font-size: var(--text-meta);
    color: var(--muted);
  }
  .code-block pre {
    margin: 0;
    padding: 12px 14px;
    overflow-x: auto;
    font-family: var(--font-mono);
    font-size: var(--text-meta);
    line-height: 1.6;
  }
  .code-block pre code {
    background: none;
    padding: 0;
    border-radius: 0;
    font-size: inherit;
  }

  .table-wrap {
    width: 100%;
    overflow-x: auto;
    background: var(--surface);
    border-radius: var(--card-radius);
  }
  table {
    width: 100%;
    border-collapse: collapse;
    font-size: var(--text-meta);
    overflow-wrap: normal;
  }
  th {
    text-align: left;
    font-weight: 600;
    color: var(--muted);
    background: var(--surface-deep);
    padding: 9px 14px;
    white-space: nowrap;
  }
  td {
    padding: 9px 14px;
    border-top: 1px solid var(--hairline);
  }
  .answer td code {
    background: none;
    padding: 0;
    border-radius: 0;
    white-space: nowrap;
  }

  .reply-actions {
    display: flex;
    align-items: center;
    margin-top: -2px;
  }
  .copy-btn {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    height: 26px;
    padding: 0 9px;
    border: 0;
    border-radius: 6px;
    background: transparent;
    color: var(--muted);
    font-size: var(--text-meta);
    font-weight: 600;
  }
  .copy-btn:hover { background: var(--elevated); color: var(--text); }
</style>
