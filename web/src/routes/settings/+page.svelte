<!-- Settings manages weights lifecycle defaults, context defaults, generation defaults, prompt presets, MCP servers, local API controls, and read-only storage info. -->
<script lang="ts">
  import { onDestroy, onMount, tick } from 'svelte';
  import { requestJson } from '$lib/shared/api.js';
  import { copyText } from '$lib/shared/clipboard';
  import {
    PROMPT_PRESET_NAME_MAX,
    contextLengthOptions,
    defaults,
    formatTokens,
    idleUnloadOptions,
    kvCacheOptions,
    maskApiKey,
    maxOutputOptions,
    ordered,
    promptExcerpt,
    sortPromptPresets,
    step
  } from '$lib/settings/editor.js';
  import {
    MCP_SERVER_NAME_MAX,
    buildMcpEnvPatches,
    formatArgsText,
    formatMcpServerMeta,
    mcpTimeoutOptions,
    parseArgsText,
    parseMcpJsonSnippet,
    sortMcpServers
  } from '$lib/settings/mcp.js';
  import type { McpServerView, PromptPreset, Settings } from '$lib/settings/types';

  type Toggle =
    | 'auto_load_last_weights'
    | 'enable_thinking'
    | 'enable_web_search'
    | 'enable_python'
    | 'openai_api_enabled'
    | 'openai_api_require_key';
  type ChoiceField = 'idle_unload_minutes' | 'context_length' | 'max_output_tokens' | 'kv_cache_quant';
  type Weight = {
    name: string;
    variants: { id: string; quantization: string; source?: 'hub' | 'local'; download: { state: string } }[];
  };
  type WeightStatus = {
    status: string;
    weights_name: string;
    max_context_length?: number;
  };
  const NEW_PRESET_ID = '__new__';
  const NEW_MCP_ID = '__new_mcp__';
  type McpEnvRow = { id: number; key: string; value: string; saved: boolean; replaced: boolean };
  const ranges = [
    { field: 'temperature', label: 'Temperature', min: 0, max: 2, inc: 0.1 },
    { field: 'top_p', label: 'Top-p', min: 0.1, max: 1, inc: 0.05 }
  ] as const;

  let draft = $state({ ...defaults });
  let stored = $state<Settings>();
  let catalog = $state<Weight[]>([]);
  let weightStatus = $state<WeightStatus>();
  let status = $state<'loading' | 'failed' | 'clean' | 'saving' | 'saved' | 'dirty'>('loading');
  let revision = 0;
  let error = $state('');
  let copiedPath = $state(false);
  let copyTimer: ReturnType<typeof setTimeout> | undefined;
  let copiedBaseUrl = $state(false);
  let baseUrlCopyTimer: ReturnType<typeof setTimeout> | undefined;
  let copiedApiKey = $state(false);
  let apiKeyCopyTimer: ReturnType<typeof setTimeout> | undefined;
  let rotatingKey = $state(false);

  let presets = $state<PromptPreset[]>([]);
  let presetsStatus = $state<'loading' | 'ready' | 'failed'>('loading');
  let presetsError = $state('');
  let presetBusy = $state(false);
  let expandedPresetId = $state<string | null>(null);
  let presetName = $state('');
  let presetPrompt = $state('');
  let presetNameInput = $state<HTMLInputElement>();

  let mcpServers = $state<McpServerView[]>([]);
  let mcpStatus = $state<'loading' | 'ready' | 'failed'>('loading');
  let mcpError = $state('');
  let mcpBusy = $state(false);
  let mcpRefreshingId = $state('');
  let mcpToggling = $state<Record<string, boolean>>({});
  let expandedMcpId = $state<string | null>(null);
  let mcpName = $state('');
  let mcpCommand = $state('');
  let mcpArgs = $state('');
  let mcpCwd = $state('');
  let mcpTimeout = $state(30);
  let mcpEnvRows = $state<McpEnvRow[]>([]);
  let mcpNameInput = $state<HTMLInputElement>();
  let mcpEnvSeq = 1;

  let busy = $derived(!stored || status === 'saving');
  let active = $derived.by(() => {
    const id = stored?.active_weight_id;
    if (!id) return '';
    for (const weights of catalog) {
      const variant = weights.variants.find(v => v.id === id);
      if (variant) {
        const stateLabel =
          variant.download.state === 'downloaded'
            ? ''
            : variant.download.state === 'missing'
              ? 'Missing'
              : 'Not downloaded';
        return [
          weights.name,
          variant.quantization.trim(),
          variant.source === 'local' ? 'Local' : '',
          stateLabel
        ].filter(Boolean).join(' · ');
      }
    }
    return id;
  });

  let activeCeiling = $derived.by(() => {
    if (weightStatus?.status !== 'ready') return '';
    const ceiling = weightStatus.max_context_length;
    if (typeof ceiling !== 'number' || ceiling <= 0 || ceiling >= draft.context_length) return '';
    return `${formatTokens(ceiling)} tokens`;
  });

  let apiBaseUrl = $derived.by(() => {
    if (stored?.openai_api_base_url) return stored.openai_api_base_url;
    return typeof window !== 'undefined' ? `${window.location.origin}/v1` : '';
  });

  let maskedApiKey = $derived(maskApiKey(stored?.openai_api_key));

  function fields(s: Settings) {
    return {
      auto_load_last_weights: s.auto_load_last_weights,
      idle_unload_minutes: s.idle_unload_minutes ?? null,
      context_length: s.context_length ?? defaults.context_length,
      max_output_tokens:
        s.max_output_tokens === undefined ? defaults.max_output_tokens : s.max_output_tokens,
      kv_cache_quant: s.kv_cache_quant ?? defaults.kv_cache_quant,
      enable_thinking: s.enable_thinking,
      enable_web_search: Boolean(s.enable_web_search),
      enable_python: s.enable_python ?? defaults.enable_python,
      openai_api_enabled: Boolean(s.openai_api_enabled),
      openai_api_require_key: Boolean(s.openai_api_require_key),
      temperature: s.temperature,
      top_p: s.top_p,
      system_prompt: s.system_prompt ?? ''
    };
  }

  /** Fetch persisted settings through the shared serialization queue. */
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

  /** Fetch reusable prompt presets independently from the Generation form state. */
  async function loadPresets(signal?: AbortSignal) {
    presetsStatus = 'loading';
    presetsError = '';
    try {
      const response = await requestJson<PromptPreset[]>('/api/prompt-presets', { signal });
      if (signal?.aborted) return;
      presets = Array.isArray(response) ? sortPromptPresets(response) : [];
      presetsStatus = 'ready';
    } catch (cause) {
      if (signal?.aborted) return;
      presetsError = String(cause);
      presetsStatus = 'failed';
    }
  }

  /** Open the inline editor for creating a new reusable preset. */
  async function openNewPreset() {
    if (presetBusy) return;
    expandedPresetId = NEW_PRESET_ID;
    presetName = '';
    presetPrompt = '';
    presetsError = '';
    await tick();
    presetNameInput?.focus();
  }

  /** Expand an existing preset row in place or collapse it if already open. */
  async function togglePresetRow(preset: PromptPreset) {
    if (presetBusy) return;
    if (expandedPresetId === preset.id) {
      expandedPresetId = null;
      presetsError = '';
      return;
    }
    expandedPresetId = preset.id;
    presetName = preset.name;
    presetPrompt = preset.prompt;
    presetsError = '';
    await tick();
    presetNameInput?.focus();
  }

  /** Close the active preset editor without touching unsaved Generation edits. */
  function cancelPresetEditor() {
    if (presetBusy) return;
    expandedPresetId = null;
    presetName = '';
    presetPrompt = '';
    presetsError = '';
  }

  /** Create or update the active inline preset without disturbing Generation form state. */
  async function savePreset() {
    const trimmedName = presetName.trim();
    const trimmedPrompt = presetPrompt.trim();
    if (presetBusy || !expandedPresetId || !trimmedName || !trimmedPrompt) return;
    const targetId = expandedPresetId;
    presetBusy = true;
    presetsError = '';
    try {
      if (targetId === NEW_PRESET_ID) {
        const created = await requestJson<PromptPreset>('/api/prompt-presets', {
          method: 'POST',
          body: { name: trimmedName, prompt: trimmedPrompt }
        });
        if (!created) throw new Error('Empty preset response');
        presets = sortPromptPresets([...presets, created]);
      } else {
        const updated = await requestJson<PromptPreset>(
          `/api/prompt-presets/${encodeURIComponent(targetId)}`,
          { method: 'PATCH', body: { name: trimmedName, prompt: trimmedPrompt } }
        );
        if (!updated) throw new Error('Empty preset response');
        presets = sortPromptPresets(presets.map(item => (item.id === updated.id ? updated : item)));
      }
      expandedPresetId = null;
      presetName = '';
      presetPrompt = '';
      presetsStatus = 'ready';
    } catch (cause) {
      presetsError = String(cause);
    } finally {
      presetBusy = false;
    }
  }

  /** Soft-delete an active prompt preset and remove it from the list. */
  async function deletePreset(id: string) {
    if (presetBusy) return;
    presetBusy = true;
    presetsError = '';
    try {
      await requestJson(`/api/prompt-presets/${encodeURIComponent(id)}`, { method: 'DELETE' });
      presets = presets.filter(item => item.id !== id);
      if (expandedPresetId === id) {
        expandedPresetId = null;
        presetName = '';
        presetPrompt = '';
      }
    } catch (cause) {
      presetsError = String(cause);
    } finally {
      presetBusy = false;
    }
  }

  /** Fetch configured local MCP servers independently from the Generation form state. */
  async function loadMcpServers(signal?: AbortSignal) {
    mcpStatus = 'loading';
    mcpError = '';
    try {
      const response = await requestJson<McpServerView[]>('/api/mcp-servers', { signal });
      if (signal?.aborted) return;
      mcpServers = Array.isArray(response) ? sortMcpServers(response) : [];
      mcpStatus = 'ready';
    } catch (cause) {
      if (signal?.aborted) return;
      mcpError = String(cause);
      mcpStatus = 'failed';
    }
  }

  /** Populate inline MCP editor fields from an existing server view. */
  function hydrateMcpForm(server: McpServerView) {
    mcpName = server.name;
    mcpCommand = server.command;
    mcpArgs = formatArgsText(server.args);
    mcpCwd = server.cwd ?? '';
    mcpTimeout = server.timeout_secs || 30;
    mcpEnvRows = server.env_keys.map(key => ({
      id: mcpEnvSeq++,
      key,
      value: '',
      saved: true,
      replaced: false
    }));
  }

  /** Open the inline editor for adding a new local stdio MCP server. */
  async function openNewMcpServer() {
    if (mcpBusy) return;
    expandedMcpId = NEW_MCP_ID;
    mcpName = '';
    mcpCommand = '';
    mcpArgs = '';
    mcpCwd = '';
    mcpTimeout = 30;
    mcpEnvRows = [];
    mcpError = '';
    await tick();
    mcpNameInput?.focus();
  }

  /** Expand an existing MCP server row in place or collapse it if already open. */
  async function toggleMcpRow(server: McpServerView) {
    if (mcpBusy) return;
    if (expandedMcpId === server.id) {
      expandedMcpId = null;
      mcpError = '';
      return;
    }
    expandedMcpId = server.id;
    hydrateMcpForm(server);
    mcpError = '';
    await tick();
    mcpNameInput?.focus();
  }

  /** Close the active MCP server editor without touching unsaved Generation edits. */
  function cancelMcpEditor() {
    if (mcpBusy) return;
    expandedMcpId = null;
    mcpError = '';
  }

  /** Append an empty environment variable row to the active MCP editor. */
  function addMcpEnvRow() {
    mcpEnvRows = [...mcpEnvRows, { id: mcpEnvSeq++, key: '', value: '', saved: false, replaced: true }];
  }

  /** Remove an environment variable row from the active MCP editor. */
  function removeMcpEnvRow(rowId: number) {
    mcpEnvRows = mcpEnvRows.filter(row => row.id !== rowId);
  }

  /** Auto-fill Name, Command, Arguments, Working directory, and Environment when pasting a
   * standard `mcpServers` or server JSON snippet into the Command field. */
  function handleMcpCommandPaste(event: ClipboardEvent) {
    const pasted = event.clipboardData?.getData('text') ?? '';
    const snippet = parseMcpJsonSnippet(pasted);
    if (!snippet) return;
    event.preventDefault();
    if (!mcpName.trim() && snippet.name) mcpName = snippet.name;
    mcpCommand = snippet.command;
    mcpArgs = formatArgsText(snippet.args);
    if (snippet.cwd) mcpCwd = snippet.cwd;
    if (snippet.env.length > 0) {
      mcpEnvRows = snippet.env.map(entry => ({
        id: mcpEnvSeq++,
        key: entry.key,
        value: entry.value,
        saved: false,
        replaced: true
      }));
    }
  }

  /** Toggle one MCP server's enabled switch immediately without disturbing Generation edits. */
  async function toggleMcpEnabled(server: McpServerView) {
    if (mcpBusy || mcpToggling[server.id]) return;
    mcpToggling = { ...mcpToggling, [server.id]: true };
    mcpError = '';
    try {
      const updated = await requestJson<McpServerView>(
        `/api/mcp-servers/${encodeURIComponent(server.id)}`,
        { method: 'PATCH', body: { enabled: !server.enabled } }
      );
      if (!updated) throw new Error('Empty MCP server response');
      mcpServers = sortMcpServers(mcpServers.map(item => (item.id === updated.id ? updated : item)));
    } catch (cause) {
      mcpError = String(cause);
    } finally {
      const next = { ...mcpToggling };
      delete next[server.id];
      mcpToggling = next;
    }
  }

  /** Save a new or updated local MCP server and update discovered tools or inline error state. */
  async function saveMcpServer() {
    const trimmedName = mcpName.trim();
    const trimmedCommand = mcpCommand.trim();
    if (mcpBusy || !expandedMcpId || !trimmedName || !trimmedCommand) return;
    const targetId = expandedMcpId;
    const args = parseArgsText(mcpArgs);
    const cwd = mcpCwd.trim() || null;
    const env = buildMcpEnvPatches(mcpEnvRows);
    mcpBusy = true;
    mcpError = '';
    try {
      let saved: McpServerView | undefined;
      if (targetId === NEW_MCP_ID) {
        const body: Record<string, unknown> = {
          name: trimmedName,
          command: trimmedCommand,
          args,
          env,
          timeout_secs: mcpTimeout,
          enabled: true
        };
        if (cwd !== null) body.cwd = cwd;
        saved = await requestJson<McpServerView>('/api/mcp-servers', { method: 'POST', body });
        if (!saved) throw new Error('Empty MCP server response');
        mcpServers = sortMcpServers([...mcpServers, saved]);
      } else {
        saved = await requestJson<McpServerView>(
          `/api/mcp-servers/${encodeURIComponent(targetId)}`,
          {
            method: 'PATCH',
            body: {
              name: trimmedName,
              command: trimmedCommand,
              args,
              cwd,
              env,
              timeout_secs: mcpTimeout
            }
          }
        );
        if (!saved) throw new Error('Empty MCP server response');
        mcpServers = sortMcpServers(mcpServers.map(item => (item.id === saved!.id ? saved! : item)));
      }
      mcpStatus = 'ready';
      if (saved.status === 'error') {
        expandedMcpId = saved.id;
        hydrateMcpForm(saved);
      } else {
        expandedMcpId = null;
      }
    } catch (cause) {
      mcpError = String(cause);
    } finally {
      mcpBusy = false;
    }
  }

  /** Force a fresh MCP handshake and tool discovery for an enabled server. */
  async function refreshMcpServer(id: string) {
    if (mcpBusy || mcpRefreshingId) return;
    mcpRefreshingId = id;
    mcpBusy = true;
    mcpError = '';
    try {
      const updated = await requestJson<McpServerView>(
        `/api/mcp-servers/${encodeURIComponent(id)}/refresh`,
        { method: 'POST' }
      );
      if (!updated) throw new Error('Empty MCP server response');
      mcpServers = sortMcpServers(mcpServers.map(item => (item.id === updated.id ? updated : item)));
      if (expandedMcpId === updated.id) hydrateMcpForm(updated);
    } catch (cause) {
      mcpError = String(cause);
    } finally {
      mcpRefreshingId = '';
      mcpBusy = false;
    }
  }

  /** Soft-delete an MCP server, stop its process group, and remove it from the list. */
  async function deleteMcpServer(id: string) {
    if (mcpBusy) return;
    mcpBusy = true;
    mcpError = '';
    try {
      await requestJson(`/api/mcp-servers/${encodeURIComponent(id)}`, { method: 'DELETE' });
      mcpServers = mcpServers.filter(item => item.id !== id);
      if (expandedMcpId === id) expandedMcpId = null;
    } catch (cause) {
      mcpError = String(cause);
    } finally {
      mcpBusy = false;
    }
  }

  onMount(() => {
    const controller = new AbortController();
    read();
    void loadPresets(controller.signal);
    void loadMcpServers(controller.signal);
    requestJson<{ weights: Weight[] }>('/api/weights', { signal: controller.signal })
      .then(response => { catalog = response?.weights ?? []; })
      .catch(() => {}); // Use the saved ID when the catalog is unavailable.
    requestJson<WeightStatus>('/api/weights/status', { signal: controller.signal })
      .then(response => { weightStatus = response; })
      .catch(() => {}); // Omit active ceiling when weights status is unavailable.
    return () => controller.abort();
  });

  onDestroy(() => {
    clearTimeout(copyTimer);
    clearTimeout(baseUrlCopyTimer);
    clearTimeout(apiKeyCopyTimer);
  });

  function edit() {
    revision++;
    if (status !== 'saving') status = 'dirty';
  }

  /** Persist one immediate Weights/Generation control change without disturbing unsaved edits. */
  async function persistImmediate(
    patch: Record<string, unknown>,
    syncDraft: (saved: Settings) => void,
    rollback: (prev: Settings) => void
  ) {
    if (busy || !stored) return;
    const prev = stored;
    const wasDirty = status === 'dirty';
    const submitted = revision;
    status = 'saving';
    error = '';
    try {
      const response: Settings | undefined = await ordered(() =>
        requestJson('/api/settings', { method: 'PATCH', body: patch })
      );
      if (!response) throw new Error('Empty settings response');
      stored = response;
      syncDraft(response);
      status = revision !== submitted || wasDirty ? 'dirty' : 'saved';
    } catch (cause) {
      error = String(cause);
      rollback(prev);
      status = wasDirty || revision !== submitted ? 'dirty' : 'clean';
    }
  }

  /** Persist one immediate preset choice without disturbing unsaved Generation edits. */
  function saveChoice<K extends ChoiceField>(field: K, value: (typeof defaults)[K]) {
    if (busy || !stored || draft[field] === value) return;
    draft[field] = value;
    const sync = (source: Settings) => {
      const next = source[field];
      draft[field] = (next === undefined ? defaults[field] : next) as (typeof defaults)[K];
    };
    void persistImmediate({ [field]: value }, sync, sync);
  }

  /** Persist a single switch change or the full generation form cleanly. */
  async function persist(toggle?: Toggle, reset = false) {
    if (busy || !stored) return;
    if (toggle) {
      draft[toggle] = !draft[toggle];
      await persistImmediate(
        { [toggle]: draft[toggle] },
        saved => { draft[toggle] = Boolean(saved[toggle]); },
        prev => { draft[toggle] = Boolean(prev[toggle]); }
      );
      return;
    }
    const submitted = revision;
    if (reset) {
      draft = {
        ...defaults,
        openai_api_enabled: draft.openai_api_enabled,
        openai_api_require_key: draft.openai_api_require_key
      };
    }
    const patch = reset
      ? {
          auto_load_last_weights: draft.auto_load_last_weights,
          idle_unload_minutes: draft.idle_unload_minutes,
          context_length: draft.context_length,
          max_output_tokens: draft.max_output_tokens,
          kv_cache_quant: draft.kv_cache_quant,
          enable_thinking: draft.enable_thinking,
          enable_web_search: draft.enable_web_search,
          enable_python: draft.enable_python,
          temperature: draft.temperature,
          top_p: draft.top_p,
          system_prompt: draft.system_prompt.trim() || null
        }
      : {
          auto_load_last_weights: draft.auto_load_last_weights,
          enable_thinking: draft.enable_thinking,
          enable_web_search: draft.enable_web_search,
          enable_python: draft.enable_python,
          temperature: draft.temperature,
          top_p: draft.top_p,
          system_prompt: draft.system_prompt.trim() || null
        };
    status = 'saving';
    error = '';
    try {
      const response: Settings | undefined = await ordered(() =>
        requestJson('/api/settings', { method: 'PATCH', body: patch })
      );
      if (!response) throw new Error('Empty settings response');
      stored = response;
      if (revision === submitted) draft = fields(response);
      status = revision !== submitted ? 'dirty' : 'saved';
    } catch (cause) {
      error = String(cause);
      status = 'dirty';
    }
  }

  /** Compute percentage fill along a range track for visual progress alignment. */
  function fillPercent(value: number, min: number, max: number) {
    return `${Math.round(((value - min) / (max - min)) * 100)}%`;
  }

  /** Copy the read-only SQLite database path with transient confirmation. */
  async function copyStoragePath() {
    const path = stored?.storage_path;
    if (!path || !(await copyText(path))) return;
    copiedPath = true;
    clearTimeout(copyTimer);
    copyTimer = setTimeout(() => { copiedPath = false; }, 1500);
  }

  /** Copy the local OpenAI-compatible API base URL with transient confirmation. */
  async function copyBaseUrl() {
    if (!apiBaseUrl || !(await copyText(apiBaseUrl))) return;
    copiedBaseUrl = true;
    clearTimeout(baseUrlCopyTimer);
    baseUrlCopyTimer = setTimeout(() => { copiedBaseUrl = false; }, 1500);
  }

  /** Copy the full local OpenAI-compatible API key with transient confirmation. */
  async function copyApiKey() {
    const fullKey = stored?.openai_api_key;
    if (!fullKey || !(await copyText(fullKey))) return;
    copiedApiKey = true;
    clearTimeout(apiKeyCopyTimer);
    apiKeyCopyTimer = setTimeout(() => { copiedApiKey = false; }, 1500);
  }

  /** Generate and save a fresh local API key through the shared serialization queue without
   * disturbing unsaved Generation edits. */
  async function rotateApiKey() {
    if (busy || rotatingKey || !stored) return;
    const wasDirty = status === 'dirty';
    const submitted = revision;
    rotatingKey = true;
    error = '';
    try {
      const response: Settings | undefined = await ordered(() =>
        requestJson('/api/settings/openai-api-key/rotate', { method: 'POST' })
      );
      if (!response) throw new Error('Empty settings response');
      stored = response;
      draft.openai_api_require_key = Boolean(response.openai_api_require_key);
      copiedApiKey = false;
      clearTimeout(apiKeyCopyTimer);
      status = revision !== submitted || wasDirty ? 'dirty' : 'saved';
    } catch (cause) {
      error = String(cause);
      status = wasDirty || revision !== submitted ? 'dirty' : 'clean';
    } finally {
      rotatingKey = false;
    }
  }
