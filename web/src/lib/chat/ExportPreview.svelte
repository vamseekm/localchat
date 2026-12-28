<!-- Centered rendered-preview export dialog (Markdown, PDF, HTML) with touch-friendly controls. -->
<script lang="ts">
  import { onDestroy, tick } from 'svelte';
  import { HttpError } from '$lib/shared/api.js';
  import { formatAttachmentMeta, type AttachmentSummary } from './attachments.js';
  import {
    copyExport,
    downloadExport,
    exportConversation,
    formatUtcTimestamp,
    printHtmlDocument,
    type ExportPayload,
    type ExportTab
  } from './export.js';
  import { parseMarkdown, type InlineRun } from './markdown.js';
  import { highlightCode } from './highlight.js';
  import { mountMath } from './math.js';
  import {
    formatMcpArguments,
    parseReplySegments,
    type McpCallRecord
  } from './protocol.js';
  import type { PythonRunRecord } from './sandbox.js';

  type WebSource = { title: string; url: string; snippet?: string };
  type ExportMessage = {
    id?: number;
    role: 'user' | 'assistant';
    content: string;
    weights_name?: string | null;
    sources?: WebSource[];
    attachments?: AttachmentSummary[];
  };
  type LoadState =
    | { status: 'loading' }
    | { status: 'ready'; payload: ExportPayload }
    | { status: 'error'; message: string };

  const TABS: readonly { key: ExportTab; label: string }[] = [
    { key: 'markdown', label: 'Markdown' },
    { key: 'pdf', label: 'PDF' },
    { key: 'html', label: 'HTML' }
  ];

  let {
    open,
    conversationId,
    title,
    updatedAt,
    messages,
    onClose
  }: {
    open: boolean;
    conversationId: string;
    title: string;
    updatedAt: number;
    messages: ExportMessage[];
    onClose: () => void;
  } = $props();

  let activeTab = $state<ExportTab>('markdown');
  let loadState = $state<LoadState>({ status: 'loading' });
  let feedback = $state<'' | 'copied' | 'downloaded'>('');
  let closeButton = $state<HTMLButtonElement>();
  let tabButtons = $state<(HTMLButtonElement | undefined)[]>([]);

  let cache: Partial<Record<ExportTab, ExportPayload>> = {};
  let activeController: AbortController | undefined;
  let fetchGen = 0;
  let feedbackTimer: ReturnType<typeof setTimeout> | undefined;
  let printCleanup: (() => void) | undefined;
  let wasOpen = false;
  let loadedConversationId = '';

  let normalizedTitle = $derived(title.trim().replace(/\s+/g, ' ') || 'New chat');
  let updatedLabel = $derived(formatUtcTimestamp(updatedAt));
  let activePayload = $derived(loadState.status === 'ready' ? loadState.payload : null);
  let displayFilename = $derived.by(() => {
    if (activePayload) return activePayload.filename;
    if (activeTab === 'markdown') return 'conversation.md';
    if (activeTab === 'pdf') return 'conversation.pdf';
    return 'conversation.html';
  });

  /** Abort any active export fetch and invalidate pending async callbacks. */
  function cancelActiveFetch() {
    fetchGen += 1;
    activeController?.abort();
    activeController = undefined;
  }

  /** Clear transient button feedback and any active hidden print iframe. */
  function resetTransientUi() {
    clearTimeout(feedbackTimer);
    feedbackTimer = undefined;
    feedback = '';
    printCleanup?.();
    printCleanup = undefined;
  }

  /** Load or reuse the backend export artifact for `tab`. */
  async function loadTab(tab: ExportTab, force = false) {
    cancelActiveFetch();
    clearTimeout(feedbackTimer);
    feedback = '';

    if (!force && cache[tab]) {
      loadState = { status: 'ready', payload: cache[tab]! };
      return;
    }

    const controller = new AbortController();
    activeController = controller;
    const gen = ++fetchGen;
    loadState = { status: 'loading' };

    try {
      const payload = await exportConversation(conversationId, tab, { signal: controller.signal });
      if (gen !== fetchGen || controller.signal.aborted) return;
      activeController = undefined;
      cache[tab] = payload;
      loadState = { status: 'ready', payload };
    } catch (err) {
      if (gen !== fetchGen || controller.signal.aborted) return;
      activeController = undefined;
      loadState = {
        status: 'error',
        message: err instanceof HttpError ? err.message : String(err)
      };
    }
  }

  /** Switch the active format tab, aborting any previous tab's fetch. */
  function selectTab(tab: ExportTab) {
    if (activeTab === tab && loadState.status !== 'error') return;
    activeTab = tab;
    void loadTab(tab);
  }

  /** Handle Left/Right/Home/End keyboard navigation inside the format tablist. */
  function handleTabKeydown(event: KeyboardEvent, index: number) {
    let nextIndex = -1;
    if (event.key === 'ArrowRight') nextIndex = (index + 1) % TABS.length;
    else if (event.key === 'ArrowLeft') nextIndex = (index - 1 + TABS.length) % TABS.length;
    else if (event.key === 'Home') nextIndex = 0;
    else if (event.key === 'End') nextIndex = TABS.length - 1;
    if (nextIndex < 0) return;
    event.preventDefault();
    selectTab(TABS[nextIndex].key);
    tabButtons[nextIndex]?.focus();
  }

  /** Show brief 1500ms check feedback after copying or downloading. */
  function flashFeedback(kind: 'copied' | 'downloaded') {
    feedback = kind;
    clearTimeout(feedbackTimer);
    feedbackTimer = setTimeout(() => {
      feedback = '';
    }, 1500);
  }

  /** Copy the active Markdown or standalone HTML export to the clipboard. */
  async function handleCopy() {
    if (!activePayload || activeTab === 'pdf') return;
    const ok = await copyExport(activePayload.text, activeTab);
    if (ok) flashFeedback('copied');
  }

  /** Download the active Markdown or standalone HTML export file. */
  function handleDownload() {
    if (!activePayload || activeTab === 'pdf') return;
    downloadExport(activePayload.text, activePayload.filename, activePayload.contentType);
    flashFeedback('downloaded');
  }

  /** Print the backend print-ready HTML via an isolated hidden iframe for native Save as PDF. */
  function handleSavePdf() {
    if (!activePayload || activeTab !== 'pdf') return;
    printCleanup?.();
    printCleanup = printHtmlDocument(activePayload.text, activePayload.slug);
  }

  /** Format Python run disclosure summary matching the backend Markdown export. */
  function pythonSummaryLabel(status: PythonRunRecord['status']): string {
    if (status === 'failed') return 'Python run (failed)';
    if (status === 'timed_out') return 'Python run (timed out)';
    if (status === 'limit_exceeded') return 'Python run (limit exceeded)';
    return 'Python run';
  }

  /** Split a Python run into combined stdout+result output, separate stderr, and fallback note. */
  function splitPythonOutput(record: PythonRunRecord): {
    output: string;
    error: string;
    fallback: string;
  } {
    const stdout = record.stdout.trimEnd();
    const stderr = record.stderr.trimEnd();
    const result = record.result?.trim() ?? '';
    const outParts: string[] = [];
    if (stdout) outParts.push(stdout);
    if (record.status === 'completed' && result && result !== stdout.trim()) {
      outParts.push(result);
    }
    const output = outParts.join('\n');
    let fallback = '';
    if (!output && !stderr && !record.truncated) {
      if (record.status === 'failed') fallback = 'Execution failed.';
      else if (record.status === 'timed_out') fallback = 'Execution timed out.';
      else if (record.status === 'limit_exceeded') fallback = 'Execution resource limit exceeded.';
      else fallback = 'No output.';
    }
    return { output, error: stderr, fallback };
  }

  /** Format MCP call disclosure summary matching the backend Markdown export. */
  function mcpSummaryLabel(record: McpCallRecord): string {
    const suffix =
      record.status === 'failed'
        ? ' (failed)'
        : record.status === 'timed_out'
          ? ' (timed out)'
          : '';
    return `MCP: ${record.server_name} · ${record.tool_name}${suffix}`;
  }

  /** Keep only explicit http(s) source links. */
  function safeSources(sources?: WebSource[]): WebSource[] {
    return (sources ?? []).filter(src => /^https?:\/\//i.test(src.url.trim()));
  }

  $effect(() => {
    if (open && conversationId) {
      const reopened = !wasOpen || loadedConversationId !== conversationId;
      wasOpen = true;
      loadedConversationId = conversationId;
      if (reopened) {
        cache = {};
        activeTab = 'markdown';
        resetTransientUi();
        void loadTab('markdown', true);
        void tick().then(() => {
          if (open) tabButtons[0]?.focus();
        });
      }
    } else if (wasOpen) {
      wasOpen = false;
      loadedConversationId = '';
      cache = {};
      cancelActiveFetch();
      resetTransientUi();
    }
  });

  onDestroy(() => {
    cancelActiveFetch();
    resetTransientUi();
  });
</script>

{#snippet inline(runs: InlineRun[])}
  {#each runs as run}
    {#if run.type === 'code'}<code>{run.text}</code>
    {:else if run.type === 'math'}<span class={run.display ? 'math-block' : 'math-inline'} use:mountMath={{ tex: run.tex, display: run.display }}></span>
    {:else if run.type === 'strong'}<strong>{run.text}</strong>
    {:else if run.type === 'em'}<em>{run.text}</em>
    {:else if run.type === 'strike'}<del>{run.text}</del>
    {:else if run.type === 'link'}<a href={run.href} target="_blank" rel="noreferrer noopener">{run.text}</a>
    {:else}{run.text}{/if}
  {/each}
{/snippet}

{#snippet highlightedCode(code: string, language: string)}
  {#each highlightCode(code, language) as span}{#if span.kind}<span class={`tok-${span.kind}`}>{span.text}</span>{:else}{span.text}{/if}{/each}
{/snippet}

{#snippet checkIcon()}
  <svg width="13" height="13" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
    <path d="M3.5 8.5 6.5 11.5 12.5 4.5" />
  </svg>
{/snippet}

{#if open}
  <div
    class="export-backdrop"
    role="presentation"
    onclick={e => { if (e.target === e.currentTarget) onClose(); }}
  >
    <div
      class="export-dialog"
      role="dialog"
      aria-modal="true"
      aria-label="Export conversation"
      tabindex="-1"
      onkeydown={e => {
        if (e.key === 'Escape') {
          e.preventDefault();
          e.stopPropagation();
          onClose();
        }
      }}
    >
      <div class="dialog-head">
        <div class="tabs" role="tablist" aria-label="Export format">
          {#each TABS as tab, idx (tab.key)}
            <button
              type="button"
              role="tab"
              class="tab-btn"
              class:active={activeTab === tab.key}
              aria-selected={activeTab === tab.key}
              tabindex={activeTab === tab.key ? 0 : -1}
              bind:this={tabButtons[idx]}
              onclick={() => selectTab(tab.key)}
              onkeydown={e => handleTabKeydown(e, idx)}
            >
              {tab.label}
            </button>
          {/each}
        </div>
        <button
          type="button"
          class="close-btn"
          aria-label="Close export preview"
          bind:this={closeButton}
          onclick={onClose}
        >
          <svg width="14" height="14" viewBox="0 0 14 14" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" aria-hidden="true">
            <path d="M3 3l8 8M11 3 3 11" />
          </svg>
        </button>
      </div>

      <div class="dialog-body" role="tabpanel" aria-label={`${activeTab.toUpperCase()} preview`}>
        {#if loadState.status === 'loading'}
          <div class="stage-status" role="status">Loading...</div>
        {:else if loadState.status === 'error'}
          <div class="stage-error-wrap">
            <div class="stage-error" role="alert">
              <span>{loadState.message}</span>
              <button type="button" class="secondary-btn" onclick={() => void loadTab(activeTab, true)}>
                Retry
              </button>
            </div>
          </div>
        {:else if activeTab === 'markdown'}
          <div class="md-preview" data-testid="markdown-rendered-preview">
            <article class="md-doc">
              <header class="md-doc-head">
                <h1>{normalizedTitle}</h1>
                <p class="md-meta">Updated: {updatedLabel}</p>
              </header>

              {#each messages as message}
                <section class="md-turn">
                  {#if message.role === 'user'}
                    <h2 class="md-role">User</h2>
                    {#if message.attachments?.length}
                      <p class="md-attachments">
                        <strong>Attachments:</strong>
                        {message.attachments.map(att => `${att.filename} (${formatAttachmentMeta(att)})`).join(', ')}
                      </p>
                    {/if}
                    {#if message.content.trim()}
                      <p class="md-user-body">{message.content.trimEnd()}</p>
                    {/if}
                  {:else}
                    {@const weightsLabel = message.weights_name?.trim().replace(/\s+/g, ' ') || ''}
                    {@const parsed = parseReplySegments(message.content)}
                    {@const sources = safeSources(message.sources)}
                    <h2 class="md-role">{weightsLabel ? `Assistant (${weightsLabel})` : 'Assistant'}</h2>

                    {#each parsed.segments as segment}
                      {#if segment.type === 'thinking'}
                        {#if segment.text}
                          <details class="md-disclosure">
                            <summary>Thinking</summary>
                            <p class="md-thought">{segment.text}</p>
                          </details>
                        {/if}
                      {:else if segment.type === 'python'}
                        {@const pyOut = splitPythonOutput(segment.record)}
                        <details class="md-disclosure">
                          <summary>{pythonSummaryLabel(segment.record.status)}</summary>
                          <div class="md-disclosure-body">
                            <div class="md-code-block">
                              <div class="md-code-head">python</div>
                              <pre><code>{@render highlightedCode(segment.record.code.trimEnd(), 'python')}</code></pre>
                            </div>
                            {#if pyOut.output}
                              <div class="md-code-block">
                                <div class="md-code-head">Output</div>
                                <pre><code>{pyOut.output}</code></pre>
                              </div>
                            {/if}
                            {#if pyOut.error}
                              <div class="md-code-block">
                                <div class="md-code-head">Error</div>
                                <pre><code>{pyOut.error}</code></pre>
                              </div>
                            {/if}
                            {#if segment.record.truncated}
                              <p class="md-note">Output truncated.</p>
                            {/if}
                            {#if pyOut.fallback}
                              <p class="md-note">{pyOut.fallback}</p>
                            {/if}
                          </div>
                        </details>
                      {:else if segment.type === 'mcp'}
                        {@const mcpOut = segment.record.output.trimEnd()}
                        <details class="md-disclosure">
                          <summary>{mcpSummaryLabel(segment.record)}</summary>
                          <div class="md-disclosure-body">
                            <div class="md-code-block">
                              <div class="md-code-head">Arguments</div>
                              <pre><code>{formatMcpArguments(segment.record.arguments_json)}</code></pre>
                            </div>
                            {#if mcpOut}
                              <div class="md-code-block">
                                <div class="md-code-head">{segment.record.status === 'completed' ? 'Output' : 'Error'}</div>
                                <pre><code>{mcpOut}</code></pre>
                              </div>
                            {/if}
                            {#if segment.record.truncated}
                              <p class="md-note">Output truncated.</p>
                            {:else if !mcpOut}
                              <p class="md-note">
                                {segment.record.status === 'timed_out'
                                  ? 'Tool call timed out.'
                                  : segment.record.status === 'failed'
                                    ? 'Tool call failed.'
                                    : 'No output.'}
                              </p>
                            {/if}
                          </div>
                        </details>
                      {:else}
                        {@const blocks = parseMarkdown(segment.text)}
                        {#if blocks.length}
                          <div class="md-answer">
                            {#each blocks as block}
                              {#if block.type === 'heading'}
                                {#if block.level === 1}<h3>{@render inline(block.runs)}</h3>
                                {:else if block.level === 2}<h4>{@render inline(block.runs)}</h4>
                                {:else}<h5>{@render inline(block.runs)}</h5>{/if}
                              {:else if block.type === 'paragraph'}
                                <p>{@render inline(block.runs)}</p>
                              {:else if block.type === 'math'}
                                <div class="math-block" use:mountMath={{ tex: block.tex, display: true }}></div>
                              {:else if block.type === 'code'}
                                <div class="md-code-block">
                                  <div class="md-code-head">{block.language || 'code'}</div>
                                  <pre><code>{@render highlightedCode(block.code, block.language)}</code></pre>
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
                                <div class="md-table-wrap">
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
                          </div>
                        {/if}
                      {/if}
                    {/each}

                    {#if sources.length}
                      <div class="md-sources">
                        <h3>Sources</h3>
                        <ol>
                        {#each sources as source}
                          {@const cleanUrl = source.url.trim()}
                          <li>
                            <a href={cleanUrl} target="_blank" rel="noreferrer noopener">
                              {source.title.trim() || cleanUrl}
                            </a>
                          </li>
                        {/each}
                        </ol>
                      </div>
                    {/if}
                  {/if}
                </section>
              {/each}
            </article>
          </div>
        {:else if activeTab === 'pdf'}
          <div class="frame-wrap pdf-wrap">
            <iframe
              class="preview-frame pdf-frame"
              title="PDF export preview"
              sandbox=""
              srcdoc={loadState.payload.text}
            ></iframe>
          </div>
        {:else}
          <div class="frame-wrap">
            <iframe
              class="preview-frame"
              title="HTML export preview"
              sandbox=""
              srcdoc={loadState.payload.text}
            ></iframe>
          </div>
        {/if}
      </div>

      <div class="dialog-footer">
        <span class="filename" title={displayFilename}>{displayFilename}</span>
        <div class="footer-actions">
          {#if activeTab === 'pdf'}
            <button
              type="button"
              class="primary-btn"
              disabled={!activePayload}
              onclick={handleSavePdf}
            >
              Save as PDF
            </button>
          {:else}
            <button
              type="button"
              class="secondary-btn"
              disabled={!activePayload}
              onclick={() => void handleCopy()}
            >
              {#if feedback === 'copied'}
                {@render checkIcon()}
                Copied
              {:else}
                Copy
              {/if}
            </button>
            <button
              type="button"
              class="primary-btn"
              disabled={!activePayload}
              onclick={handleDownload}
            >
              {#if feedback === 'downloaded'}
                {@render checkIcon()}
                Downloaded
              {:else}
                Download
              {/if}
            </button>
          {/if}
        </div>
      </div>
    </div>
  </div>
{/if}

<style>
  .export-backdrop {
    position: fixed;
    inset: 0;
    z-index: 40;
    background: rgba(0, 0, 0, 0.72);
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 20px;
  }
  .export-dialog {
    width: min(700px, calc(100vw - 32px));
    height: min(82vh, 720px);
    background: var(--surface);
    border: 1px solid var(--hairline-focus);
    border-radius: 12px;
    box-shadow: 0 24px 64px rgba(0, 0, 0, 0.65);
    display: flex;
    flex-direction: column;
    overflow: hidden;
  }
  .dialog-head {
    flex: none;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    padding: 10px 12px;
    border-bottom: 1px solid var(--hairline);
  }
  .tabs {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    min-width: 0;
  }
  .tab-btn {
    min-height: 36px;
    padding: 0 14px;
    border: 0;
    border-radius: var(--control-radius);
    background: transparent;
    color: var(--muted);
    font-size: var(--text-meta);
    font-weight: 600;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    white-space: nowrap;
  }
  .tab-btn:hover {
    background: var(--elevated);
    color: var(--text);
  }
  .tab-btn.active,
  .tab-btn.active:hover {
    background: var(--surface-inset);
    color: var(--text);
    box-shadow: var(--shadow-inset-sm);
  }
  .close-btn {
    min-width: 36px;
    min-height: 36px;
    padding: 0;
    border: 0;
    border-radius: var(--control-radius);
    background: transparent;
    color: var(--muted);
    display: inline-flex;
    align-items: center;
    justify-content: center;
    flex: none;
  }
  .close-btn:hover {
    background: var(--elevated);
    color: var(--text);
  }

  .dialog-body {
    flex: 1;
    min-height: 0;
    display: flex;
    flex-direction: column;
    overflow: hidden;
    background: var(--surface-inset);
  }
  .stage-status {
    flex: 1;
    display: flex;
    align-items: center;
    justify-content: center;
    color: var(--muted);
    font-size: var(--text-meta);
  }
  .stage-error-wrap {
    padding: 20px;
  }
  .stage-error {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    padding: 12px 14px;
    border-radius: var(--card-radius);
    background: var(--surface);
    box-shadow: var(--shadow-raise-md);
    font-size: var(--text-meta);
    color: var(--text);
  }

  .md-preview {
    flex: 1;
    min-height: 0;
    overflow: auto;
    padding: 22px 24px;
  }
  .md-doc {
    display: flex;
    flex-direction: column;
    gap: 0;
    color: var(--text);
    font-size: var(--text-body);
    line-height: 1.65;
    overflow-wrap: anywhere;
  }
  .md-doc-head {
    padding-bottom: 16px;
    border-bottom: 1px solid var(--hairline);
  }
  .md-doc-head h1 {
    margin: 0 0 4px;
    font-size: var(--text-title);
    font-weight: 700;
    letter-spacing: -0.02em;
    line-height: 1.3;
  }
  .md-meta {
    margin: 0;
    font-size: var(--text-meta);
    color: var(--muted);
  }
  .md-turn {
    padding: 18px 0;
    border-bottom: 1px solid var(--hairline);
    display: flex;
    flex-direction: column;
    gap: 10px;
  }
  .md-turn:last-child {
    border-bottom: 0;
    padding-bottom: 4px;
  }
  .md-role {
    margin: 0;
    font-size: var(--text-meta);
    font-weight: 700;
    color: var(--muted);
  }
  .md-attachments {
    margin: 0;
    font-size: var(--text-meta);
    color: var(--muted);
  }
  .md-user-body {
    margin: 0;
    white-space: pre-wrap;
  }
  .md-disclosure {
    border-radius: var(--control-radius);
    background: var(--surface);
    box-shadow: var(--shadow-raise-md);
    padding: 9px 12px;
  }
  .md-disclosure summary {
    cursor: pointer;
    font-size: var(--text-meta);
    font-weight: 600;
    color: var(--muted);
  }
  .md-disclosure summary:hover {
    color: var(--text);
  }
  .md-thought {
    margin: 8px 0 0;
    padding-left: 12px;
    border-left: 2px solid var(--elevated);
    color: var(--muted);
    font-size: var(--text-meta);
    line-height: 1.55;
    white-space: pre-wrap;
  }
  .md-disclosure-body {
    margin-top: 10px;
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .md-answer {
    display: flex;
    flex-direction: column;
    gap: 10px;
  }
  .md-answer p {
    margin: 0;
    white-space: pre-wrap;
  }
  .md-answer h3,
  .md-answer h4,
  .md-answer h5 {
    margin: 4px 0 0;
    font-size: var(--text-heading);
    font-weight: 700;
    line-height: 1.35;
  }
  .md-answer h4,
  .md-answer h5 {
    font-size: var(--text-body);
  }
  .md-answer a {
    color: var(--text);
    text-decoration: underline;
    text-underline-offset: 2px;
  }
  .md-answer code {
    font-family: var(--font-mono);
    font-size: var(--text-meta);
    background: var(--surface);
    padding: 1px 5px;
    border-radius: 5px;
  }
  .md-answer ul,
  .md-answer ol {
    margin: 0;
    padding-left: 20px;
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .md-answer blockquote {
    margin: 0;
    padding: 2px 0 2px 12px;
    border-left: 2px solid var(--elevated);
    color: var(--muted);
    white-space: pre-wrap;
  }
  .md-answer hr {
    width: 100%;
    height: 1px;
    border: 0;
    background: var(--hairline);
    margin: 4px 0;
  }
  .md-code-block {
    border-radius: var(--control-radius);
    background: var(--surface-deep);
    overflow: hidden;
  }
  .md-code-head {
    padding: 6px 12px;
    border-bottom: 1px solid var(--hairline);
    font-size: var(--text-meta);
    font-weight: 600;
    color: var(--muted);
  }
  .md-code-block pre {
    margin: 0;
    padding: 10px 12px;
    overflow-x: auto;
    font-family: var(--font-mono);
    font-size: var(--text-meta);
    line-height: 1.55;
  }
  .md-code-block pre code {
    background: none;
    padding: 0;
    border-radius: 0;
    font-size: inherit;
  }
  .tok-comment { color: var(--syn-comment); }
  .tok-keyword { color: var(--syn-keyword); }
  .tok-string { color: var(--syn-string); }
  .tok-literal { color: var(--syn-literal); }
  .tok-fn { color: var(--syn-fn); font-weight: 600; }
  .tok-punct { color: var(--syn-punct); }
  .math-inline {
    white-space: normal;
    overflow-wrap: normal;
  }
  .math-inline :global(.katex) { font-size: 1.05em; }
  .math-block {
    display: block;
    width: 100%;
    max-width: 100%;
    overflow-x: auto;
    overflow-y: hidden;
    white-space: normal;
    overflow-wrap: normal;
    padding: 6px 2px;
  }
  .math-block :global(.katex-display) { margin: 0; }
  .math-block :global(.katex) { font-size: 1.08em; }
  .md-note {
    margin: 0;
    font-size: var(--text-meta);
    font-style: italic;
    color: var(--muted);
  }
  .md-table-wrap {
    width: 100%;
    overflow-x: auto;
    border-radius: var(--control-radius);
    background: var(--surface);
  }
  .md-table-wrap table {
    width: 100%;
    border-collapse: collapse;
    font-size: var(--text-meta);
  }
  .md-table-wrap th {
    text-align: left;
    font-weight: 600;
    color: var(--muted);
    background: var(--surface-deep);
    padding: 8px 12px;
  }
  .md-table-wrap td {
    padding: 8px 12px;
    border-top: 1px solid var(--hairline);
  }
  .md-sources {
    padding-top: 8px;
    border-top: 1px solid var(--hairline);
  }
  .md-sources h3 {
    margin: 0 0 6px;
    font-size: var(--text-meta);
    font-weight: 700;
    color: var(--muted);
  }
  .md-sources ol {
    margin: 0;
    padding-left: 20px;
    display: flex;
    flex-direction: column;
    gap: 4px;
    font-size: var(--text-meta);
  }
  .md-sources a {
    color: var(--text);
    text-decoration: underline;
    text-underline-offset: 2px;
  }

  .frame-wrap {
    flex: 1;
    min-height: 0;
    display: flex;
  }
  .pdf-wrap {
    padding: 14px;
  }
  .preview-frame {
    width: 100%;
    height: 100%;
    border: 0;
    background: var(--canvas);
  }
  .pdf-frame {
    border-radius: 6px;
    background: #ffffff;
    box-shadow: 0 2px 14px rgba(0, 0, 0, 0.4);
  }

  .dialog-footer {
    flex: none;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    padding: 10px 14px;
    border-top: 1px solid var(--hairline);
    background: var(--surface);
  }
  .filename {
    min-width: 0;
    flex: 1;
    font-size: var(--text-meta);
    color: var(--muted);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .footer-actions {
    display: flex;
    align-items: center;
    gap: 8px;
    flex: none;
  }
  .secondary-btn,
  .primary-btn {
    min-height: 36px;
    padding: 0 14px;
    border: 0;
    border-radius: var(--control-radius);
    font-size: var(--text-meta);
    font-weight: 600;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    gap: 6px;
    white-space: nowrap;
  }
  .secondary-btn {
    background: var(--elevated);
    color: var(--text);
    box-shadow: var(--shadow-raise-md);
  }
  .secondary-btn:hover:enabled {
    background: var(--selected);
  }
  .secondary-btn:disabled {
    opacity: 0.45;
    cursor: default;
  }
  .primary-btn {
    background: var(--text);
    color: var(--on-primary);
    font-weight: 700;
    box-shadow: var(--shadow-primary);
  }
  .primary-btn:hover:enabled {
    background: #ffffff;
  }
  .primary-btn:disabled {
    background: var(--elevated);
    color: var(--muted);
    box-shadow: none;
    opacity: 0.65;
    cursor: default;
  }

  @media (width < 760px) {
    .export-backdrop {
      padding: 0;
    }
    .export-dialog {
      width: 100%;
      height: 100dvh;
      max-height: 100dvh;
      border: 0;
      border-radius: 0;
      box-shadow: none;
    }
    .md-preview {
      padding: 16px 16px;
    }
    .pdf-wrap {
      padding: 10px;
    }
  }
</style>
