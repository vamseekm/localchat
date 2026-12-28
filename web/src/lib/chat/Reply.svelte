<!-- Render an assistant reply with selectable thinking, collapsible Python and MCP calls, and XSS-free Markdown blocks. -->
<script lang="ts">
  import { onDestroy } from 'svelte';
  import { copyText } from '$lib/shared/clipboard';
  import { formatTokens } from '$lib/settings/editor.js';
  import {
    formatMcpArguments,
    formatMcpPreview,
    parseReplySegments,
    type ToolActivityStatus
  } from './protocol.js';
  import { parseMarkdown, type InlineRun } from './markdown.js';
  import { highlightCode } from './highlight.js';
  import { mountMath } from './math.js';
  import {
    formatRunOutput,
    formatRunPreview,
    isRunnablePython,
    runPython
  } from './sandbox.js';

  type CodeRunState =
    | { status: 'running' }
    | { status: 'done'; text: string; isError: boolean };

  type WebSource = { title: string; url: string; snippet?: string };
  type ResearchStatus = { phase: string; detail: string };

  let {
    content,
    live,
    sources = [],
    researchStatus = null,
    toolStatus = null,
    conversationId = '',
    canRegenerate = false,
    regenerateDisabled = false,
    onRegenerate,
    canFork = false,
    forkDisabled = false,
    onFork,
    hitOutputLimit = false,
    outputTokens = 0
  }: {
    content: string;
    live: boolean;
    sources?: WebSource[];
    researchStatus?: ResearchStatus | null;
    toolStatus?: ToolActivityStatus | null;
    conversationId?: string;
    canRegenerate?: boolean;
    regenerateDisabled?: boolean;
    onRegenerate?: () => void;
    canFork?: boolean;
    forkDisabled?: boolean;
    onFork?: () => void;
    hitOutputLimit?: boolean;
    outputTokens?: number;
  } = $props();
  let parsed = $derived(parseReplySegments(content));
  let safeSources = $derived(
    sources.filter(s => /^https?:\/\//i.test(s.url))
  );
  let statusText = $derived.by(() => {
    if (toolStatus) return `Running ${toolStatus.server_name} · ${toolStatus.tool_name}...`;
    if (!researchStatus) return '';
    if (researchStatus.phase === 'searching') return `Searching: ${researchStatus.detail}`;
    if (researchStatus.phase === 'reading') return `Reading: ${researchStatus.detail}`;
    return researchStatus.detail;
  });
  let expandedThoughts = $state<Record<number, boolean>>({});
  let thoughtHeights = $state<Record<number, number>>({});
  let expandedAutos = $state<Record<number, boolean>>({});
  let runStates = $state<Record<string, CodeRunState>>({});
  let copiedKey = $state('');
  let copyTimer: ReturnType<typeof setTimeout> | undefined;
  const runControllers = new Map<string, AbortController>();
  const runGenerations = new Map<string, number>();

  /** Copy a code fence, automatic run script, or full answer with transient Copied feedback. */
  async function copy(key: string, value: string) {
    if (!(await copyText(value))) return;
    copiedKey = key;
    clearTimeout(copyTimer);
    copyTimer = setTimeout(() => { copiedKey = ''; }, 1500);
  }

  /** Expand a clipped thinking preview on click without interfering with text selection. */
  function expandPreview(segIdx: number, clipped: boolean) {
    if (!clipped || expandedThoughts[segIdx] || window.getSelection()?.toString()) return;
    expandedThoughts[segIdx] = true;
  }

  /** Toggle an automatic AI Python run disclosure open or closed. */
  function toggleAuto(segIdx: number) {
    expandedAutos[segIdx] = !expandedAutos[segIdx];
  }

  /** Run a completed Python code block in the embedded sandbox with per-block cancellation. */
  async function runCode(key: string, code: string) {
    if (runControllers.has(key)) return;
    const controller = new AbortController();
    const generation = (runGenerations.get(key) ?? 0) + 1;
    runControllers.set(key, controller);
    runGenerations.set(key, generation);
    runStates[key] = { status: 'running' };

    try {
      const response = await runPython(code, controller.signal, conversationId || undefined);
      if (controller.signal.aborted || runGenerations.get(key) !== generation) return;
      const formatted = formatRunOutput(response);
      runStates[key] = { status: 'done', text: formatted.text, isError: formatted.isError };
    } catch (err) {
      if (controller.signal.aborted || runGenerations.get(key) !== generation) return;
      const message = err instanceof Error ? err.message : String(err);
      runStates[key] = { status: 'done', text: message, isError: true };
    } finally {
      if (runControllers.get(key) === controller) runControllers.delete(key);
    }
  }

  /** Cancel an active manual Python execution and clear its pending state. */
  function stopCode(key: string) {
    const controller = runControllers.get(key);
    if (!controller) return;
    runControllers.delete(key);
    runGenerations.set(key, (runGenerations.get(key) ?? 0) + 1);
    controller.abort();
    delete runStates[key];
  }

  /** Dismiss the captured output pane for a manually executed Python code block. */
  function clearRun(key: string) {
    delete runStates[key];
  }

  onDestroy(() => {
    clearTimeout(copyTimer);
    for (const controller of runControllers.values()) controller.abort();
    runControllers.clear();
  });
</script>

{#snippet inline(runs: InlineRun[])}
  {#each runs as run}
    {#if run.type === 'code'}<code>{run.text}</code>
    {:else if run.type === 'math'}<span class={run.display ? 'math-block' : 'math-inline'} use:mountMath={{ tex: run.tex, display: run.display }}></span>
    {:else if run.type === 'strong'}<strong>{run.text}</strong>
    {:else if run.type === 'em'}<em>{run.text}</em>
    {:else if run.type === 'strike'}<del>{run.text}</del>
    {:else if run.type === 'link'}<a href={run.href} target="_blank" rel="noreferrer">{run.text}</a>
    {:else}{run.text}{/if}
  {/each}
{/snippet}

{#snippet highlightedCode(code: string, language: string)}
  {#each highlightCode(code, language) as span}{#if span.kind}<span class={`tok-${span.kind}`}>{span.text}</span>{:else}{span.text}{/if}{/each}
{/snippet}

{#snippet chevronIcon(open: boolean)}
  <svg width="12" height="12" viewBox="0 0 12 12" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
    {#if open}<path d="M2.5 4.5L6 8l3.5-3.5" />{:else}<path d="M4.5 2.5L8 6l-3.5 3.5" />{/if}
  </svg>
{/snippet}

{#snippet playIcon()}
  <svg width="12" height="12" viewBox="0 0 16 16" fill="currentColor" aria-hidden="true">
    <path d="M4.5 3.2 12.8 8l-8.3 4.8V3.2Z" />
  </svg>
{/snippet}

{#snippet outputPane(text: string, isError: boolean, clearKey?: string)}
  <div class="code-output">
    <div class="output-head">
      <span>Output</span>
      {#if clearKey}
        <button type="button" class="copy-btn" onclick={() => clearRun(clearKey)}>Clear</button>
      {/if}
    </div>
    {#if isError}
      <pre class="output-body output-err" role="alert">{text}</pre>
    {:else}
      <pre class="output-body">{text}</pre>
    {/if}
  </div>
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

{#snippet regenerateIcon()}
  <svg width="13" height="13" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
    <path d="M13.5 8a5.5 5.5 0 1 1-5.5-5.5c1.54 0 3.01.61 4.12 1.68L13.5 5.5" />
    <path d="M13.5 2.5v3h-3" />
  </svg>
{/snippet}

{#snippet forkIcon()}
  <svg width="13" height="13" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
    <circle cx="5" cy="3.5" r="1.5" />
    <circle cx="11" cy="3.5" r="1.5" />
    <circle cx="5" cy="12.5" r="1.5" />
    <path d="M5 5v6" />
    <path d="M11 5v1.5A2.5 2.5 0 0 1 8.5 9H5" />
  </svg>
{/snippet}

<div class="reply">
  {#if live && statusText}
    <div class="research-live" role="status">
      <i class="live"></i>
      <span>{statusText}</span>
    </div>
  {/if}

  {#each parsed.segments as segment, segIdx}
    {#if segment.type === 'thinking'}
      {#if segment.text || (live && segment.open)}
        {@const clipped = (thoughtHeights[segIdx] ?? 0) > 60}
        {@const expanded = Boolean(expandedThoughts[segIdx])}
        <div class="thought">
          <button
            type="button"
            class="heading"
            aria-expanded={clipped ? expanded : undefined}
            disabled={!clipped}
            onclick={() => { expandedThoughts[segIdx] = !expanded; }}
          >
            {#if live && segment.open}
              <i class="live"></i>Thinking...
            {:else if clipped}
              {@render chevronIcon(expanded)}
              Thinking
            {:else}
              <i></i>Thinking
            {/if}
          </button>
          {#if segment.text}
            <div
              class="preview"
              class:collapsed={!expanded}
              class:clipped={clipped && !expanded}
              class:streaming={live && segment.open}
              role="presentation"
              onclick={() => expandPreview(segIdx, clipped)}
            >
              <span bind:clientHeight={thoughtHeights[segIdx]}>{segment.text}</span>
            </div>
          {/if}
        </div>
      {/if}
    {:else if segment.type === 'python'}
      {@const open = Boolean(expandedAutos[segIdx])}
      {@const preview = formatRunPreview(segment.record)}
      {@const output = formatRunOutput(segment.record)}
      {@const autoCopyKey = `auto-${segIdx}`}
      <div class="thought auto-run">
        <button
          type="button"
          class="heading auto-heading"
          aria-expanded={open}
          onclick={() => toggleAuto(segIdx)}
        >
          {@render chevronIcon(open)}
          <span>Python</span>
          {#if preview}
            <span class="auto-preview" class:auto-err={output.isError}>{preview}</span>
          {/if}
        </button>
        {#if open}
          <div class="auto-body">
            <div class="code-block">
              <div class="code-head">
                <span>python</span>
                <button type="button" class="copy-btn" onclick={() => copy(autoCopyKey, segment.record.code)}>
                  {@render copyIcon(copiedKey === autoCopyKey)}
                  {copiedKey === autoCopyKey ? 'Copied' : 'Copy'}
                </button>
              </div>
              <pre><code>{@render highlightedCode(segment.record.code, 'python')}</code></pre>
              {@render outputPane(output.text, output.isError)}
            </div>
          </div>
        {/if}
      </div>
    {:else if segment.type === 'mcp'}
      {@const open = Boolean(expandedAutos[segIdx])}
      {@const isError = segment.record.status !== 'completed'}
      {@const preview = formatMcpPreview(segment.record)}
      {@const argsText = formatMcpArguments(segment.record.arguments_json)}
      {@const outputText = segment.record.output.trim()
        ? (segment.record.truncated ? `${segment.record.output.trimEnd()}\n(output truncated)` : segment.record.output.trimEnd())
        : preview}
      {@const argsCopyKey = `mcp-args-${segIdx}`}
      {@const outCopyKey = `mcp-out-${segIdx}`}
      <div class="thought auto-run">
        <button
          type="button"
          class="heading auto-heading"
          aria-expanded={open}
          onclick={() => toggleAuto(segIdx)}
        >
          {@render chevronIcon(open)}
          <span>{segment.record.server_name} · {segment.record.tool_name}</span>
          {#if preview}
            <span class="auto-preview" class:auto-err={isError}>{preview}</span>
          {/if}
        </button>
        {#if open}
          <div class="auto-body">
            <div class="code-block">
              <div class="code-head">
                <span>Arguments</span>
                <button type="button" class="copy-btn" onclick={() => copy(argsCopyKey, argsText)}>
                  {@render copyIcon(copiedKey === argsCopyKey)}
                  {copiedKey === argsCopyKey ? 'Copied' : 'Copy'}
                </button>
              </div>
              <pre><code>{argsText}</code></pre>
              <div class="code-output">
                <div class="output-head">
                  <span>Output</span>
                  <button type="button" class="copy-btn" onclick={() => copy(outCopyKey, outputText)}>
                    {@render copyIcon(copiedKey === outCopyKey)}
                    {copiedKey === outCopyKey ? 'Copied' : 'Copy'}
                  </button>
                </div>
                {#if isError}
                  <pre class="output-body output-err mcp-output-plain" role="alert">{outputText}</pre>
                {:else}
                  <pre class="output-body mcp-output-plain">{outputText}</pre>
                {/if}
              </div>
            </div>
          </div>
        {/if}
      </div>
    {:else}
      {@const blocks = parseMarkdown(segment.text)}
      {#if blocks.length}
        <div class="answer">
          {#each blocks as block, blockIdx}
            {#if block.type === 'heading'}
              {#if block.level === 1}<h1>{@render inline(block.runs)}</h1>
              {:else if block.level === 2}<h2>{@render inline(block.runs)}</h2>
              {:else}<h3>{@render inline(block.runs)}</h3>{/if}
            {:else if block.type === 'paragraph'}
              <p>{@render inline(block.runs)}</p>
            {:else if block.type === 'math'}
              <div class="math-block" use:mountMath={{ tex: block.tex, display: true }}></div>
            {:else if block.type === 'code'}
              {@const key = `code-${segIdx}-${blockIdx}`}
              {@const runnable = !live && isRunnablePython(block.language)}
              {@const runState = runStates[key]}
              <div class="code-block">
                <div class="code-head">
                  <span>{block.language || 'code'}</span>
                  <div class="code-actions">
                    {#if runnable}
                      {#if runState?.status === 'running'}
                        <button type="button" class="copy-btn running" onclick={() => stopCode(key)}>
                          <i class="live"></i>Stop
                        </button>
                      {:else}
                        <button type="button" class="copy-btn" onclick={() => runCode(key, block.code)}>
                          {@render playIcon()}
                          Run
                        </button>
                      {/if}
                    {/if}
                    <button type="button" class="copy-btn" onclick={() => copy(key, block.code)}>
                      {@render copyIcon(copiedKey === key)}
                      {copiedKey === key ? 'Copied' : 'Copy'}
                    </button>
                  </div>
                </div>
                <pre><code>{@render highlightedCode(block.code, block.language)}</code></pre>
                {#if runState && runState.status === 'done'}
                  {@render outputPane(runState.text, runState.isError, key)}
                {/if}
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
        </div>
      {/if}
    {/if}
  {/each}

  {#if !parsed.segments.length && live && !statusText}
    <div class="answer"><p>...</p></div>
  {/if}

  {#if safeSources.length && (!live || parsed.answerText)}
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

  {#if !live && (parsed.answerText || canRegenerate || canFork || (hitOutputLimit && outputTokens > 0))}
    <div class="reply-actions">
      {#if parsed.answerText}
        <button type="button" class="copy-btn" aria-label="Copy reply" onclick={() => copy('reply', parsed.answerText)}>
          {@render copyIcon(copiedKey === 'reply')}
          {copiedKey === 'reply' ? 'Copied' : 'Copy'}
        </button>
      {/if}
      {#if canRegenerate}
        <button
          type="button"
          class="copy-btn"
          aria-label="Regenerate reply"
          disabled={regenerateDisabled}
          onclick={() => onRegenerate?.()}
        >
          {@render regenerateIcon()}
          Regenerate
        </button>
      {/if}
      {#if canFork}
        <button
          type="button"
          class="copy-btn"
          aria-label="Fork from reply"
          disabled={forkDisabled}
          onclick={() => onFork?.()}
        >
          {@render forkIcon()}
          Fork
        </button>
      {/if}
      {#if hitOutputLimit && outputTokens > 0}
        <span class="output-limit-note">Reached {formatTokens(outputTokens)}-token output limit</span>
      {/if}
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
    box-shadow: var(--shadow-raise-md);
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
    max-width: 100%;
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

  .auto-heading { min-width: 0; }
  .auto-preview {
    font-weight: 400;
    color: var(--muted);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .auto-preview.auto-err { color: var(--text); }
  .auto-body {
    margin-top: 2px;
    margin-left: 5px;
    padding-left: 14px;
    border-left: 2px solid var(--elevated);
    color: var(--text);
  }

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
    background: var(--surface-inset);
    box-shadow: var(--shadow-inset-sm);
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
    background: var(--surface-inset);
    border-radius: var(--card-radius);
    box-shadow: var(--shadow-inset-md);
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
  .code-actions {
    display: inline-flex;
    align-items: center;
    gap: 4px;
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
    box-shadow: none;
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

  .code-output {
    background: var(--surface-deep);
    border-top: 1px solid var(--hairline);
  }
  .output-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    padding: 6px 12px 0 14px;
    font-size: var(--text-meta);
    color: var(--muted);
  }
  .code-block pre.output-body {
    padding: 8px 14px 12px;
    color: var(--text);
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
  .code-block pre.output-err {
    color: var(--text);
    font-weight: 600;
  }
  .code-block pre.mcp-output-plain {
    font-family: inherit;
    font-size: var(--text-meta);
    line-height: 1.55;
  }

  .table-wrap {
    width: 100%;
    overflow-x: auto;
    background: var(--surface-inset);
    border-radius: var(--card-radius);
    box-shadow: var(--shadow-inset-md);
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
    box-shadow: none;
    padding: 0;
    border-radius: 0;
    white-space: nowrap;
  }

  .reply-actions {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 4px;
    margin-top: -2px;
  }
  .output-limit-note {
    margin-left: auto;
    padding-left: 8px;
    font-size: var(--text-meta);
    color: var(--muted);
    font-variant-numeric: tabular-nums;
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
  .copy-btn:hover:enabled { background: var(--elevated); color: var(--text); }
  .copy-btn:disabled { opacity: 0.45; cursor: default; }
  .copy-btn.running { background: var(--elevated); color: var(--text); }
</style>