</script>

{#snippet presetEditor(deleteId?: string)}
  <form
    class="preset-editor"
    onsubmit={event => { event.preventDefault(); void savePreset(); }}
  >
    <label class="prompt-field">
      Name
      <input
        type="text"
        maxlength={PROMPT_PRESET_NAME_MAX}
        placeholder="Preset name..."
        disabled={presetBusy}
        bind:this={presetNameInput}
        bind:value={presetName}
        onkeydown={event => {
          if (event.key === 'Escape') {
            event.preventDefault();
            cancelPresetEditor();
          }
        }}
      />
    </label>
    <label class="prompt-field">
      Prompt
      <textarea
        placeholder="System prompt..."
        rows="3"
        disabled={presetBusy}
        bind:value={presetPrompt}
        onkeydown={event => {
          if (event.key === 'Escape') {
            event.preventDefault();
            cancelPresetEditor();
          } else if ((event.metaKey || event.ctrlKey) && event.key === 'Enter') {
            event.preventDefault();
            void savePreset();
          }
        }}
      ></textarea>
    </label>
    <div class="preset-editor-actions">
      <div class="actions">
        <button
          type="submit"
          class="primary s-btn"
          disabled={presetBusy || !presetName.trim() || !presetPrompt.trim()}
        >Save</button>
        <button
          type="button"
          class="s-btn"
          disabled={presetBusy}
          onclick={cancelPresetEditor}
        >Cancel</button>
      </div>
      {#if deleteId}
        <button
          type="button"
          class="quiet-btn s-btn"
          disabled={presetBusy}
          onclick={() => void deletePreset(deleteId)}
        >Delete</button>
      {/if}
    </div>
  </form>
{/snippet}

{#snippet mcpEditor(server?: McpServerView)}
  <form
    class="preset-editor mcp-editor"
    onsubmit={event => { event.preventDefault(); void saveMcpServer(); }}
  >
    <label class="prompt-field">
      Name
      <input
        type="text"
        maxlength={MCP_SERVER_NAME_MAX}
        placeholder="Filesystem"
        disabled={mcpBusy}
        bind:this={mcpNameInput}
        bind:value={mcpName}
        onkeydown={event => {
          if (event.key === 'Escape') {
            event.preventDefault();
            cancelMcpEditor();
          }
        }}
      />
    </label>

    <div class="mcp-cmd-grid">
      <label class="prompt-field">
        Command
        <input
          type="text"
          placeholder="npx"
          disabled={mcpBusy}
          bind:value={mcpCommand}
          onpaste={handleMcpCommandPaste}
          onkeydown={event => {
            if (event.key === 'Escape') {
              event.preventDefault();
              cancelMcpEditor();
            }
          }}
        />
      </label>
      <label class="prompt-field">
        Arguments
        <input
          type="text"
          placeholder="-y @modelcontextprotocol/server-filesystem /path"
          disabled={mcpBusy}
          bind:value={mcpArgs}
          onkeydown={event => {
            if (event.key === 'Escape') {
              event.preventDefault();
              cancelMcpEditor();
            }
          }}
        />
      </label>
    </div>

    <label class="prompt-field">
      Working directory
      <input
        type="text"
        placeholder="/path/to/folder or ~/"
        disabled={mcpBusy}
        bind:value={mcpCwd}
        onkeydown={event => {
          if (event.key === 'Escape') {
            event.preventDefault();
            cancelMcpEditor();
          }
        }}
      />
    </label>

    <div class="mcp-env-block">
      <div class="row">
        <span class="mcp-field-label">Environment</span>
        <button
          type="button"
          class="quiet-btn s-btn mcp-add-env"
          disabled={mcpBusy}
          onclick={addMcpEnvRow}
        >+ Add variable</button>
      </div>
      {#if mcpEnvRows.length > 0}
        <div class="mcp-env-list">
          {#each mcpEnvRows as row (row.id)}
            <div class="mcp-env-row">
              <input
                type="text"
                aria-label="Variable name"
                placeholder="API_TOKEN"
                disabled={mcpBusy}
                value={row.key}
                oninput={event => {
                  row.key = event.currentTarget.value;
                  if (row.saved) row.replaced = true;
                }}
              />
              <input
                type={row.saved && !row.replaced ? 'password' : 'text'}
                aria-label="Variable value"
                placeholder={row.saved && !row.replaced ? '••••••••' : 'Value'}
                disabled={mcpBusy}
                value={row.value}
                oninput={event => {
                  row.value = event.currentTarget.value;
                  row.replaced = true;
                }}
              />
              <button
                type="button"
                class="quiet-btn s-btn mcp-env-remove"
                disabled={mcpBusy}
                onclick={() => removeMcpEnvRow(row.id)}
              >Remove</button>
            </div>
          {/each}
        </div>
      {/if}
    </div>

    <div class="row">
      <span class="mcp-field-label">Timeout</span>
      <div class="choices" role="group" aria-label="Timeout">
        {#each mcpTimeoutOptions as option (option.value)}
          <button
            type="button"
            aria-pressed={mcpTimeout === option.value}
            disabled={mcpBusy}
            onclick={() => { mcpTimeout = option.value; }}
          >{option.label}</button>
        {/each}
      </div>
    </div>

    {#if server?.last_error}
      <div class="mcp-inline-alert" role="alert">{server.last_error}</div>
    {/if}

    {#if server && server.tools.length > 0}
      <div class="mcp-tools-block">
        <div class="row">
          <span class="mcp-field-label">Discovered tools</span>
          <span class="muted">
            {server.tools.length}{#if server.truncated_tools} (+{server.truncated_tools} omitted){/if}
          </span>
        </div>
        <div class="mcp-tools-list" role="list" aria-label="Discovered tools">
          {#each server.tools as tool (tool.exposed_name)}
            <div class="mcp-tool-row" role="listitem">
              <span class="mcp-tool-name">{tool.name}</span>
              {#if tool.description}
                <span class="mcp-tool-desc">{tool.description}</span>
              {/if}
            </div>
          {/each}
        </div>
      </div>
    {/if}

    <div class="preset-editor-actions">
      <div class="actions">
        <button
          type="submit"
          class="primary s-btn"
          disabled={mcpBusy || !mcpName.trim() || !mcpCommand.trim()}
        >Save</button>
        {#if server && server.enabled}
          <button
            type="button"
            class="s-btn"
            disabled={mcpBusy}
            onclick={() => void refreshMcpServer(server.id)}
          >{mcpRefreshingId === server.id ? 'Refreshing...' : 'Refresh'}</button>
        {/if}
        <button
          type="button"
          class="s-btn"
          disabled={mcpBusy}
          onclick={cancelMcpEditor}
        >Cancel</button>
      </div>
      {#if server}
        <button
          type="button"
          class="quiet-btn s-btn"
          disabled={mcpBusy}
          onclick={() => void deleteMcpServer(server.id)}
        >Delete</button>
      {/if}
    </div>
  </form>
{/snippet}

{#snippet toggle(field: Toggle, label: string)}
  <div class="row">
    <strong>{label}</strong>
    <button
      type="button"
      role="switch"
      aria-label={label}
      aria-checked={draft[field]}
      disabled={busy}
      onclick={() => persist(field)}
    ><span></span></button>
  </div>
{/snippet}

<div class="page">
  <h1>Settings</h1>
  {#if error}
    <div role="alert">{error} {#if status === 'failed'}<button onclick={read}>Retry</button>{/if}</div>
  {/if}

  <section aria-label="Weights">
    <h2>Weights</h2>
    {@render toggle('auto_load_last_weights', 'Auto-load last weights')}
    <div class="row">
      <strong>Idle auto-unload</strong>
      <div class="choices" role="group" aria-label="Idle auto-unload">
        {#each idleUnloadOptions as option (option.label)}
          <button
            type="button"
            aria-pressed={draft.idle_unload_minutes === option.value}
            disabled={busy}
            onclick={() => saveChoice('idle_unload_minutes', option.value)}
          >{option.label}</button>
        {/each}
      </div>
    </div>
    {#if active}
      <div class="row">
        <span class="muted">Last active</span>
        <strong class="meta-val">{active}</strong>
      </div>
    {/if}
  </section>

  <section id="context" aria-label="Context">
    <h2>Context</h2>
    <div class="row">
      <strong>Context length</strong>
      <div class="choices" role="group" aria-label="Context length">
        {#each contextLengthOptions as option (option.label)}
          <button
            type="button"
            aria-pressed={draft.context_length === option.value}
            disabled={busy}
            onclick={() => saveChoice('context_length', option.value)}
          >{option.label}</button>
        {/each}
      </div>
    </div>
    <div class="row">
      <strong>Max output</strong>
      <div class="choices" role="group" aria-label="Max output">
        {#each maxOutputOptions as option (option.label)}
          <button
            type="button"
            aria-pressed={draft.max_output_tokens === option.value}
            disabled={busy}
            onclick={() => saveChoice('max_output_tokens', option.value)}
          >{option.label}</button>
        {/each}
      </div>
    </div>
    <div class="row">
      <strong>KV cache</strong>
      <div class="choices" role="group" aria-label="KV cache">
        {#each kvCacheOptions as option (option.label)}
          <button
            type="button"
            aria-pressed={draft.kv_cache_quant === option.value}
            disabled={busy}
            onclick={() => saveChoice('kv_cache_quant', option.value)}
          >{option.label}</button>
        {/each}
      </div>
    </div>
    {#if activeCeiling}
      <div class="row">
        <span class="muted">Active ceiling</span>
        <strong class="meta-val">{activeCeiling}</strong>
      </div>
    {/if}
  </section>

  <form onsubmit={event => { event.preventDefault(); persist(); }}>
    <h2>Generation</h2>
    {@render toggle('enable_thinking', 'Enable thinking')}
    {@render toggle('enable_web_search', 'Enable web search')}
    {@render toggle('enable_python', 'Enable Python')}

    <label class="prompt-field">
      System prompt
      <textarea
        placeholder="System prompt..."
        rows="3"
        disabled={!stored}
        value={draft.system_prompt}
        oninput={event => { draft.system_prompt = event.currentTarget.value; edit(); }}
        onkeydown={event => {
          if ((event.metaKey || event.ctrlKey) && event.key === 'Enter') {
            event.preventDefault();
            void persist();
          }
        }}
      ></textarea>
    </label>

    <div class="ranges">
      {#each ranges as { field, label, min, max, inc }}
        <div class="slider-box">
          <div class="row">
            <strong>{label}</strong>
            <output aria-label={label}>{draft[field].toFixed(2)}</output>
          </div>
          <div class="slider-controls">
            <button
              type="button"
              class="step"
              aria-label={'Decrease ' + label}
              disabled={!stored}
              onclick={() => { draft[field] = step(field, draft[field], -1); edit(); }}
            >−</button>
            <input
              type="range"
              aria-label={label + ' slider'}
              min={min}
              max={max}
              step={inc}
              disabled={!stored}
              value={draft[field]}
              style:--pct={fillPercent(draft[field], min, max)}
              oninput={event => {
                draft[field] = Number(event.currentTarget.value);
                edit();
              }}
            />
            <button
              type="button"
              class="step"
              aria-label={'Increase ' + label}
              disabled={!stored}
              onclick={() => { draft[field] = step(field, draft[field], 1); edit(); }}
            >+</button>
          </div>
        </div>
      {/each}
    </div>

    <div class="row">
      <div class="actions">
        <button class="primary" disabled={busy}>Save</button>
        <button type="button" disabled={busy} onclick={() => persist(undefined, true)}>Reset</button>
      </div>
      <span role="status" class:saved={status === 'saved'}>
        {status === 'dirty' ? 'Unsaved' : status === 'saving' ? 'Saving...' : status === 'saved' ? 'Saved' : ''}
      </span>
    </div>
  </form>

  <section id="presets" aria-label="Prompt presets">
    <div class="row">
      <h2>Prompt presets</h2>
      <button
        type="button"
        class="s-btn"
        disabled={presetBusy || presetsStatus === 'loading'}
        onclick={openNewPreset}
      >+ New preset</button>
    </div>

    {#if presetsError}
      <div class="preset-alert" role="alert">
        <span>{presetsError}</span>
        {#if presetsStatus === 'failed'}
          <button type="button" class="s-btn" onclick={() => void loadPresets()}>Retry</button>
        {/if}
      </div>
    {/if}

    {#if expandedPresetId === NEW_PRESET_ID || presets.length > 0}
      <div class="preset-list">
        {#if expandedPresetId === NEW_PRESET_ID}
          {@render presetEditor()}
        {/if}

        {#each presets as preset (preset.id)}
          <div class="preset-item" class:expanded={expandedPresetId === preset.id}>
            <button
              type="button"
              class="preset-row-btn"
              aria-expanded={expandedPresetId === preset.id}
              disabled={presetBusy}
              onclick={() => void togglePresetRow(preset)}
            >
              <span class="preset-name">{preset.name}</span>
              <span class="preset-excerpt">{promptExcerpt(preset.prompt)}</span>
              <svg
                class="preset-chevron"
                class:open={expandedPresetId === preset.id}
                width="13"
                height="13"
                viewBox="0 0 12 12"
                fill="none"
                stroke="currentColor"
                stroke-width="1.6"
                stroke-linecap="round"
                stroke-linejoin="round"
                aria-hidden="true"
              >
                <path d="M3 4.5 6 7.5 9 4.5" />
              </svg>
            </button>

            {#if expandedPresetId === preset.id}
              {@render presetEditor(preset.id)}
            {/if}
          </div>
        {/each}
      </div>
    {/if}
  </section>

  <section id="mcp" aria-label="MCP servers">
    <div class="row">
      <h2>MCP servers</h2>
      <button
        type="button"
        class="s-btn"
        disabled={mcpBusy || mcpStatus === 'loading'}
        onclick={openNewMcpServer}
      >+ Add server</button>
    </div>

    {#if mcpError}
      <div class="preset-alert" role="alert">
        <span>{mcpError}</span>
        {#if mcpStatus === 'failed'}
          <button type="button" class="s-btn" onclick={() => void loadMcpServers()}>Retry</button>
        {/if}
      </div>
    {/if}

    {#if expandedMcpId === NEW_MCP_ID || mcpServers.length > 0}
      <div class="preset-list">
        {#if expandedMcpId === NEW_MCP_ID}
          {@render mcpEditor()}
        {/if}

        {#each mcpServers as server (server.id)}
          <div class="preset-item" class:expanded={expandedMcpId === server.id}>
            <div class="mcp-row">
              <button
                type="button"
                class="mcp-row-main"
                aria-expanded={expandedMcpId === server.id}
                disabled={mcpBusy}
                onclick={() => void toggleMcpRow(server)}
              >
                <i
                  class="mcp-dot"
                  class:live={server.enabled && server.status !== 'error'}
                  class:warn={server.status === 'error'}
                ></i>
                <span class="preset-name">{server.name}</span>
                <span class="preset-excerpt" class:mcp-err-meta={server.status === 'error'}>
                  {formatMcpServerMeta(server)}
                </span>
              </button>
              <button
                type="button"
                role="switch"
                class="mcp-switch"
                aria-label={`Enable ${server.name}`}
                aria-checked={server.enabled}
                disabled={mcpBusy || Boolean(mcpToggling[server.id])}
                onclick={() => void toggleMcpEnabled(server)}
              ><span></span></button>
              <button
                type="button"
                class="mcp-chev-btn"
                aria-label={expandedMcpId === server.id ? `Collapse ${server.name}` : `Expand ${server.name}`}
                aria-expanded={expandedMcpId === server.id}
                disabled={mcpBusy}
                onclick={() => void toggleMcpRow(server)}
              >
                <svg
                  class="preset-chevron"
                  class:open={expandedMcpId === server.id}
                  width="13"
                  height="13"
                  viewBox="0 0 12 12"
                  fill="none"
                  stroke="currentColor"
                  stroke-width="1.6"
                  stroke-linecap="round"
                  stroke-linejoin="round"
                  aria-hidden="true"
                >
                  <path d="M3 4.5 6 7.5 9 4.5" />
                </svg>
              </button>
            </div>

            {#if expandedMcpId === server.id}
              {@render mcpEditor(server)}
            {/if}
          </div>
        {/each}
      </div>
    {/if}
  </section>

  <section id="local-api" aria-label="Local API">
    <h2>Local API</h2>
    {@render toggle('openai_api_enabled', 'OpenAI-compatible API')}
    {#if draft.openai_api_enabled}
      <div class="row">
        <span class="muted">Base URL</span>
        <div class="api-right">
          <span class="api-val">{apiBaseUrl}</span>
          {#if apiBaseUrl}
            <button type="button" class="copy" onclick={copyBaseUrl}>
              {copiedBaseUrl ? 'Copied' : 'Copy'}
            </button>
          {/if}
        </div>
      </div>
      <div class="row">
        <span class="muted">Access</span>
        <strong class="meta-val">Loopback only</strong>
      </div>
      {@render toggle('openai_api_require_key', 'Require API key')}
      {#if draft.openai_api_require_key}
        <div class="row">
          <span class="muted">API key</span>
          <div class="api-right">
            <span class="api-val">{maskedApiKey || 'Generating...'}</span>
            {#if stored?.openai_api_key}
              <button type="button" class="copy" disabled={rotatingKey} onclick={copyApiKey}>
                {copiedApiKey ? 'Copied' : 'Copy'}
              </button>
              <button type="button" class="copy" disabled={busy || rotatingKey} onclick={rotateApiKey}>
                {rotatingKey ? 'Rotating...' : 'Rotate'}
              </button>
            {/if}
          </div>
        </div>
      {/if}
    {/if}
  </section>

  <section aria-label="Storage">
    <h2>Storage</h2>
    <div class="row storage">
      <span class="muted">Database</span>
      <div class="storage-right">
        <span class="storage-path">{stored?.storage_path ?? (status === 'failed' ? 'Unavailable' : 'Loading...')}</span>
        {#if stored?.storage_path}
          <button type="button" class="copy" onclick={copyStoragePath}>{copiedPath ? 'Copied' : 'Copy'}</button>
        {/if}
      </div>
    </div>
  </section>
</div>

<style>
  .page {
    max-width: 700px;
    margin: 0 auto;
    padding: 28px 32px 44px;
    display: grid;
    gap: 16px;
    font-size: var(--text-body);
  }
  h1, h2 { margin: 0; }
  h1 { font-size: var(--text-title); font-weight: 700; letter-spacing: -0.025em; margin-bottom: 2px; }
  h2 { font-size: var(--text-heading); font-weight: 700; letter-spacing: -0.015em; }
  .page > section, .page > form {
    min-width: 0;
    display: grid;
    gap: 16px;
    background: var(--surface);
    padding: 18px 20px;
    border-radius: var(--card-radius);
    box-shadow: var(--shadow-raise-lg);
  }
  [role=alert] {
    background: var(--surface);
    border-radius: var(--card-radius);
    box-shadow: var(--shadow-raise-md);
    padding: 12px 16px;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
  }
  .row, .actions, .slider-controls { display: flex; justify-content: space-between; align-items: center; gap: 10px; }
  .row { flex-wrap: wrap; overflow-wrap: anywhere; }
  .muted { font-size: var(--text-meta); color: var(--muted); }
  .meta-val { font-size: var(--text-meta); font-weight: 600; font-variant-numeric: tabular-nums; }

  .prompt-field {
    display: grid;
    gap: 8px;
    font-weight: 600;
    font-size: var(--text-meta);
    color: var(--muted);
  }
  textarea {
    width: 100%;
    min-height: 84px;
    max-height: 220px;
    field-sizing: content;
    resize: none;
    padding: 11px 13px;
    border: 0;
    border-radius: var(--control-radius);
    background: var(--surface-inset);
    color: var(--text);
    font-size: var(--text-body);
    font-weight: 400;
    line-height: 1.55;
    box-shadow: var(--shadow-inset-md);
  }
  textarea::placeholder { color: var(--muted); }
  textarea:focus-visible { outline: none; box-shadow: var(--shadow-inset-md), inset 0 0 0 1px var(--hairline-focus); }

  #context, #presets, #mcp, #local-api { scroll-margin-top: 20px; }
  .s-btn { white-space: nowrap; flex: none; }
  .preset-alert {
    background: var(--surface-inset);
    border-radius: var(--control-radius);
    box-shadow: var(--shadow-inset-sm);
    padding: 10px 12px;
    font-size: var(--text-meta);
  }
  .preset-list {
    display: grid;
    gap: 6px;
    min-width: 0;
  }
  .preset-item {
    min-width: 0;
    display: grid;
    gap: 8px;
  }
  .preset-row-btn {
    width: 100%;
    min-width: 0;
    height: auto;
    min-height: 40px;
    padding: 9px 12px;
    display: grid;
    grid-template-columns: minmax(0, auto) minmax(0, 1fr) auto;
    align-items: center;
    gap: 10px;
    text-align: left;
    background: transparent;
    box-shadow: none;
    color: var(--text);
    font-weight: 400;
  }
  .preset-row-btn:hover:enabled { background: var(--elevated); }
  .preset-item.expanded .preset-row-btn,
  .preset-item.expanded .preset-row-btn:hover:enabled {
    background: var(--surface-inset);
    box-shadow: var(--shadow-inset-sm);
  }
  .preset-name {
    min-width: 0;
    font-size: var(--text-body);
    font-weight: 600;
    color: var(--text);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .preset-excerpt {
    min-width: 0;
    font-size: var(--text-meta);
    color: var(--muted);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .preset-chevron {
    flex: none;
    color: var(--muted);
    transition: transform 0.14s ease;
  }
  .preset-chevron.open { transform: rotate(180deg); color: var(--text); }

  .preset-editor {
    display: grid;
    min-width: 0;
    padding: 14px;
    gap: 12px;
    border-radius: var(--control-radius);
    background: var(--surface-inset);
    box-shadow: var(--shadow-inset-md);
  }
  .preset-editor .prompt-field { min-width: 0; }
  .preset-editor input[type=text],
  .preset-editor input[type=password] {
    width: 100%;
    min-width: 0;
    height: 36px;
    padding: 0 12px;
    border: 0;
    border-radius: var(--control-radius);
    background: var(--surface);
    color: var(--text);
    font-size: var(--text-body);
    font-weight: 400;
    box-shadow: var(--shadow-inset-sm);
  }
  .preset-editor input[type=text]::placeholder,
  .preset-editor input[type=password]::placeholder { color: var(--muted); }
  .preset-editor input[type=text]:focus-visible,
  .preset-editor input[type=password]:focus-visible {
    outline: none;
    box-shadow: var(--shadow-inset-sm), inset 0 0 0 1px var(--hairline-focus);
  }
  .preset-editor textarea {
    background: var(--surface);
    box-shadow: var(--shadow-inset-sm);
  }
  .preset-editor textarea:focus-visible {
    outline: none;
    box-shadow: var(--shadow-inset-sm), inset 0 0 0 1px var(--hairline-focus);
  }
  .preset-editor-actions {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    flex-wrap: wrap;
  }
  .quiet-btn {
    background: transparent;
    color: var(--muted);
    box-shadow: none;
  }
  .quiet-btn:hover:enabled {
    background: var(--elevated);
    color: var(--text);
  }

  .mcp-row {
    display: flex;
    align-items: center;
    gap: 8px;
    min-width: 0;
    border-radius: var(--control-radius);
    padding-right: 4px;
  }
  .mcp-row:hover { background: var(--elevated); }
  .preset-item.expanded .mcp-row,
  .preset-item.expanded .mcp-row:hover {
    background: var(--surface-inset);
    box-shadow: var(--shadow-inset-sm);
  }
  .mcp-row-main {
    flex: 1;
    min-width: 0;
    height: auto;
    min-height: 40px;
    padding: 9px 8px 9px 12px;
    display: grid;
    grid-template-columns: auto minmax(0, auto) minmax(0, 1fr);
    align-items: center;
    gap: 10px;
    text-align: left;
    background: transparent;
    box-shadow: none;
    color: var(--text);
    font-weight: 400;
  }
  .mcp-row-main:hover:enabled { background: transparent; }
  .mcp-dot {
    width: 6px;
    height: 6px;
    border-radius: var(--round-radius);
    background: var(--muted);
    flex: none;
  }
  .mcp-dot.live { background: var(--live); }
  .mcp-dot.warn { background: var(--warn); }
  .mcp-err-meta { color: var(--warn); }
  .mcp-switch { flex: none; }
  .mcp-chev-btn {
    width: 28px;
    height: 28px;
    padding: 0;
    background: transparent;
    box-shadow: none;
    color: var(--muted);
    flex: none;
  }
  .mcp-chev-btn:hover:enabled { background: transparent; color: var(--text); }
  .mcp-cmd-grid {
    display: grid;
    grid-template-columns: minmax(0, 0.78fr) minmax(0, 1.45fr);
    gap: 10px;
    min-width: 0;
  }
  .mcp-field-label {
    font-weight: 600;
    font-size: var(--text-meta);
    color: var(--muted);
  }
  .mcp-env-block, .mcp-tools-block {
    display: grid;
    gap: 8px;
    min-width: 0;
  }
  .mcp-add-env { height: 28px; padding: 0 10px; }
  .mcp-env-list {
    display: grid;
    gap: 8px;
    min-width: 0;
  }
  .mcp-env-row {
    display: grid;
    grid-template-columns: minmax(0, 1fr) minmax(0, 1.35fr) auto;
    gap: 8px;
    align-items: center;
    min-width: 0;
  }
  .mcp-env-remove { height: 34px; padding: 0 10px; }
  .mcp-inline-alert {
    background: var(--surface-deep);
    border-radius: var(--control-radius);
    box-shadow: var(--shadow-inset-sm);
    padding: 10px 12px;
    font-size: var(--text-meta);
    color: var(--text);
    overflow-wrap: anywhere;
  }
  .mcp-tools-list {
    display: grid;
    background: var(--surface-deep);
    border-radius: var(--control-radius);
    box-shadow: var(--shadow-inset-sm);
    overflow: hidden;
  }
  .mcp-tool-row {
    display: grid;
    grid-template-columns: minmax(0, auto) minmax(0, 1fr);
    align-items: baseline;
    gap: 10px;
    padding: 8px 12px;
    font-size: var(--text-meta);
    min-width: 0;
  }
  .mcp-tool-row + .mcp-tool-row { border-top: 1px solid var(--hairline); }
  .mcp-tool-name {
    font-weight: 600;
    color: var(--text);
    white-space: nowrap;
  }
  .mcp-tool-desc {
    color: var(--muted);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    min-width: 0;
  }

  .ranges { display: grid; grid-template-columns: repeat(auto-fit, minmax(min(100%, 240px), 1fr)); gap: 12px; }
  .slider-box {
    background: var(--surface-inset);
    border-radius: var(--control-radius);
    box-shadow: var(--shadow-inset-md);
    padding: 12px 14px;
    display: flex;
    flex-direction: column;
    gap: 10px;
  }
  output { min-width: 38px; text-align: right; font-variant-numeric: tabular-nums; font-size: var(--text-body); font-weight: 700; }

  button {
    border: 0;
    border-radius: var(--control-radius);
    color: var(--text);
    background: var(--elevated);
    box-shadow: var(--shadow-raise-md);
    font-size: var(--text-meta);
    height: 34px;
    padding: 0 14px;
    font-weight: 600;
    display: inline-flex;
    align-items: center;
    justify-content: center;
  }
  button:hover:enabled { background: var(--selected); }
  button:disabled { opacity: 0.45; cursor: default; }
  .step { width: 28px; height: 28px; padding: 0; border-radius: 7px; flex: none; font-size: var(--text-body); }
  .copy { height: 30px; padding: 0 11px; flex: none; }
  .choices {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 4px;
  }
  .choices button {
    height: 30px;
    padding: 0 10px;
    background: transparent;
    color: var(--muted);
    box-shadow: none;
    border-radius: var(--control-radius);
    font-variant-numeric: tabular-nums;
  }
  .choices button:hover:enabled { background: var(--elevated); color: var(--text); }
  .choices button[aria-pressed=true],
  .choices button[aria-pressed=true]:hover:enabled {
    background: var(--surface-inset);
    color: var(--text);
    box-shadow: var(--shadow-inset-sm);
  }
  .primary { background: var(--text); color: var(--on-primary); font-weight: 700; box-shadow: var(--shadow-primary); }
  .primary:hover:enabled { background: #ffffff; }

  input[type=range] {
    appearance: none;
    flex: 1;
    min-width: 0;
    height: 4px;
    border-radius: 3px;
    background: linear-gradient(to right, var(--text) 0%, var(--text) var(--pct), var(--surface-deep) var(--pct), var(--surface-deep) 100%);
    box-shadow: var(--shadow-inset-sm);
    cursor: pointer;
  }
  input[type=range]:disabled { opacity: 0.45; cursor: default; }
  input[type=range]::-webkit-slider-thumb {
    appearance: none;
    width: 14px;
    height: 14px;
    border-radius: var(--round-radius);
    background: var(--text);
    box-shadow: var(--shadow-knob);
    border: 0;
  }
  input[type=range]::-moz-range-thumb {
    width: 14px;
    height: 14px;
    border-radius: var(--round-radius);
    background: var(--text);
    box-shadow: var(--shadow-knob);
    border: 0;
  }

  [role=switch] {
    width: 38px;
    height: 22px;
    border-radius: var(--switch-radius);
    padding: 3px;
    background: var(--surface-inset);
    box-shadow: var(--shadow-inset-sm);
    justify-content: flex-start;
  }
  [role=switch]:hover:enabled {
    background: var(--elevated);
    box-shadow: var(--shadow-inset-sm);
  }
  [role=switch] span {
    display: block;
    border-radius: var(--round-radius);
    width: 16px;
    height: 16px;
    background: var(--muted);
    box-shadow: var(--shadow-knob);
  }
  [aria-checked=true] {
    background: var(--text);
    box-shadow: var(--shadow-switch-on);
  }
  [aria-checked=true]:hover:enabled {
    background: #ffffff;
    box-shadow: var(--shadow-switch-on);
  }
  [aria-checked=true] span {
    margin-left: auto;
    background: var(--on-primary);
    box-shadow: var(--shadow-knob);
  }

  .api-right { display: flex; align-items: center; flex-wrap: wrap; gap: 8px; min-width: 0; max-width: 100%; }
  .api-val { font-size: var(--text-meta); font-weight: 600; color: var(--text); font-variant-numeric: tabular-nums; overflow-wrap: anywhere; }
  .storage-right { display: flex; align-items: center; gap: 10px; min-width: 0; max-width: 100%; }
  .storage-path { font-size: var(--text-meta); color: var(--muted); overflow-wrap: anywhere; }
  [role=status] { font-size: var(--text-meta); color: var(--muted); }
  .saved::before {
    content: '';
    display: inline-block;
    width: 6px;
    height: 6px;
    margin-right: 7px;
    border-radius: var(--round-radius);
    background: var(--live);
  }

  @media (pointer: coarse) {
    .s-btn,
    .choices button,
    .mcp-chev-btn,
    .mcp-env-remove {
      min-height: 40px;
    }
    .mcp-chev-btn {
      min-width: 36px;
    }
    .mcp-row-main,
    .preset-row-btn {
      min-height: 44px;
    }
  }

  @media (width < 760px) {
    .page { padding: 14px 14px 32px; }
    .page > section, .page > form { padding: 14px; }
    .preset-row-btn {
      grid-template-columns: minmax(0, 1fr) auto;
      grid-template-rows: auto auto;
      row-gap: 3px;
      padding: 9px 10px;
    }
    .preset-name { grid-column: 1; grid-row: 1; }
    .preset-excerpt { grid-column: 1; grid-row: 2; }
    .preset-chevron { grid-column: 2; grid-row: 1 / span 2; }
    .mcp-row-main {
      grid-template-columns: auto minmax(0, 1fr);
      grid-template-rows: auto auto;
      row-gap: 3px;
      column-gap: 8px;
      padding: 9px 6px 9px 10px;
    }
    .mcp-dot { grid-column: 1; grid-row: 1; }
    .mcp-row-main .preset-name { grid-column: 2; grid-row: 1; }
    .mcp-row-main .preset-excerpt { grid-column: 2; grid-row: 2; }
    .mcp-cmd-grid { grid-template-columns: 1fr; }
    .mcp-env-row {
      grid-template-columns: minmax(0, 1fr) auto;
      grid-template-rows: auto auto;
    }
    .mcp-env-row input:first-child { grid-column: 1; grid-row: 1; }
    .mcp-env-remove { grid-column: 2; grid-row: 1; }
    .mcp-env-row input:nth-child(2) { grid-column: 1 / -1; grid-row: 2; }
    .mcp-tool-row {
      grid-template-columns: 1fr;
      gap: 2px;
    }
    .mcp-tool-desc {
      white-space: normal;
      overflow-wrap: anywhere;
    }
  }
</style>
