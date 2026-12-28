<!-- Chat owns the current conversation, its draft, weights switcher, and active reply stream. -->
<script lang="ts">
  import { afterNavigate, beforeNavigate, goto, replaceState } from '$app/navigation';
  import { getContext, onDestroy, onMount, tick } from 'svelte';
  import { HttpError, requestJson } from '$lib/shared/api.js';
  import {
    SHELL_CONTEXT,
    closeNarrowDrawer,
    type ShellSlots
  } from '$lib/shared/shell';
  import { copyText } from '$lib/shared/clipboard';
  import {
    ACCEPT_ATTACHMENTS,
    MAX_ATTACHMENTS_PER_MESSAGE,
    attachmentContentUrl,
    deleteStagedAttachment,
    formatAttachmentBytes,
    formatAttachmentMeta,
    getAttachmentDetail,
    isImageFile,
    normalizeAttachmentFile,
    uploadAttachment,
    validateClientFile,
    type AttachmentDetail,
    type AttachmentKind,
    type AttachmentSummary
  } from '$lib/chat/attachments.js';
  import {
    formatContextNotice,
    readReply,
    type ContextUsage,
    type ToolActivityStatus
  } from '$lib/chat/protocol.js';
  import {
    SEARCH_DEBOUNCE_MS,
    hasSnippet,
    normalizeSearchQuery,
    plainSpans,
    searchConversations,
    type ConversationSearchHit
  } from '$lib/chat/search.js';
  import {
    conversationPromptBody,
    ordered,
    resolvePromptDisplay,
    sortPromptPresets
  } from '$lib/settings/editor.js';
  import { formatMcpToolCount, sortMcpServers } from '$lib/settings/mcp.js';
  import type { McpServerView, PromptPreset } from '$lib/settings/types';
  import { act, catalog, pending as weightPending, unloadActive } from '$lib/weights/monitor';
  import { bytes } from '$lib/weights/format.js';
  import type { Variant } from '$lib/weights/types';
  import ExportPreview from '$lib/chat/ExportPreview.svelte';
  import Reply from '$lib/chat/Reply.svelte';

  type Summary = { id: string; title: string; updated_at: number };
  type WebSource = { title: string; url: string; snippet?: string };
  type ResearchStatus = { phase: string; detail: string };
  type Message = {
    id?: number;
    role: 'user' | 'assistant';
    content: string;
    weights_name?: string | null;
    sources?: WebSource[];
    attachments?: AttachmentSummary[];
    hitOutputLimit?: boolean;
    outputTokens?: number;
  };
  type StagedAttachment =
    | {
        key: string;
        status: 'uploading';
        filename: string;
        sizeBytes: number;
        isImage: boolean;
        previewUrl?: string;
        controller: AbortController;
      }
    | { key: string; status: 'ready'; summary: AttachmentSummary };
  type Conversation = Summary & {
    prompt_preset_id?: string | null;
    system_prompt?: string | null;
    messages: Message[];
  };
  type Settings = {
    active_conversation_id: string | null;
    enable_thinking: boolean;
    enable_web_search?: boolean;
    enable_python?: boolean;
  };
  type Health = { status: string; weights_name: string; error?: string; supports_vision?: boolean };
  type Phase = 'loading' | 'idle' | 'saving' | 'preparing' | 'streaming' | 'failed';
  type SearchState =
    | { status: 'idle' }
    | { status: 'loading'; query: string; previousHits: ConversationSearchHit[] }
    | { status: 'ready'; query: string; hits: ConversationSearchHit[]; truncated: boolean }
    | { status: 'error'; query: string; message: string };

  const shell = getContext<ShellSlots>(SHELL_CONTEXT);

  let phase = $state<Phase>('loading');
  let rows = $state<Summary[]>([]);
  let messages = $state<Message[]>([]);
  let id = $state('');
  let savedSelection: string | null = null;
  let selectionTicket: number | undefined;
  let draft = $state('');
  let filter = $state('');
  let searchState = $state<SearchState>({ status: 'idle' });
  let hoveredId = $state('');
  let rename = $state<string | null>(null);
  let renameTargetId = $state('');
  let error = $state('');
  let health = $state<Health>();
  let think = $state(true);
  let savingThink = $state(false);
  let webSearch = $state(true);
  let savingWebSearch = $state(false);
  let researchStatus = $state<ResearchStatus | null>(null);
  let toolStatus = $state<ToolActivityStatus | null>(null);
  let contextUsage = $state<ContextUsage | null>(null);
  let autoRun = $state(true);
  let savingAuto = $state(false);
  let mcpServers = $state<McpServerView[]>([]);
  let togglingMcp = $state<Record<string, boolean>>({});
  let toolsMenuOpen = $state(false);
  let awayFromBottom = $state(false);
  let weightsMenuOpen = $state(false);
  let unloading = $state(false);
  let presets = $state<PromptPreset[]>([]);
  let promptPresetId = $state<string | null>(null);
  let customSystemPrompt = $state<string | null>(null);
  let promptMenuOpen = $state(false);
  let customPromptOpen = $state(false);
  let customPromptDraft = $state('');
  let savingPrompt = $state(false);
  let editingIndex = $state<number | null>(null);
  let editDraft = $state('');
  let stagedAttachments = $state<StagedAttachment[]>([]);
  let editAttachments = $state<StagedAttachment[]>([]);
  let editOriginalAttachmentIds = $state<string[]>([]);
  let composerPreviewId = $state<string | null>(null);
  let editPreviewId = $state<string | null>(null);
  let threadOpenPreviews = $state<Record<string, boolean>>({});
  let attachmentDetails = $state<Record<string, AttachmentDetail>>({});
  let loadingPreviews = $state<Record<string, boolean>>({});
  let copiedAttachmentId = $state('');
  let dragDepth = $state(0);
  let uploadTarget = $state<'composer' | 'edit'>('composer');
  let lightboxImage = $state<AttachmentSummary | null>(null);
  let lightboxCloseBtn = $state<HTMLButtonElement>();
  let lightboxReturnFocus: HTMLElement | null = null;
  let exportOpen = $state(false);
  let exportReturnFocus: HTMLElement | null = null;
  let activeUpdatedAt = $state(0);

  let prompt = $state<HTMLTextAreaElement>();
  let customPromptInput = $state<HTMLTextAreaElement>();
  let editTextarea = $state<HTMLTextAreaElement>();
  let fileInput = $state<HTMLInputElement>();
  let thread = $state<HTMLElement>();
  let filterInput = $state<HTMLInputElement>();
  let renameInput = $state<HTMLInputElement>();
  let weightsMenuRef = $state<HTMLElement>();
  let promptMenuRef = $state<HTMLElement>();
  let toolsMenuRef = $state<HTMLElement>();
  let session = new AbortController();
  let stream: AbortController | undefined;
  let creation: { action: 'new' | 'send'; key: string } | undefined;
  let pendingFork: { sourceId: string; messageId: number; key: string } | undefined;
  let pendingForkDraft: { id: string; content: string } | undefined;
  let pendingScrollMessageId: number | null = null;
  let searchTimer: ReturnType<typeof setTimeout> | undefined;
  let searchController: AbortController | undefined;
  let searchGen = 0;
  let copyAttachmentTimer: ReturnType<typeof setTimeout> | undefined;
  let uploadSeq = 0;

  let canChangeConversation = $derived(phase === 'idle' || phase === 'streaming');
  let activeTitle = $derived(rows.find(row => row.id === id)?.title ?? 'New chat');
  let canShowExport = $derived(Boolean(id) && messages.length > 0);
  let exportDisabled = $derived(
    phase === 'preparing' || phase === 'streaming' || phase === 'saving' || phase === 'loading'
  );
  let normalizedFilter = $derived(normalizeSearchQuery(filter));
  let searching = $derived(normalizedFilter.length > 0);
  let searchHits = $derived.by(() => {
    if (searchState.status === 'ready') return searchState.hits;
    if (searchState.status === 'loading') return searchState.previousHits;
    return [];
  });
  let downloadedWeights = $derived.by(() => {
    const items: { id: string; label: string; size: string; active: boolean; variant: Variant }[] = [];
    for (const model of $catalog ?? []) {
      for (const variant of model.variants) {
        if (variant.download.state !== 'downloaded') continue;
        const baseSize = variant.download.size_bytes || variant.size_bytes;
        const visionBytes = variant.supports_vision ? (variant.vision_size_bytes ?? 0) : 0;
        const sizeBytes = baseSize + visionBytes;
        const label = [
          model.name,
          variant.quantization.trim(),
          variant.source === 'local' ? 'Local' : '',
          variant.supports_vision ? 'Vision' : ''
        ].filter(Boolean).join(' · ');
        items.push({ id: variant.id, label, size: bytes(sizeBytes), active: variant.active, variant });
      }
    }
    return items;
  });
  let weightsLabel = $derived.by(() => {
    const loaded = health?.weights_name.trim() ?? '';
    if (loaded && health && ['ready', 'loading'].includes(health.status)) {
      if (health.status === 'ready') {
        return health.supports_vision ? `${loaded} · Vision` : loaded;
      }
      return 'Loading ' + loaded + '...';
    }
    return downloadedWeights.length ? 'Select weights' : '';
  });
  let healthError = $derived(health?.status === 'failed' ? (health.error ?? '') : '');
  let emptyCanvas = $derived(
    !messages.length && phase !== 'loading' && phase !== 'failed' && !error && !healthError
  );
  let contextNotice = $derived(formatContextNotice(contextUsage));
  let promptDisplay = $derived(
    resolvePromptDisplay(
      { prompt_preset_id: promptPresetId, system_prompt: customSystemPrompt },
      presets
    )
  );
  let anyToolActive = $derived(
    webSearch || autoRun || mcpServers.some(server => server.enabled)
  );
  let toolsDisabled = $derived(phase === 'loading' || phase === 'failed');
  let promptDisabled = $derived(
    savingPrompt ||
      phase === 'loading' ||
      phase === 'preparing' ||
      phase === 'streaming' ||
      phase === 'failed' ||
      phase === 'saving'
  );
  let composerUploading = $derived(stagedAttachments.some(item => item.status === 'uploading'));
  let composerReadyAttachments = $derived(
    stagedAttachments
      .filter((item): item is Extract<StagedAttachment, { status: 'ready' }> => item.status === 'ready')
      .map(item => item.summary)
  );
  let editUploading = $derived(editAttachments.some(item => item.status === 'uploading'));
  let editReadyAttachments = $derived(
    editAttachments
      .filter((item): item is Extract<StagedAttachment, { status: 'ready' }> => item.status === 'ready')
      .map(item => item.summary)
  );
  let attachDisabled = $derived(
    phase === 'loading' ||
      phase === 'failed' ||
      phase === 'preparing' ||
      phase === 'saving' ||
      stagedAttachments.length >= MAX_ATTACHMENTS_PER_MESSAGE
  );
  let editAttachDisabled = $derived(
    phase !== 'idle' || editAttachments.length >= MAX_ATTACHMENTS_PER_MESSAGE
  );
  let canSend = $derived(
    (Boolean(draft.trim()) || composerReadyAttachments.length > 0) &&
      !composerUploading &&
      phase === 'idle' &&
      !savingThink &&
      !savingWebSearch &&
      !savingAuto &&
      !savingPrompt
  );
  let canSendEdit = $derived(
    (Boolean(editDraft.trim()) || editReadyAttachments.length > 0) &&
      !editUploading &&
      phase === 'idle' &&
      !savingThink &&
      !savingWebSearch &&
      !savingAuto &&
      !savingPrompt
  );
  let draggingFiles = $derived(dragDepth > 0);

  $effect(() => {
    shell.railBody = railBody;
    shell.mobileAction = mobileAction;
    shell.mobileTitle = activeTitle;
  });

  onDestroy(() => {
    clearTimeout(copyAttachmentTimer);
    cancelPendingSearch();
    pendingScrollMessageId = null;
    shell.railBody = null;
    shell.mobileAction = null;
    shell.mobileTitle = '';
    pendingFork = undefined;
    pendingForkDraft = undefined;
  });

  /** Fail clearly when the server omits a required JSON response. */
  async function json<T>(path: `/api/${string}`, options: Parameters<typeof requestJson>[1] = {}): Promise<T> {
    const value = await requestJson<T>(path, options);
    if (value === undefined) throw new Error('Missing server response.');
    return value;
  }

  /** Build the server path for the active or requested conversation. */
  function path(key = id): `/api/conversations/${string}` {
    return `/api/conversations/${encodeURIComponent(key)}`;
  }

  /** Read sidebar titles again after a mutation or terminal stream event. */
  async function refresh(signal: AbortSignal) {
    const list = await json<Summary[]>('/api/conversations', { signal });
    if (!signal.aborted) {
      rows = list;
      const current = list.find(row => row.id === id);
      if (current) activeUpdatedAt = current.updated_at;
      if (list.length === 0 && filter) {
        filter = '';
        resetSearch();
      }
    }
  }

  /** Cancel any queued debounce timer or in-flight search request. */
  function cancelPendingSearch() {
    clearTimeout(searchTimer);
    searchTimer = undefined;
    searchController?.abort();
    searchController = undefined;
  }

  /** Return search UI to the default date-grouped conversation list. */
  function resetSearch() {
    cancelPendingSearch();
    searchGen += 1;
    searchState = { status: 'idle' };
  }

  /** Preserve currently visible hits during incremental search refreshes to avoid empty flicker. */
  function previousSearchHits(): ConversationSearchHit[] {
    if (searchState.status === 'ready') return searchState.hits;
    if (searchState.status === 'loading') return searchState.previousHits;
    return [];
  }

  /** Execute one bounded full-text search immediately, discarding stale or aborted responses. */
  async function runSearchNow(query: string) {
    cancelPendingSearch();
    const normalized = normalizeSearchQuery(query);
    if (!normalized) {
      resetSearch();
      return;
    }
    const controller = new AbortController();
    searchController = controller;
    const gen = ++searchGen;
    searchState = { status: 'loading', query: normalized, previousHits: previousSearchHits() };
    try {
      const response = await searchConversations(normalized, { signal: controller.signal });
      if (gen !== searchGen || controller.signal.aborted) return;
      searchController = undefined;
      searchState = {
        status: 'ready',
        query: response.query,
        hits: response.results,
        truncated: response.truncated
      };
    } catch (e) {
      if (gen !== searchGen || controller.signal.aborted) return;
      searchController = undefined;
      searchState = {
        status: 'error',
        query: normalized,
        message: e instanceof HttpError ? e.message : String(e)
      };
    }
  }

  /** Debounce sidebar search input while preserving prior hits until fresh results arrive. */
  function handleFilterInput() {
    const normalized = normalizeSearchQuery(filter);
    if (!normalized) {
      resetSearch();
      return;
    }
    cancelPendingSearch();
    searchGen += 1;
    searchState = { status: 'loading', query: normalized, previousHits: previousSearchHits() };
    searchTimer = setTimeout(() => {
      searchTimer = undefined;
      void runSearchNow(normalized);
    }, SEARCH_DEBOUNCE_MS);
  }

  /** Clear the sidebar filter, restore date-grouped threads, and move focus predictably. */
  function clearSearch(focus: 'composer' | 'filter') {
    filter = '';
    resetSearch();
    if (focus === 'composer') prompt?.focus();
    else filterInput?.focus();
  }

  /** Re-run the active search quietly after conversation mutations so hits stay in sync. */
  function refreshActiveSearch() {
    const normalized = normalizeSearchQuery(filter);
    if (normalized) void runSearchNow(normalized);
  }

  /** Scroll the loaded thread to center a matched message, returning true when found. */
  async function scrollToMessage(messageId: number): Promise<boolean> {
    await tick();
    if (!thread) return false;
    const target = thread.querySelector<HTMLElement>(`[data-message-id="${messageId}"]`);
    if (!target) return false;
    target.scrollIntoView({ block: 'center' });
    handleThreadScroll();
    return true;
  }

  /** Open a search hit, closing the narrow drawer and scheduling scroll-to-match for message hits. */
  function openSearchHit(hit: ConversationSearchHit, event: MouseEvent) {
    if (event.metaKey || event.ctrlKey || event.shiftKey || event.altKey || event.button !== 0) {
      return;
    }
    closeNarrowDrawer();
    if (hit.match_kind === 'message' && hit.matched_message_id !== null) {
      pendingScrollMessageId = hit.matched_message_id;
      if (hit.conversation.id === id) {
        const targetId = pendingScrollMessageId;
        pendingScrollMessageId = null;
        void scrollToMessage(targetId);
      }
    } else {
      pendingScrollMessageId = null;
      if (hit.conversation.id === id) void scrollDown();
    }
  }

  /** Reuse the ticket after an uncertain outcome. A conflict needs a fresh user action. */
  function select(key: string, signal: AbortSignal, intent: 'navigate' | 'send') {
    return ordered(async () => {
      if (signal.aborted || (intent === 'send' && savedSelection === key)) return;
      if (selectionTicket === undefined) {
        const ticket = await json<number>('/api/settings/selection-tickets', { method: 'POST', signal });
        if (signal.aborted) return;
        selectionTicket = ticket;
      }
      const ticket = selectionTicket;
      try {
        await requestJson('/api/settings', {
          method: 'PATCH', body: { active_conversation_id: key, selection_ticket: ticket }
        });
        if (selectionTicket === ticket) savedSelection = key;
      } catch (err) {
        if (selectionTicket === ticket && err instanceof HttpError && err.status === 409) {
          selectionTicket = undefined;
        }
        throw err;
      }
    });
  }

  /** Release any object URL held for an in-flight local image preview. */
  function revokePreview(item: StagedAttachment) {
    if (item.status === 'uploading' && item.previewUrl) {
      URL.revokeObjectURL(item.previewUrl);
    }
  }

  /** Abort in-flight uploads and soft-delete abandoned unstaged drafts outside `keepIds`. */
  function discardUnstaged(list: StagedAttachment[], keepIds: readonly string[] = []) {
    for (const item of list) {
      if (item.status === 'uploading') {
        revokePreview(item);
        item.controller.abort();
      } else if (!keepIds.includes(item.summary.id)) {
        void deleteStagedAttachment(item.summary.id).catch(() => {});
      }
    }
  }

  /** Cancel old callbacks before loading another route. */
  function leave() {
    session.abort();
    stream?.abort();
    stream = undefined;
    discardUnstaged(stagedAttachments);
    discardUnstaged(editAttachments, editOriginalAttachmentIds);
    stagedAttachments = [];
    editAttachments = [];
    editOriginalAttachmentIds = [];
    composerPreviewId = null;
    editPreviewId = null;
    lightboxImage = null;
    lightboxReturnFocus = null;
    exportOpen = false;
    exportReturnFocus = null;
    threadOpenPreviews = {};
    loadingPreviews = {};
    dragDepth = 0;
    weightsMenuOpen = false;
    promptMenuOpen = false;
    toolsMenuOpen = false;
    customPromptOpen = false;
    exportOpen = false;
    editingIndex = null;
    editDraft = '';
  }
  beforeNavigate(leave);
  afterNavigate(({ to }) => {
    draft = '';
    id = to?.params?.id ?? '';
    void load(id);
  });

  /** Restore the requested thread, the saved selection, or the latest thread. */
  async function load(requested: string, retryDestination?: string) {
    leave();
    creation = undefined;
    pendingFork = undefined;
    if (pendingForkDraft && requested && pendingForkDraft.id !== requested) {
      pendingForkDraft = undefined;
    }
    selectionTicket = undefined;
    session = new AbortController();
    const { signal } = session;
    phase = 'loading';
    error = '';
    messages = [];
    rename = null;
    renameTargetId = '';
    savingThink = false;
    savingWebSearch = false;
    researchStatus = null;
    toolStatus = null;
    contextUsage = null;
    savingAuto = false;
    savingPrompt = false;
    unloading = false;
    awayFromBottom = false;
    try {
      const [settings, loadedPresets, loadedMcp] = await Promise.all([
        ordered(() => json<Settings>('/api/settings', { signal })),
        requestJson<PromptPreset[]>('/api/prompt-presets', { signal })
          .then(list => (Array.isArray(list) ? sortPromptPresets(list) : []))
          .catch(() => [] as PromptPreset[]),
        requestJson<McpServerView[]>('/api/mcp-servers', { signal })
          .then(list => (Array.isArray(list) ? sortMcpServers(list) : []))
          .catch(() => [] as McpServerView[]),
        refresh(signal)
      ]);
      if (signal.aborted) return;
      presets = loadedPresets;
      mcpServers = loadedMcp;
      think = settings.enable_thinking;
      webSearch = settings.enable_web_search ?? true;
      autoRun = settings.enable_python ?? true;
      savedSelection = settings.active_conversation_id;
      const match = rows.find(row => row.id === (requested || settings.active_conversation_id));
      const row = match ?? (requested ? undefined : rows[0]);
      const detail = row ? await json<Conversation>(path(row.id), { signal }) : undefined;
      if (signal.aborted) return;

      // Keep the live draft until the destination is known, including across failed retries.
      const key = detail?.id ?? '';
      if (retryDestination !== undefined && key !== retryDestination) draft = '';
      id = key;
      if (detail) {
        messages = detail.messages;
        activeUpdatedAt = detail.updated_at;
        promptPresetId = detail.prompt_preset_id ?? null;
        customSystemPrompt = detail.system_prompt ?? null;
        if (!requested) replaceState('/chat/' + encodeURIComponent(key), {});
        if (requested || settings.active_conversation_id !== key) await select(key, signal, 'navigate');
      } else {
        activeUpdatedAt = 0;
        if (retryDestination === undefined || key !== retryDestination) {
          promptPresetId = null;
          customSystemPrompt = null;
        }
        if (requested) {
          replaceState('/chat', {});
          error = 'Conversation not found.';
        }
      }
      if (!signal.aborted) {
        const forkedDraft = pendingForkDraft?.id === key ? pendingForkDraft.content : undefined;
        pendingForkDraft = undefined;
        if (forkedDraft !== undefined) draft = forkedDraft;
        const scrollTargetId = pendingScrollMessageId;
        pendingScrollMessageId = null;
        phase = 'idle';
        await tick();
        if (prompt) {
          prompt.focus({ preventScroll: true });
          if (forkedDraft !== undefined) {
            const end = prompt.value.length;
            prompt.setSelectionRange(end, end);
          }
        }
        if (scrollTargetId === null || !(await scrollToMessage(scrollTargetId))) {
          await scrollDown();
        }
      }
    } catch (e) {
      if (!signal.aborted) { error = String(e); phase = 'failed'; }
    }
  }

  /** Poll active weights readiness until the chat screen closes. */
  let pollNow: (() => void) | undefined;
  let switchTimer: ReturnType<typeof setTimeout> | undefined;
  onMount(() => {
    const control = new AbortController();
    let timer: ReturnType<typeof setTimeout>;
    async function poll() {
      clearTimeout(timer);
      try {
        const value = await json<Health>('/api/weights/status', { signal: control.signal });
        if (!control.signal.aborted) health = value;
      } catch (e) {
        if (!control.signal.aborted) health = { status: 'failed', weights_name: '', error: String(e) };
      }
      if (!control.signal.aborted) timer = setTimeout(poll, 2000);
    }
    pollNow = () => void poll();
    void poll();
    return () => {
      leave();
      control.abort();
      clearTimeout(timer);
      clearTimeout(switchTimer);
      pollNow = undefined;
    };
  });

  /** Group saved threads by local calendar date. */
  function bucket(time: number) {
    const today = new Date();
    today.setHours(0, 0, 0, 0);
    if (time >= +today) return 'Today';
    today.setDate(today.getDate() - 1);
    return time >= +today ? 'Yesterday' : 'Earlier';
  }

  /** Generate a 128-bit hex idempotency key for conversation creation and fork retries. */
  function randomKey() {
    const bytesBuf = crypto.getRandomValues(new Uint8Array(16));
    return Array.from(bytesBuf, b => b.toString(16).padStart(2, '0')).join('');
  }

  /** Keep the same key when the server commits a creation but its response is lost. */
  async function create(action: 'new' | 'send', signal: AbortSignal) {
    if (creation?.action !== action) {
      creation = { action, key: randomKey() };
    }
    const body =
      action === 'send'
        ? conversationPromptBody(
            { prompt_preset_id: promptPresetId, system_prompt: customSystemPrompt },
            'create'
          )
        : {};
    const conv = await json<Conversation>('/api/conversations', {
      method: 'POST', headers: { 'Idempotency-Key': creation.key }, body, signal
    });
    if (!signal.aborted) creation = undefined;
    return conv;
  }

  /** Apply Default, a saved preset, or a custom system prompt to the active or pending chat. */
  async function applyConversationPrompt(next: {
    prompt_preset_id: string | null;
    system_prompt: string | null;
  }) {
    if (promptDisabled) return;
    const normalizedPresetId = next.prompt_preset_id?.trim() || null;
    const normalizedCustom = normalizedPresetId ? null : (next.system_prompt?.trim() || null);
    if (!id) {
      promptPresetId = normalizedPresetId;
      customSystemPrompt = normalizedCustom;
      promptMenuOpen = false;
      customPromptOpen = false;
      if (editingIndex !== null) editTextarea?.focus();
      else prompt?.focus();
      return;
    }

    const { signal } = session;
    savingPrompt = true;
    error = '';
    try {
      const updated = await json<Conversation>(path(), {
        method: 'PATCH',
        body: conversationPromptBody(
          { prompt_preset_id: normalizedPresetId, system_prompt: normalizedCustom },
          'patch'
        ),
        signal
      });
      if (signal.aborted) return;
      promptPresetId = updated.prompt_preset_id ?? null;
      customSystemPrompt = updated.system_prompt ?? null;
      promptMenuOpen = false;
      customPromptOpen = false;
      void refresh(signal).catch(() => {});
      if (editingIndex !== null) editTextarea?.focus();
      else prompt?.focus();
    } catch (e) {
      if (!signal.aborted) error = String(e);
    } finally {
      if (!signal.aborted) savingPrompt = false;
    }
  }

  /** Toggle the inline custom prompt textarea inside the prompt popover. */
  async function toggleCustomPromptEditor() {
    if (promptDisabled) return;
    customPromptOpen = !customPromptOpen;
    if (customPromptOpen) {
      customPromptDraft = customSystemPrompt ?? '';
      await tick();
      customPromptInput?.focus();
    }
  }

  /** Fork the active thread from `message`, prefilling the composer when forking a user prompt. */
  async function forkFrom(message: Message) {
    if (
      phase !== 'idle' ||
      savingThink ||
      savingWebSearch ||
      savingAuto ||
      savingPrompt ||
      !id ||
      message.id === undefined
    ) {
      return;
    }
    const { signal } = session;
    if (pendingFork?.sourceId !== id || pendingFork.messageId !== message.id) {
      pendingFork = { sourceId: id, messageId: message.id, key: randomKey() };
    }
    const { key } = pendingFork;
    phase = 'saving';
    error = '';
    weightsMenuOpen = false;
    promptMenuOpen = false;
    toolsMenuOpen = false;
    customPromptOpen = false;
    exportOpen = false;
    editingIndex = null;
    editDraft = '';
    try {
      const fork = await json<Conversation>(`${path()}/fork`, {
        method: 'POST',
        headers: { 'Idempotency-Key': key },
        body: { message_id: message.id },
        signal
      });
      if (signal.aborted) return;
      pendingFork = undefined;
      pendingForkDraft =
        message.role === 'user' ? { id: fork.id, content: message.content } : undefined;
      pendingScrollMessageId = null;
      refreshActiveSearch();
      closeNarrowDrawer();
      await goto('/chat/' + encodeURIComponent(fork.id));
    } catch (e) {
      if (!signal.aborted) {
        pendingForkDraft = undefined;
        error = String(e);
      }
    } finally {
      if (!signal.aborted) phase = 'idle';
    }
  }

  /** Open the quiet dark image lightbox and move focus onto its close button. */
  async function openLightbox(summary: AttachmentSummary, trigger?: HTMLElement | null) {
    lightboxReturnFocus = trigger ?? (document.activeElement as HTMLElement | null);
    lightboxImage = summary;
    await tick();
    lightboxCloseBtn?.focus();
  }

  /** Close the image lightbox and restore focus to the element that opened it. */
  function closeLightbox() {
    const returnTo = lightboxReturnFocus;
    lightboxImage = null;
    lightboxReturnFocus = null;
    if (returnTo && returnTo.isConnected) returnTo.focus();
  }

  /** Open the Option 1 rendered export dialog for the active saved conversation. */
  function openExport(trigger?: HTMLElement | null) {
    if (!canShowExport || exportDisabled) return;
    exportReturnFocus = trigger ?? (document.activeElement as HTMLElement | null);
    weightsMenuOpen = false;
    promptMenuOpen = false;
    toolsMenuOpen = false;
    customPromptOpen = false;
    exportOpen = true;
  }

  /** Close the export dialog and restore focus to its trigger control. */
  function closeExport() {
    const returnTo = exportReturnFocus;
    exportOpen = false;
    exportReturnFocus = null;
    if (returnTo && returnTo.isConnected) returnTo.focus();
  }

  /** Sum byte sizes of uploading and ready images in a staged attachment list. */
  function stagedImageBytes(list: StagedAttachment[]): number {
    let total = 0;
    for (const item of list) {
      if (item.status === 'uploading') {
        if (item.isImage) total += item.sizeBytes;
      } else if (item.summary.kind === 'image') {
        total += item.summary.size_bytes;
      }
    }
    return total;
  }

  /** Open the hidden file picker for either the main composer or the active inline edit card. */
  function openFilePicker(target: 'composer' | 'edit') {
    if (target === 'composer' ? attachDisabled : editAttachDisabled) return;
    uploadTarget = target;
    fileInput?.click();
  }

  /** Validate and upload selected, dropped, or pasted files into the composer or edit tray. */
  function enqueueFiles(files: FileList | File[], target: 'composer' | 'edit') {
    const incoming = Array.from(files);
    if (!incoming.length) return;
    const { signal: sessionSignal } = session;
    let firstError = '';
    const getList = () => (target === 'composer' ? stagedAttachments : editAttachments);
    const setList = (next: StagedAttachment[]) => {
      if (target === 'composer') stagedAttachments = next;
      else editAttachments = next;
    };

    for (const rawFile of incoming) {
      const file = normalizeAttachmentFile(rawFile);
      const current = getList();
      const validationError = validateClientFile(file, current.length, stagedImageBytes(current));
      if (validationError) {
        if (!firstError) firstError = validationError;
        continue;
      }

      const key = `upload-${++uploadSeq}`;
      const controller = new AbortController();
      const isImage = isImageFile(file);
      const previewUrl = isImage ? URL.createObjectURL(file) : undefined;
      setList([
        ...current,
        { key, status: 'uploading', filename: file.name, sizeBytes: file.size, isImage, previewUrl, controller }
      ]);

      void uploadAttachment(file, controller.signal)
        .then(summary => {
          if (previewUrl) URL.revokeObjectURL(previewUrl);
          if (controller.signal.aborted || sessionSignal.aborted) {
            void deleteStagedAttachment(summary.id).catch(() => {});
            return;
          }
          const latest = getList();
          const idx = latest.findIndex(item => item.key === key);
          if (idx === -1) {
            void deleteStagedAttachment(summary.id).catch(() => {});
            return;
          }
          const updated = latest.slice();
          updated[idx] = { key: summary.id, status: 'ready', summary };
          setList(updated);
        })
        .catch(err => {
          if (previewUrl) URL.revokeObjectURL(previewUrl);
          if (controller.signal.aborted || sessionSignal.aborted) return;
          setList(getList().filter(item => item.key !== key));
          error = err instanceof HttpError ? err.message : String(err);
        });
    }

    if (firstError) error = firstError;
    else error = '';
  }

  /** Handle files picked from the hidden `<input type="file">` control. */
  function handleFileInputChange(event: Event) {
    const input = event.currentTarget as HTMLInputElement;
    if (input.files?.length) {
      enqueueFiles(input.files, uploadTarget);
    }
    input.value = '';
  }

  /** Remove an uploading or ready attachment chip or image tile from the composer or inline edit tray. */
  function removeAttachment(key: string, target: 'composer' | 'edit') {
    const list = target === 'composer' ? stagedAttachments : editAttachments;
    const item = list.find(entry => entry.key === key);
    if (!item) return;

    if (item.status === 'uploading') {
      revokePreview(item);
      item.controller.abort();
    } else {
      const attId = item.summary.id;
      if (target === 'composer' && composerPreviewId === attId) composerPreviewId = null;
      if (target === 'edit' && editPreviewId === attId) editPreviewId = null;
      if (lightboxImage?.id === attId) closeLightbox();
      const isOriginalBound =
        target === 'edit' && editOriginalAttachmentIds.includes(attId);
      if (!isOriginalBound) {
        void deleteStagedAttachment(attId).catch(() => {});
      }
    }

    const next = list.filter(entry => entry.key !== key);
    if (target === 'composer') stagedAttachments = next;
    else editAttachments = next;
  }

  /** Fetch and toggle an inline read-only text preview for a composer, edit, or thread attachment. */
  async function toggleAttachmentPreview(
    summary: AttachmentSummary,
    scope: 'composer' | 'edit' | 'thread'
  ) {
    const attId = summary.id;
    let opening = false;
    if (scope === 'composer') {
      opening = composerPreviewId !== attId;
      composerPreviewId = opening ? attId : null;
    } else if (scope === 'edit') {
      opening = editPreviewId !== attId;
      editPreviewId = opening ? attId : null;
    } else {
      opening = !threadOpenPreviews[attId];
      threadOpenPreviews[attId] = opening;
    }

    if (!opening || attachmentDetails[attId] || loadingPreviews[attId]) return;
    const { signal } = session;
    loadingPreviews[attId] = true;
    try {
      const detail = await getAttachmentDetail(attId, signal);
      if (!signal.aborted) attachmentDetails[attId] = detail;
    } catch (e) {
      if (!signal.aborted) error = e instanceof HttpError ? e.message : String(e);
    } finally {
      if (!signal.aborted) delete loadingPreviews[attId];
    }
  }

  /** Copy extracted attachment text from an open read-only preview panel. */
  async function copyAttachmentText(attId: string, text: string) {
    if (!(await copyText(text))) return;
    copiedAttachmentId = attId;
    clearTimeout(copyAttachmentTimer);
    copyAttachmentTimer = setTimeout(() => { copiedAttachmentId = ''; }, 1500);
  }

  /** Return true when a drag event carries local files from the OS. */
  function hasDraggedFiles(event: DragEvent) {
    const types = event.dataTransfer?.types;
    return Boolean(types && Array.from(types).includes('Files'));
  }

  function handleDragEnter(event: DragEvent) {
    if (!hasDraggedFiles(event)) return;
    event.preventDefault();
    dragDepth += 1;
  }

  function handleDragOver(event: DragEvent) {
    if (!hasDraggedFiles(event)) return;
    event.preventDefault();
    if (event.dataTransfer) event.dataTransfer.dropEffect = 'copy';
  }

  function handleDragLeave(event: DragEvent) {
    if (!hasDraggedFiles(event)) return;
    event.preventDefault();
    dragDepth = Math.max(0, dragDepth - 1);
  }

  function handleDrop(event: DragEvent) {
    if (!hasDraggedFiles(event)) return;
    event.preventDefault();
    dragDepth = 0;
    const files = event.dataTransfer?.files;
    if (files?.length) {
      enqueueFiles(files, editingIndex !== null ? 'edit' : 'composer');
    }
  }

  /** Intercept clipboard pastes containing local files while leaving plain text paste untouched. */
  function handlePaste(event: ClipboardEvent, target: 'composer' | 'edit') {
    const data = event.clipboardData;
    if (!data) return;
    let files: File[] = [];
    if (data.files?.length) {
      files = Array.from(data.files);
    } else if (data.items?.length) {
      for (const item of Array.from(data.items)) {
        if (item.kind === 'file') {
          const file = item.getAsFile();
          if (file) files.push(file);
        }
      }
    }
    if (!files.length) return;
    event.preventDefault();
    enqueueFiles(files, target);
  }

  /** Create, rename, or delete a thread and restore the corresponding route. */
  async function change(action: 'new' | 'rename' | 'delete', targetId = id) {
    if (!canChangeConversation) return;
    const { signal } = session;
    if (action === 'rename' && !rename?.trim()) { rename = null; renameTargetId = ''; return; }
    const affectsActive = action === 'new' || targetId === id;
    if (affectsActive) {
      stream?.abort();
      stream = undefined;
    }
    phase = 'saving';
    error = '';
    promptMenuOpen = false;
    customPromptOpen = false;
    exportOpen = false;
    editingIndex = null;
    editDraft = '';
    try {
      if (action === 'new') {
        pendingScrollMessageId = null;
        const conv = await create('new', signal);
        if (!signal.aborted) { closeNarrowDrawer(); await goto('/chat/' + encodeURIComponent(conv.id)); }
      } else if (action === 'delete') {
        await requestJson(path(targetId), { method: 'DELETE', signal });
        if (!signal.aborted) {
          if (targetId === id) {
            pendingScrollMessageId = null;
            closeNarrowDrawer();
            await goto('/chat');
          } else {
            await refresh(signal);
          }
          refreshActiveSearch();
        }
      } else {
        await requestJson(path(targetId), { method: 'PATCH', body: { title: rename!.trim() }, signal });
        await refresh(signal);
        refreshActiveSearch();
        if (!signal.aborted) { rename = null; renameTargetId = ''; prompt?.focus(); }
      }
    } catch (e) { if (!signal.aborted) error = String(e); }
    finally { if (!signal.aborted) phase = 'idle'; }
  }

  /** Persist only the Think preference and keep its control locked during the write. */
  async function toggleThink() {
    if (savingThink) return;
    const { signal } = session;
    savingThink = true;
    try {
      const enabled = !think;
      const saved = await ordered(() => json<Settings>('/api/settings', {
        method: 'PATCH', body: { enable_thinking: enabled }
      }));
      if (!signal.aborted) think = saved.enable_thinking;
    } catch (e) { if (!signal.aborted) error = String(e); }
    finally { if (!signal.aborted) savingThink = false; }
  }

  /** Persist only the Web research preference and keep its control locked during the write. */
  async function toggleWebSearch() {
    if (savingWebSearch) return;
    const { signal } = session;
    savingWebSearch = true;
    try {
      const enabled = !webSearch;
      const saved = await ordered(() => json<Settings>('/api/settings', {
        method: 'PATCH', body: { enable_web_search: enabled }
      }));
      if (!signal.aborted) webSearch = Boolean(saved.enable_web_search);
    } catch (e) { if (!signal.aborted) error = String(e); }
    finally { if (!signal.aborted) savingWebSearch = false; }
  }

  /** Persist only the Python execution preference and keep its control locked during the write. */
  async function toggleAuto() {
    if (savingAuto) return;
    const { signal } = session;
    savingAuto = true;
    try {
      const enabled = !autoRun;
      const saved = await ordered(() => json<Settings>('/api/settings', {
        method: 'PATCH', body: { enable_python: enabled }
      }));
      if (!signal.aborted) autoRun = saved.enable_python ?? enabled;
    } catch (e) { if (!signal.aborted) error = String(e); }
    finally { if (!signal.aborted) savingAuto = false; }
  }

  /** Toggle one configured MCP server's enabled state from the Chat Tools menu. */
  async function toggleChatMcpServer(server: McpServerView) {
    if (togglingMcp[server.id]) return;
    const { signal } = session;
    togglingMcp = { ...togglingMcp, [server.id]: true };
    try {
      const updated = await json<McpServerView>(
        `/api/mcp-servers/${encodeURIComponent(server.id)}`,
        { method: 'PATCH', body: { enabled: !server.enabled }, signal }
      );
      if (!signal.aborted) {
        mcpServers = sortMcpServers(mcpServers.map(item => (item.id === updated.id ? updated : item)));
      }
    } catch (e) {
      if (!signal.aborted) error = String(e);
    } finally {
      if (!signal.aborted) {
        const next = { ...togglingMcp };
        delete next[server.id];
        togglingMcp = next;
      }
    }
  }

  /** Switch active weights in-place via the shared catalog queue and refresh status. */
  function switchWeight(variant: Variant) {
    weightsMenuOpen = false;
    if (!variant.active) {
      void act('load', variant).finally(() => pollNow?.());
      clearTimeout(switchTimer);
      switchTimer = setTimeout(() => pollNow?.(), 250);
    }
    if (editingIndex !== null) editTextarea?.focus();
    else prompt?.focus();
  }

  /** Unload active weights via the shared catalog queue and refresh status immediately. */
  async function unloadWeight() {
    if (unloading || phase === 'preparing' || phase === 'streaming') return;
    const { signal } = session;
    weightsMenuOpen = false;
    unloading = true;
    error = '';
    try {
      await unloadActive();
    } catch (e) {
      if (!signal.aborted) error = String(e);
    } finally {
      if (!signal.aborted) {
        unloading = false;
        pollNow?.();
        if (editingIndex !== null) editTextarea?.focus();
        else prompt?.focus();
      }
    }
  }

  /** Track whether the reader scrolled up from the latest message. */
  function handleThreadScroll() {
    if (!thread) return;
    awayFromBottom = thread.scrollHeight - thread.scrollTop - thread.clientHeight > 120;
  }

  /** Follow the newest turn after Svelte updates the thread. */
  async function scrollDown() {
    await tick();
    if (!thread) return;
    thread.scrollTop = thread.scrollHeight;
    awayFromBottom = false;
  }

  /** Release a pending send immediately. Dispatched turns finish through stream cleanup. */
  function stop() {
    stream?.abort();
    if (phase !== 'preparing') return;
    stream = undefined;
    phase = 'idle';
    if (editingIndex !== null) editTextarea?.focus();
    else prompt?.focus();
  }

  /** Focus the active inline edit textarea and move the caret to the end of its text. */
  async function focusEditTextarea() {
    await tick();
    if (!editTextarea) return;
    editTextarea.focus();
    const end = editTextarea.value.length;
    editTextarea.setSelectionRange(end, end);
  }

  /** Open the Option A inline edit card for a persisted user turn. */
  async function startEdit(index: number) {
    if (phase !== 'idle' || savingThink || savingWebSearch || savingAuto || savingPrompt) return;
    const target = messages[index];
    if (!target || target.role !== 'user' || target.id === undefined) return;
    discardUnstaged(editAttachments, editOriginalAttachmentIds);
    const existing = target.attachments ?? [];
    editingIndex = index;
    editDraft = target.content;
    editAttachments = existing.map(summary => ({ key: summary.id, status: 'ready', summary }));
    editOriginalAttachmentIds = existing.map(summary => summary.id);
    editPreviewId = null;
    error = '';
    await focusEditTextarea();
  }

  /** Close the inline edit card without changing history and return focus to the composer. */
  function cancelEdit() {
    if (phase === 'preparing') return;
    discardUnstaged(editAttachments, editOriginalAttachmentIds);
    editingIndex = null;
    editDraft = '';
    editAttachments = [];
    editOriginalAttachmentIds = [];
    editPreviewId = null;
    prompt?.focus();
  }

  /** Stream one SSE reply into `messages[targetIndex]`, updating research/tool status and scroll position. */
  async function streamInto(
    response: Response,
    targetIndex: number,
    replySignal: AbortSignal,
    sessionSignal: AbortSignal
  ) {
    await readReply(
      response,
      token => {
        if (replySignal.aborted || sessionSignal.aborted) return;
        researchStatus = null;
        toolStatus = null;
        const follow = !thread || thread.scrollHeight - thread.scrollTop - thread.clientHeight < 60;
        messages[targetIndex].content += token;
        if (follow) void scrollDown();
      },
      event => {
        if (replySignal.aborted || sessionSignal.aborted) return;
        if (event.type === 'status') {
          toolStatus = null;
          researchStatus = event.status;
        } else if (event.type === 'sources') {
          researchStatus = null;
          toolStatus = null;
          messages[targetIndex].sources = event.sources;
        }
        const follow = !thread || thread.scrollHeight - thread.scrollTop - thread.clientHeight < 60;
        if (follow) void scrollDown();
      },
      usage => {
        if (replySignal.aborted || sessionSignal.aborted) return;
        contextUsage = usage;
        messages[targetIndex].hitOutputLimit = usage.hit_output_limit;
        messages[targetIndex].outputTokens = usage.output_tokens;
      },
      status => {
        if (replySignal.aborted || sessionSignal.aborted) return;
        researchStatus = null;
        toolStatus = status;
        const follow = !thread || thread.scrollHeight - thread.scrollTop - thread.clientHeight < 60;
        if (follow) void scrollDown();
      }
    );
  }

  /** Sync persisted IDs onto the newest tail messages in place without remounting Reply. */
  async function syncTailMessageIds(
    tailCount: number,
    excludedMaxId: number | undefined,
    signal: AbortSignal
  ) {
    try {
      const detail = await json<Conversation>(path(), { signal });
      if (signal.aborted || !Array.isArray(detail.messages)) return;
      if (detail.messages.length !== messages.length || detail.messages.length < tailCount) return;
      const start = messages.length - tailCount;
      for (let idx = start; idx < messages.length; idx++) {
        const saved = detail.messages[idx];
        const current = messages[idx];
        if (
          saved?.id === undefined ||
          saved.role !== current?.role ||
          (saved.role === 'user' && saved.content !== current.content) ||
          (excludedMaxId !== undefined && saved.id <= excludedMaxId)
        ) {
          return;
        }
      }
      for (let idx = start; idx < messages.length; idx++) {
        messages[idx].id = detail.messages[idx].id;
        messages[idx].weights_name = detail.messages[idx].weights_name;
        messages[idx].attachments = detail.messages[idx].attachments;
      }
      activeUpdatedAt = detail.updated_at;
    } catch {
      // Leave ids unset when syncing fails so later actions stay safely gated or fall back cleanly.
    }
  }

  /** Show the user turn immediately and accept tokens only for this session. */
  async function send() {
    const originalDraft = draft;
    const content = draft.trim();
    const outgoingAttachments = composerReadyAttachments.slice();
    const outgoingIds = outgoingAttachments.map(att => att.id);
    if (
      (!content && !outgoingIds.length) ||
      composerUploading ||
      phase !== 'idle' ||
      savingThink ||
      savingWebSearch ||
      savingAuto ||
      savingPrompt
    ) {
      return;
    }
    const { signal } = session;
    const reply = new AbortController();
    const previousLastId = messages.at(-1)?.id;
    let rejectedBeforePersist = false;
    stream = reply;
    phase = 'preparing';
    error = '';
    researchStatus = null;
    toolStatus = null;
    weightsMenuOpen = false;
    promptMenuOpen = false;
    toolsMenuOpen = false;
    customPromptOpen = false;
    exportOpen = false;
    editingIndex = null;
    editDraft = '';
    try {
      if (!id) {
        const conv = await create('send', reply.signal);
        if (reply.signal.aborted) return;
        id = conv.id;
        promptPresetId = conv.prompt_preset_id ?? null;
        customSystemPrompt = conv.system_prompt ?? null;
        rows = [conv, ...rows.filter(row => row.id !== conv.id)];
        replaceState('/chat/' + encodeURIComponent(id), {});
      }
      await select(id, reply.signal, 'send');
      if (reply.signal.aborted) return;
      // Commit the draft and staged attachments to the visible thread only when dispatch starts.
      phase = 'streaming';
      draft = '';
      stagedAttachments = [];
      composerPreviewId = null;
      messages.push(
        {
          role: 'user',
          content,
          ...(outgoingAttachments.length ? { attachments: outgoingAttachments } : {})
        },
        { role: 'assistant', content: '', sources: [] }
      );
      const targetIndex = messages.length - 1;
      void scrollDown();
      const body: { content: string; attachment_ids?: string[] } = { content };
      if (outgoingIds.length) body.attachment_ids = outgoingIds;
      const response = await fetch(path() + '/messages', {
        method: 'POST', headers: { 'Content-Type': 'application/json', Accept: 'text/event-stream' },
        body: JSON.stringify(body), signal: reply.signal
      });
      if (!response.ok) {
        // Server rejects invalid or unsupported turns before persisting; restore draft and staged files.
        const errText = (await response.text()).trim() || response.statusText || `HTTP ${response.status}`;
        rejectedBeforePersist = true;
        messages.splice(targetIndex - 1, 2);
        draft = originalDraft;
        stagedAttachments = outgoingAttachments.map(summary => ({
          key: summary.id,
          status: 'ready',
          summary
        }));
        throw new HttpError(response.status, errText);
      }
      await streamInto(response, targetIndex, reply.signal, signal);
    } catch (e) {
      if (!reply.signal.aborted && !signal.aborted) {
        error = e instanceof HttpError ? e.message : String(e);
      }
    }
    finally {
      if (!signal.aborted && stream === reply) {
        researchStatus = null;
        toolStatus = null;
        if (phase === 'streaming' && !rejectedBeforePersist) {
          const hadReply = Boolean(messages.at(-1)?.content.trim());
          if (!hadReply) messages.pop();
          try { await refresh(signal); } catch (e) { if (!signal.aborted) error = String(e); }
          if (!signal.aborted) {
            refreshActiveSearch();
            await syncTailMessageIds(hadReply ? 2 : 1, previousLastId, signal);
          }
        }
        if (!signal.aborted && stream === reply) { stream = undefined; phase = 'idle'; prompt?.focus(); }
      }
    }
  }

  /** Stream a fresh replacement for the latest assistant reply, keeping the prior reply until tokens arrive. */
  async function regenerate() {
    const lastIndex = messages.length - 1;
    if (
      phase !== 'idle' ||
      savingThink ||
      savingWebSearch ||
      savingAuto ||
      savingPrompt ||
      !id ||
      lastIndex < 1 ||
      messages[lastIndex]?.role !== 'assistant' ||
      messages[lastIndex - 1]?.role !== 'user'
    ) {
      return;
    }
    const { signal } = session;
    const reply = new AbortController();
    const previous = messages[lastIndex];
    const previousContextUsage = contextUsage;
    let replaced = false;
    let completed = false;
    stream = reply;
    phase = 'preparing';
    error = '';
    researchStatus = null;
    toolStatus = null;
    weightsMenuOpen = false;
    promptMenuOpen = false;
    toolsMenuOpen = false;
    customPromptOpen = false;
    exportOpen = false;
    editingIndex = null;
    editDraft = '';
    try {
      await select(id, reply.signal, 'send');
      if (reply.signal.aborted) return;
      // Swap in a fresh object identity so Reply remounts, aborts sandbox runs, and resets disclosures.
      phase = 'streaming';
      replaced = true;
      messages[lastIndex] = { role: 'assistant', content: '', sources: [] };
      void scrollDown();
      const body = previous.id !== undefined ? { expected_message_id: previous.id } : {};
      const response = await fetch(path() + '/regenerate', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json', Accept: 'text/event-stream' },
        body: JSON.stringify(body),
        signal: reply.signal
      });
      await streamInto(response, lastIndex, reply.signal, signal);
      completed = true;
    } catch (e) { if (!reply.signal.aborted && !signal.aborted) error = String(e); }
    finally {
      if (!signal.aborted && stream === reply) {
        researchStatus = null;
        toolStatus = null;
        if (replaced) {
          if (!messages[lastIndex]?.content.trim()) {
            // Preserve the previous reply when stopped or errored before the first token.
            messages[lastIndex] = previous;
            contextUsage = previousContextUsage;
          } else {
            try { await refresh(signal); } catch (e) { if (!signal.aborted) error = String(e); }
            if (!signal.aborted && (completed || reply.signal.aborted)) {
              refreshActiveSearch();
              await syncTailMessageIds(1, previous.id, signal);
            }
          }
        }
        if (!signal.aborted && stream === reply) { stream = undefined; phase = 'idle'; prompt?.focus(); }
      }
    }
  }

  /** Edit a past user prompt in place and stream a fresh reply, restoring prior turns on pre-token stop or error. */
  async function editAndResend(targetIndex: number) {
    const editedText = editDraft.trim();
    const target = messages[targetIndex];
    const nextEditAttachments = editReadyAttachments.slice();
    const nextEditIds = nextEditAttachments.map(att => att.id);
    const prevOriginalIds = editOriginalAttachmentIds.slice();
    const sendAttachmentIds = prevOriginalIds.length > 0 || nextEditIds.length > 0;
    if (
      (!editedText && !nextEditIds.length) ||
      editUploading ||
      phase !== 'idle' ||
      savingThink ||
      savingWebSearch ||
      savingAuto ||
      savingPrompt ||
      !id ||
      editingIndex !== targetIndex ||
      !target ||
      target.role !== 'user' ||
      target.id === undefined
    ) {
      return;
    }
    const { signal } = session;
    const reply = new AbortController();
    const previousMessages = messages.slice();
    const previousContextUsage = contextUsage;
    const previousLastId = previousMessages.at(-1)?.id;
    let replaced = false;
    let completed = false;
    stream = reply;
    phase = 'preparing';
    error = '';
    researchStatus = null;
    toolStatus = null;
    weightsMenuOpen = false;
    promptMenuOpen = false;
    toolsMenuOpen = false;
    customPromptOpen = false;
    try {
      await select(id, reply.signal, 'send');
      if (reply.signal.aborted) return;
      // Truncate downstream turns and mount the edited user + blank assistant pair on dispatch.
      phase = 'streaming';
      replaced = true;
      editingIndex = null;
      editDraft = '';
      editAttachments = [];
      editOriginalAttachmentIds = [];
      editPreviewId = null;
      messages = [
        ...previousMessages.slice(0, targetIndex),
        {
          role: 'user',
          content: editedText,
          ...(nextEditAttachments.length ? { attachments: nextEditAttachments } : {})
        },
        { role: 'assistant', content: '', sources: [] }
      ];
      const assistantIndex = messages.length - 1;
      void scrollDown();
      const body: {
        content: string;
        expected_last_message_id?: number;
        attachment_ids?: string[];
      } = { content: editedText };
      if (previousLastId !== undefined) body.expected_last_message_id = previousLastId;
      if (sendAttachmentIds) body.attachment_ids = nextEditIds;
      const response = await fetch(
        `${path()}/messages/${encodeURIComponent(String(target.id))}/edit`,
        {
          method: 'POST',
          headers: { 'Content-Type': 'application/json', Accept: 'text/event-stream' },
          body: JSON.stringify(body),
          signal: reply.signal
        }
      );
      await streamInto(response, assistantIndex, reply.signal, signal);
      completed = true;
    } catch (e) { if (!reply.signal.aborted && !signal.aborted) error = String(e); }
    finally {
      if (!signal.aborted && stream === reply) {
        researchStatus = null;
        toolStatus = null;
        let reopenEditor = false;
        if (replaced) {
          const hadTokens = Boolean(messages.at(-1)?.content.trim());
          if (!hadTokens) {
            // Preserve prior messages and reopen the inline editor with the draft and attachments on pre-token stop or error.
            messages = previousMessages;
            contextUsage = previousContextUsage;
            editingIndex = targetIndex;
            editDraft = editedText;
            editAttachments = nextEditAttachments.map(summary => ({
              key: summary.id,
              status: 'ready',
              summary
            }));
            editOriginalAttachmentIds = prevOriginalIds;
            reopenEditor = true;
          } else {
            try { await refresh(signal); } catch (e) { if (!signal.aborted) error = String(e); }
            if (!signal.aborted && (completed || reply.signal.aborted)) {
              refreshActiveSearch();
              await syncTailMessageIds(2, previousLastId, signal);
            }
          }
        } else if (editingIndex === targetIndex) {
          reopenEditor = true;
        }
        if (!signal.aborted && stream === reply) {
          stream = undefined;
          phase = 'idle';
          if (reopenEditor) await focusEditTextarea();
          else prompt?.focus();
        }
      }
    }
  }

  /** Close open export dialog, lightbox, popovers, or inline edit on Escape without blocking other keys. */
  function handleWindowKeydown(event: KeyboardEvent) {
    if (event.key !== 'Escape') return;
    if (exportOpen) {
      event.preventDefault();
      closeExport();
    } else if (lightboxImage) {
      event.preventDefault();
      closeLightbox();
    } else if (toolsMenuOpen) {
      event.preventDefault();
      toolsMenuOpen = false;
      if (editingIndex !== null) editTextarea?.focus();
      else prompt?.focus();
    } else if (promptMenuOpen) {
      event.preventDefault();
      promptMenuOpen = false;
      customPromptOpen = false;
      if (editingIndex !== null) editTextarea?.focus();
      else prompt?.focus();
    } else if (weightsMenuOpen) {
      event.preventDefault();
      weightsMenuOpen = false;
      if (editingIndex !== null) editTextarea?.focus();
      else prompt?.focus();
    } else if (editingIndex !== null && phase === 'idle') {
      event.preventDefault();
      cancelEdit();
    }
  }

  function handleWindowClick(event: MouseEvent) {
    const target = event.target as Node;
    if (toolsMenuOpen && toolsMenuRef && !toolsMenuRef.contains(target)) {
      toolsMenuOpen = false;
    }
    if (weightsMenuOpen && weightsMenuRef && !weightsMenuRef.contains(target)) {
      weightsMenuOpen = false;
    }
    if (promptMenuOpen && promptMenuRef && !promptMenuRef.contains(target)) {
      promptMenuOpen = false;
      customPromptOpen = false;
    }
  }
</script>

<svelte:window onkeydown={handleWindowKeydown} onclick={handleWindowClick} />

{#snippet editIcon()}
  <svg width="13" height="13" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
    <path d="M11.5 2.5l2 2-8 8H3.5v-2l8-8z" />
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

{#snippet attachIcon()}
  <svg width="15" height="15" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.55" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
    <path d="M11.6 5.4 6.5 10.5a1.8 1.8 0 0 1-2.55-2.55l5.4-5.4a3.1 3.1 0 0 1 4.4 4.4l-5.7 5.7a4.35 4.35 0 0 1-6.15-6.15l5.1-5.1" />
  </svg>
{/snippet}

{#snippet fileIcon(kind?: AttachmentKind)}
  {#if kind === 'csv'}
    <svg width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      <rect x="2.25" y="2.5" width="11.5" height="11" rx="1.6" />
      <path d="M2.25 6.25h11.5M6.25 6.25v7.25M10.25 6.25v7.25" />
    </svg>
  {:else if kind === 'code' || kind === 'json'}
    <svg width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      <path d="M5.5 4.5 2.5 8l3 3.5M10.5 4.5 13.5 8l-3 3.5M8.8 3.5 7.2 12.5" />
    </svg>
  {:else}
    <svg width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      <path d="M4 2.25h5.2L12.5 5.5v8.25H4a1.25 1.25 0 0 1-1.25-1.25v-9A1.25 1.25 0 0 1 4 2.25Z" />
      <path d="M9 2.25V5.75h3.5M5.5 8.5h5M5.5 11h3.5" />
    </svg>
  {/if}
{/snippet}

{#snippet attachmentPreviewPanel(summary: AttachmentSummary, onClose?: () => void)}
  {@const detail = attachmentDetails[summary.id]}
  {@const loading = Boolean(loadingPreviews[summary.id])}
  {@const isMono = summary.kind === 'code' || summary.kind === 'csv' || summary.kind === 'json'}
  <div class="att-preview" role="region" aria-label={`Preview of ${summary.filename}`}>
    <div class="att-preview-head" class:compact={!onClose}>
      {#if onClose}
        <span class="att-preview-title">
          <span class="att-preview-name">{summary.filename}</span>
          <span class="att-meta">{formatAttachmentMeta(summary)}</span>
        </span>
      {/if}
      <div class="att-preview-actions">
        {#if detail}
          <button
            type="button"
            class="copy-btn"
            onclick={() => void copyAttachmentText(summary.id, detail.content_text)}
          >
            {copiedAttachmentId === summary.id ? 'Copied' : 'Copy'}
          </button>
        {/if}
        {#if onClose}
          <button type="button" class="copy-btn" onclick={onClose}>Close</button>
        {/if}
      </div>
    </div>
    {#if loading && !detail}
      <div class="att-preview-status">Reading...</div>
    {:else if detail}
      <pre class="att-preview-body" class:mono={isMono}>{detail.content_text}</pre>
    {/if}
  </div>
{/snippet}

{#snippet stagedTray(items: StagedAttachment[], target: 'composer' | 'edit')}
  {@const openPreviewId = target === 'composer' ? composerPreviewId : editPreviewId}
  {@const openSummary = openPreviewId
    ? items.find(
        (item): item is Extract<StagedAttachment, { status: 'ready' }> =>
          item.status === 'ready' && item.summary.id === openPreviewId
      )?.summary
    : undefined}
  {#if items.length > 0}
    <div class="attachment-tray" role="list" aria-label="Attached files">
      {#each items as item (item.key)}
        {@const isImg = item.status === 'uploading' ? item.isImage : item.summary.kind === 'image'}
        {#if isImg}
          <div class="att-image-tile" role="listitem" class:uploading={item.status === 'uploading'}>
            {#if item.status === 'uploading'}
              <div class="att-image-loading" aria-label={`Uploading ${item.filename}`}>
                {#if item.previewUrl}
                  <img src={item.previewUrl} alt={item.filename} />
                {/if}
                <span class="att-image-dot"><i class="live"></i></span>
              </div>
            {:else}
              <button
                type="button"
                class="att-image-btn"
                aria-label={`Preview ${item.summary.filename}`}
                title={`${item.summary.filename} (${formatAttachmentMeta(item.summary)})`}
                onclick={e => void openLightbox(item.summary, e.currentTarget)}
              >
                <img src={attachmentContentUrl(item.summary.id)} alt={item.summary.filename} />
              </button>
            {/if}
            <button
              type="button"
              class="att-image-remove"
              aria-label={`Remove ${item.status === 'uploading' ? item.filename : item.summary.filename}`}
              onclick={() => removeAttachment(item.key, target)}
            >
              <svg width="10" height="10" viewBox="0 0 12 12" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" aria-hidden="true">
                <path d="M3 3l6 6M9 3 3 9" />
              </svg>
            </button>
          </div>
        {:else}
          <div class="att-chip" role="listitem" class:uploading={item.status === 'uploading'}>
            {#if item.status === 'uploading'}
              <span class="att-chip-main static">
                <i class="live"></i>
                <span class="att-name" title={item.filename}>{item.filename}</span>
                <span class="att-meta">Reading...</span>
              </span>
            {:else}
              <button
                type="button"
                class="att-chip-main"
                class:active={openPreviewId === item.summary.id}
                aria-expanded={openPreviewId === item.summary.id}
                title={`${item.summary.filename} (${formatAttachmentBytes(item.summary.size_bytes)})`}
                onclick={() => void toggleAttachmentPreview(item.summary, target)}
              >
                {@render fileIcon(item.summary.kind)}
                <span class="att-name">{item.summary.filename}</span>
                <span class="att-meta">{formatAttachmentMeta(item.summary)}</span>
              </button>
            {/if}
            <button
              type="button"
              class="att-remove"
              aria-label={`Remove ${item.status === 'uploading' ? item.filename : item.summary.filename}`}
              onclick={() => removeAttachment(item.key, target)}
            >
              <svg width="11" height="11" viewBox="0 0 12 12" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" aria-hidden="true">
                <path d="M3 3l6 6M9 3 3 9" />
              </svg>
            </button>
          </div>
        {/if}
      {/each}
    </div>
    {#if openSummary}
      {@render attachmentPreviewPanel(openSummary, () => {
        if (target === 'composer') composerPreviewId = null;
        else editPreviewId = null;
      })}
    {/if}
  {/if}
{/snippet}

{#snippet exportIcon()}
  <svg width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
    <path d="M8 2.5v7.5M5 5.5 8 2.5l3 3" />
    <path d="M3 10.5v2a1 1 0 0 0 1 1h8a1 1 0 0 0 1-1v-2" />
  </svg>
{/snippet}

{#snippet mobileAction()}
  <div class="mobile-actions">
    {#if canShowExport}
      <button
        type="button"
        class="mobile-export"
        aria-label="Export conversation"
        title="Export"
        disabled={exportDisabled}
        onclick={e => openExport(e.currentTarget)}
      >
        {@render exportIcon()}
      </button>
    {/if}
    <button
      class="mobile-new"
      aria-label="New chat"
      disabled={phase === 'saving' || phase === 'preparing' || phase === 'loading'}
      onclick={() => change('new')}
    >
      <svg width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" aria-hidden="true">
        <line x1="8" y1="3" x2="8" y2="13" /><line x1="3" y1="8" x2="13" y2="8" />
      </svg>
    </button>
  </div>
{/snippet}

{#snippet rowActions(rowId: string, rowTitle: string)}
  {#if id === rowId || hoveredId === rowId}
    <div class="row-actions">
      <button
        type="button"
        class="row-icon"
        disabled={phase !== 'idle'}
        aria-label="Rename conversation"
        onclick={async () => {
          renameTargetId = rowId;
          rename = rowTitle;
          await tick();
          renameInput?.select();
        }}
      >
        <svg width="13" height="13" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <path d="M11.5 2.5l2 2-8 8H3.5v-2l8-8z" />
        </svg>
      </button>
      <button
        type="button"
        class="row-icon delete"
        disabled={!canChangeConversation}
        aria-label="Delete conversation"
        onclick={() => change('delete', rowId)}
      >
        <svg width="13" height="13" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <path d="M3 4.5h10M6 4.5V3h4v1.5M4.5 4.5l.6 8.5h5.8l.6-8.5" />
        </svg>
      </button>
    </div>
  {/if}
{/snippet}

{#snippet renameRowForm(rowId: string)}
  <form onsubmit={e => { e.preventDefault(); void change('rename', rowId); }}>
    <input
      aria-label="Conversation title"
      bind:this={renameInput}
      bind:value={rename}
      onkeydown={e => {
        if (e.key === 'Escape') {
          e.preventDefault();
          e.stopPropagation();
          rename = null;
          renameTargetId = '';
          prompt?.focus();
        }
      }}
    />
    <button class="save" disabled={phase === 'saving'}>Save</button>
  </form>
{/snippet}

{#snippet railBody()}
  <div class="rail-controls">
    <button
      class="new"
      disabled={phase === 'saving' || phase === 'preparing' || phase === 'loading'}
      onclick={() => change('new')}
    >
      <svg width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" aria-hidden="true">
        <line x1="8" y1="3" x2="8" y2="13" /><line x1="3" y1="8" x2="13" y2="8" />
      </svg>
      New chat
    </button>
    {#if rows.length > 0}
      <div class="filter" class:has-clear={filter.length > 0}>
        <svg width="13" height="13" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" aria-hidden="true">
          <circle cx="7" cy="7" r="4.5" /><line x1="10.5" y1="10.5" x2="14" y2="14" />
        </svg>
        <input
          aria-label="Filter conversations"
          placeholder="Filter chats..."
          bind:this={filterInput}
          bind:value={filter}
          oninput={handleFilterInput}
          onkeydown={e => {
            if (e.key === 'Escape') {
              e.preventDefault();
              e.stopPropagation();
              clearSearch('composer');
            }
          }}
        />
        {#if filter.length > 0}
          <button
            type="button"
            class="filter-clear"
            aria-label="Clear search"
            onclick={() => clearSearch('filter')}
          >
            <svg width="11" height="11" viewBox="0 0 12 12" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" aria-hidden="true">
              <path d="M3 3l6 6M9 3 3 9" />
            </svg>
          </button>
        {/if}
      </div>
    {/if}
  </div>

  <div class="conversations" role="region" aria-label="Conversations">
    {#if searching}
      {#if searchState.status === 'error'}
        {@const retryQuery = searchState.query}
        <div class="search-error" role="alert">
          <span>{searchState.message}</span>
          <button
            type="button"
            class="search-retry"
            onclick={() => void runSearchNow(retryQuery)}
          >Retry</button>
        </div>
      {:else if searchState.status === 'ready' && searchState.hits.length === 0}
        <p class="search-empty" role="status">No matching chats</p>
      {:else}
        {#each searchHits as hit (hit.conversation.id)}
          {@const row = hit.conversation}
          {@const isRenaming = row.id === renameTargetId && rename !== null}
          {@const isMessageHit = !isRenaming && hasSnippet(hit)}
          {@const titleSpans = hit.title_spans.length > 0 ? hit.title_spans : plainSpans(row.title)}
          <div
            class="row hit-row"
            class:hit-message={isMessageHit}
            class:selected={row.id === id}
            role="group"
            onpointerenter={() => { hoveredId = row.id; }}
            onpointerleave={() => { if (hoveredId === row.id) hoveredId = ''; }}
          >
            {#if isRenaming}
              {@render renameRowForm(row.id)}
            {:else if isMessageHit}
              <div class="hit-head">
                <a
                  class="hit-title"
                  href={'/chat/' + encodeURIComponent(row.id)}
                  aria-current={id === row.id ? 'page' : undefined}
                  onclick={e => openSearchHit(hit, e)}
                >
                  {#each titleSpans as span}{#if span.matched}<mark class="hit-mark">{span.text}</mark>{:else}{span.text}{/if}{/each}
                </a>
                {@render rowActions(row.id, row.title)}
              </div>
              <p class="hit-snippet">
                {#each hit.snippet as span}{#if span.matched}<mark class="snippet-mark">{span.text}</mark>{:else}{span.text}{/if}{/each}
              </p>
            {:else}
              <a
                class="hit-title"
                href={'/chat/' + encodeURIComponent(row.id)}
                aria-current={id === row.id ? 'page' : undefined}
                onclick={e => openSearchHit(hit, e)}
              >
                {#each titleSpans as span}{#if span.matched}<mark class="hit-mark">{span.text}</mark>{:else}{span.text}{/if}{/each}
              </a>
              {@render rowActions(row.id, row.title)}
            {/if}
          </div>
        {/each}
      {/if}
    {:else}
      {#each rows as row, index (row.id)}
        {#if index === 0 || bucket(rows[index - 1].updated_at) !== bucket(row.updated_at)}
          <h2>{bucket(row.updated_at)}</h2>
        {/if}
        <div
          class:selected={row.id === id}
          class="row"
          role="group"
          onpointerenter={() => { hoveredId = row.id; }}
          onpointerleave={() => { if (hoveredId === row.id) hoveredId = ''; }}
        >
          {#if row.id === renameTargetId && rename !== null}
            {@render renameRowForm(row.id)}
          {:else}
            <a
              href={'/chat/' + encodeURIComponent(row.id)}
              aria-current={id === row.id ? 'page' : undefined}
              onclick={() => { pendingScrollMessageId = null; closeNarrowDrawer(); }}
            >{row.title}</a>
            {@render rowActions(row.id, row.title)}
          {/if}
        </div>
      {/each}
    {/if}
  </div>
{/snippet}

{#snippet composerBlock()}
  <div class="composer" class:drop-active={draggingFiles && editingIndex === null}>
    {@render stagedTray(stagedAttachments, 'composer')}
    <textarea
      aria-label="Message"
      placeholder="Type a prompt..."
      rows="1"
      readonly={phase === 'preparing'}
      bind:value={draft}
      bind:this={prompt}
      onpaste={e => handlePaste(e, 'composer')}
      onkeydown={e => {
        if (e.key === 'Enter' && !e.shiftKey && !e.isComposing) { e.preventDefault(); void send(); }
      }}
    ></textarea>
    <div class="composer-bar">
      <div class="composer-left">
        <button
          type="button"
          class="attach-btn"
          aria-label="Attach files"
          title="Attach files"
          disabled={attachDisabled}
          onclick={() => openFilePicker('composer')}
        >
          {@render attachIcon()}
        </button>
        <button
          type="button"
          class="think"
          aria-pressed={think}
          disabled={savingThink || phase === 'loading' || phase === 'failed'}
          onclick={toggleThink}
        >
          <i class:live={think}></i>Think
        </button>

        <div class="tools-menu" bind:this={toolsMenuRef}>
          <button
            type="button"
            class="tools-trigger"
            class:active={anyToolActive}
            class:open={toolsMenuOpen}
            aria-haspopup="menu"
            aria-expanded={toolsMenuOpen}
            disabled={toolsDisabled}
            onclick={e => {
              e.stopPropagation();
              promptMenuOpen = false;
              customPromptOpen = false;
              weightsMenuOpen = false;
              toolsMenuOpen = !toolsMenuOpen;
            }}
          >
            <i class:live={anyToolActive}></i>
            <span>Tools</span>
            <svg width="12" height="12" viewBox="0 0 12 12" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
              <path d="M3 4.5 6 7.5 9 4.5" />
            </svg>
          </button>

          {#if toolsMenuOpen}
            <div class="tools-popover" role="menu" aria-label="Tools">
              <button
                type="button"
                role="menuitemcheckbox"
                aria-checked={webSearch}
                class="pop-item"
                class:active={webSearch}
                disabled={savingWebSearch}
                onclick={() => void toggleWebSearch()}
              >
                <i class:live={webSearch}></i>
                <span class="pop-name">Web search</span>
              </button>
              <button
                type="button"
                role="menuitemcheckbox"
                aria-checked={autoRun}
                class="pop-item"
                class:active={autoRun}
                disabled={savingAuto}
                onclick={() => void toggleAuto()}
              >
                <i class:live={autoRun}></i>
                <span class="pop-name">Python</span>
              </button>

              {#if mcpServers.length > 0}
                <div class="pop-divider"></div>
                <div class="prompt-list">
                  {#each mcpServers as server (server.id)}
                    <button
                      type="button"
                      role="menuitemcheckbox"
                      aria-checked={server.enabled}
                      class="pop-item"
                      class:active={server.enabled}
                      disabled={Boolean(togglingMcp[server.id])}
                      onclick={() => void toggleChatMcpServer(server)}
                    >
                      <i
                        class:live={server.enabled && server.status !== 'error'}
                        class:warn={server.status === 'error'}
                      ></i>
                      <span class="pop-name">{server.name}</span>
                      <span class="pop-size">
                        {server.status === 'error' ? 'Error' : formatMcpToolCount(server.tools.length)}
                      </span>
                    </button>
                  {/each}
                </div>
              {/if}

              <div class="pop-footer spaced">
                <a
                  class="pop-link"
                  href="/settings#mcp"
                  onclick={() => { toolsMenuOpen = false; }}
                >
                  Manage MCP servers
                  <svg width="13" height="13" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                    <path d="M6 3.5 10.5 8 6 12.5" />
                  </svg>
                </a>
              </div>
            </div>
          {/if}
        </div>

        <div class="prompt-menu" bind:this={promptMenuRef}>
          <button
            type="button"
            class="prompt-trigger"
            class:active={promptDisplay.mode !== 'default'}
            class:open={promptMenuOpen}
            aria-haspopup="menu"
            aria-expanded={promptMenuOpen}
            disabled={promptDisabled}
            onclick={e => {
              e.stopPropagation();
              toolsMenuOpen = false;
              weightsMenuOpen = false;
              promptMenuOpen = !promptMenuOpen;
              if (!promptMenuOpen) customPromptOpen = false;
            }}
          >
            {#if promptDisplay.mode !== 'default'}<i class="live"></i>{/if}
            <span>{promptDisplay.label}</span>
            <svg width="12" height="12" viewBox="0 0 12 12" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
              <path d="M3 4.5 6 7.5 9 4.5" />
            </svg>
          </button>

          {#if promptMenuOpen}
            <div class="prompt-popover" role="menu" aria-label="Conversation prompt">
              <div class="prompt-list">
                <button
                  type="button"
                  role="menuitem"
                  class="pop-item"
                  class:active={promptDisplay.mode === 'default'}
                  disabled={promptDisabled}
                  onclick={() => void applyConversationPrompt({ prompt_preset_id: null, system_prompt: null })}
                >
                  <i class:live={promptDisplay.mode === 'default'}></i>
                  <span class="pop-name">Default</span>
                </button>
                {#each presets as preset (preset.id)}
                  <button
                    type="button"
                    role="menuitem"
                    class="pop-item"
                    class:active={promptDisplay.mode === 'preset' && promptDisplay.presetId === preset.id}
                    disabled={promptDisabled}
                    onclick={() => void applyConversationPrompt({ prompt_preset_id: preset.id, system_prompt: null })}
                  >
                    <i class:live={promptDisplay.mode === 'preset' && promptDisplay.presetId === preset.id}></i>
                    <span class="pop-name">{preset.name}</span>
                  </button>
                {/each}
              </div>

              <div class="pop-divider"></div>

              <button
                type="button"
                role="menuitem"
                class="pop-item"
                class:active={promptDisplay.mode === 'custom' || customPromptOpen}
                disabled={promptDisabled}
                onclick={() => void toggleCustomPromptEditor()}
              >
                <i class:live={promptDisplay.mode === 'custom'}></i>
                <span class="pop-name">Custom...</span>
              </button>

              {#if customPromptOpen}
                <form
                  class="custom-prompt-editor"
                  onsubmit={e => {
                    e.preventDefault();
                    void applyConversationPrompt({ prompt_preset_id: null, system_prompt: customPromptDraft });
                  }}
                >
                  <textarea
                    aria-label="Custom system prompt"
                    placeholder="System prompt..."
                    rows="3"
                    disabled={promptDisabled}
                    bind:this={customPromptInput}
                    bind:value={customPromptDraft}
                    onkeydown={e => {
                      if (e.key === 'Escape') {
                        e.preventDefault();
                        e.stopPropagation();
                        customPromptOpen = false;
                        promptMenuOpen = false;
                        if (editingIndex !== null) editTextarea?.focus();
                        else prompt?.focus();
                      } else if ((e.metaKey || e.ctrlKey) && e.key === 'Enter') {
                        e.preventDefault();
                        void applyConversationPrompt({ prompt_preset_id: null, system_prompt: customPromptDraft });
                      }
                    }}
                  ></textarea>
                  <div class="custom-prompt-actions">
                    <button
                      type="button"
                      class="pop-btn"
                      disabled={promptDisabled}
                      onclick={() => { customPromptOpen = false; }}
                    >Cancel</button>
                    <button
                      type="submit"
                      class="pop-btn primary"
                      disabled={promptDisabled}
                    >Save</button>
                  </div>
                </form>
              {/if}

              <div class="pop-footer spaced">
                <a
                  class="pop-link"
                  href="/settings#presets"
                  onclick={() => { promptMenuOpen = false; customPromptOpen = false; }}
                >
                  Manage presets
                  <svg width="13" height="13" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                    <path d="M6 3.5 10.5 8 6 12.5" />
                  </svg>
                </a>
              </div>
            </div>
          {/if}
        </div>
      </div>

      <div class="composer-right">
        {#if weightsLabel}
          <div class="weights-menu" bind:this={weightsMenuRef}>
            <button
              type="button"
              class="weights-trigger"
              class:open={weightsMenuOpen}
              aria-haspopup="menu"
              aria-expanded={weightsMenuOpen}
              onclick={e => {
                e.stopPropagation();
                toolsMenuOpen = false;
                promptMenuOpen = false;
                customPromptOpen = false;
                weightsMenuOpen = !weightsMenuOpen;
              }}
            >
              <i class:live={health?.status === 'ready'}></i>
              <span>{weightsLabel}</span>
              <svg width="12" height="12" viewBox="0 0 12 12" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                <path d="M3 4.5 6 7.5 9 4.5" />
              </svg>
            </button>

            {#if weightsMenuOpen}
              <div class="weights-popover" role="menu" aria-label="Switch weights">
                {#each downloadedWeights as item (item.id)}
                  <button
                    type="button"
                    role="menuitem"
                    class="pop-item"
                    class:active={item.active}
                    disabled={!!$weightPending[item.id]}
                    onclick={() => switchWeight(item.variant)}
                  >
                    <i class:live={item.active}></i>
                    <span class="pop-name">{item.label}</span>
                    <span class="pop-size">{item.size}</span>
                  </button>
                {/each}
                <div class="pop-footer" class:spaced={downloadedWeights.length > 0}>
                  {#if health?.status === 'ready'}
                    <button
                      type="button"
                      role="menuitem"
                      class="pop-action"
                      disabled={phase === 'preparing' || phase === 'streaming' || unloading}
                      onclick={unloadWeight}
                    >
                      {unloading ? 'Unloading...' : 'Unload weights'}
                    </button>
                  {/if}
                  <a class="pop-link" href="/weights" onclick={() => { weightsMenuOpen = false; }}>
                    Manage weights
                    <svg width="13" height="13" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                      <path d="M6 3.5 10.5 8 6 12.5" />
                    </svg>
                  </a>
                </div>
              </div>
            {/if}
          </div>
        {/if}

        {#if phase === 'preparing' || phase === 'streaming'}
          <button type="button" class="stop" onclick={stop}>
            <svg width="11" height="11" viewBox="0 0 12 12" fill="currentColor" aria-hidden="true"><rect x="1.5" y="1.5" width="9" height="9" rx="1.5" /></svg>
            Stop
          </button>
        {:else}
          <button
            type="button"
            class="send"
            disabled={!canSend}
            onclick={send}
          >
            Send
            <svg width="13" height="13" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
              <path d="M8 12.5V3.5M4 7.5l4-4 4 4" />
            </svg>
          </button>
        {/if}
      </div>
    </div>
  </div>
{/snippet}

<input
  class="file-input"
  type="file"
  multiple
  accept={ACCEPT_ATTACHMENTS}
  aria-label="Choose files to attach"
  bind:this={fileInput}
  onchange={handleFileInputChange}
/>

<section
  class="chat-pane"
  class:empty-stage={emptyCanvas}
  aria-label="Chat"
  ondragenter={handleDragEnter}
  ondragover={handleDragOver}
  ondragleave={handleDragLeave}
  ondrop={handleDrop}
>
  {#if emptyCanvas}
    <div class="centered-stage">
      <div class="column centered-col">
        {#if health?.status === 'unloaded' && $catalog !== null && downloadedWeights.length === 0}
          <div class="empty-action"><a class="open" href="/weights">Open Weights</a></div>
        {/if}
        {@render composerBlock()}
      </div>
    </div>
  {:else}
    <div class="thread" bind:this={thread} onscroll={handleThreadScroll}>
      <div class="column">
        {#if canShowExport}
          <div class="thread-tools">
            <button
              type="button"
              class="export-trigger"
              disabled={exportDisabled}
              onclick={e => openExport(e.currentTarget)}
            >
              {@render exportIcon()}
              Export
            </button>
          </div>
        {/if}
        {#if phase === 'loading'}<div role="status">Loading...</div>{/if}
        {#if healthError}<div role="alert">{healthError}</div>{/if}
        {#if error}<div role="alert">{error}</div>{/if}
        {#if phase === 'failed'}
          <button class="retry" onclick={() => load(decodeURIComponent(location.pathname.split('/')[2] ?? ''), id)}>Retry</button>
        {/if}
        {#each messages as message, i (message)}
          {@const isDimmed = editingIndex !== null && i > editingIndex}
          {#if message.role === 'user'}
            {#if editingIndex === i}
              <div class="edit-card" class:drop-active={draggingFiles}>
                {@render stagedTray(editAttachments, 'edit')}
                <textarea
                  aria-label="Edit message"
                  rows="1"
                  readonly={phase === 'preparing'}
                  bind:this={editTextarea}
                  bind:value={editDraft}
                  onpaste={e => handlePaste(e, 'edit')}
                  onkeydown={e => {
                    if (e.key === 'Escape') {
                      e.preventDefault();
                      e.stopPropagation();
                      cancelEdit();
                    } else if (e.key === 'Enter' && !e.shiftKey && !e.isComposing) {
                      e.preventDefault();
                      void editAndResend(i);
                    }
                  }}
                ></textarea>
                <div class="edit-actions">
                  <button
                    type="button"
                    class="attach-btn edit-attach"
                    aria-label="Attach files to edited message"
                    title="Attach files"
                    disabled={editAttachDisabled}
                    onclick={() => openFilePicker('edit')}
                  >
                    {@render attachIcon()}
                  </button>
                  <button
                    type="button"
                    class="edit-cancel"
                    disabled={phase === 'preparing'}
                    onclick={cancelEdit}
                  >
                    Cancel
                  </button>
                  <button
                    type="button"
                    class="send"
                    disabled={!canSendEdit}
                    onclick={() => void editAndResend(i)}
                  >
                    Send
                    <svg width="13" height="13" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                      <path d="M8 12.5V3.5M4 7.5l4-4 4 4" />
                    </svg>
                  </button>
                </div>
              </div>
            {:else}
              {@const userImages = (message.attachments ?? []).filter(att => att.kind === 'image')}
              {@const userDocs = (message.attachments ?? []).filter(att => att.kind !== 'image')}
              <div class="user-turn" class:dimmed={isDimmed} inert={isDimmed} data-message-id={message.id}>
                <div class="user">
                  {#if userImages.length || userDocs.length}
                    {#if userImages.length}
                      <div
                        class="user-images"
                        class:single={userImages.length === 1}
                        class:multi={userImages.length > 1}
                        class:with-below={userDocs.length > 0 || Boolean(message.content)}
                      >
                        {#each userImages as img (img.id)}
                          <button
                            type="button"
                            class="user-image-btn"
                            aria-label={`View ${img.filename}`}
                            title={`${img.filename} (${formatAttachmentMeta(img)})`}
                            onclick={e => void openLightbox(img, e.currentTarget)}
                          >
                            <img src={attachmentContentUrl(img.id)} alt={img.filename} loading="lazy" />
                          </button>
                        {/each}
                      </div>
                    {/if}
                    {#if userDocs.length}
                      <div class="user-attachments" class:with-text={Boolean(message.content)}>
                        {#each userDocs as att (att.id)}
                          {@const isOpen = Boolean(threadOpenPreviews[att.id])}
                          <div class="user-att-item">
                            <button
                              type="button"
                              class="att-row"
                              class:expanded={isOpen}
                              aria-expanded={isOpen}
                              onclick={() => void toggleAttachmentPreview(att, 'thread')}
                            >
                              {@render fileIcon(att.kind)}
                              <span class="att-name">{att.filename}</span>
                              <span class="att-meta">{formatAttachmentMeta(att)}</span>
                              <svg class="att-chev" width="12" height="12" viewBox="0 0 12 12" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                                {#if isOpen}<path d="M2.5 4.5L6 8l3.5-3.5" />{:else}<path d="M4.5 2.5L8 6l-3.5 3.5" />{/if}
                              </svg>
                            </button>
                            {#if isOpen}
                              {@render attachmentPreviewPanel(att)}
                            {/if}
                          </div>
                        {/each}
                      </div>
                    {/if}
                    {#if message.content}
                      <div class="user-text">{message.content}</div>
                    {/if}
                  {:else}
                    {message.content}
                  {/if}
                </div>
                <div class="user-actions">
                  <button
                    type="button"
                    class="copy-btn"
                    aria-label="Edit message"
                    disabled={phase !== 'idle' || savingThink || savingWebSearch || savingAuto || savingPrompt || message.id === undefined}
                    onclick={() => void startEdit(i)}
                  >
                    {@render editIcon()}
                    Edit
                  </button>
                  <button
                    type="button"
                    class="copy-btn"
                    aria-label="Fork from message"
                    disabled={phase !== 'idle' || savingThink || savingWebSearch || savingAuto || savingPrompt || message.id === undefined}
                    onclick={() => void forkFrom(message)}
                  >
                    {@render forkIcon()}
                    Fork
                  </button>
                </div>
              </div>
            {/if}
          {:else}
            <div class="reply-turn" class:dimmed={isDimmed} inert={isDimmed} data-message-id={message.id}>
              <Reply
                content={message.content}
                live={phase === 'streaming' && i === messages.length - 1}
                sources={message.sources}
                researchStatus={phase === 'streaming' && i === messages.length - 1 ? researchStatus : null}
                toolStatus={phase === 'streaming' && i === messages.length - 1 ? toolStatus : null}
                conversationId={id}
                canRegenerate={i === messages.length - 1 && i > 0 && messages[i - 1]?.role === 'user'}
                regenerateDisabled={phase !== 'idle' || savingThink || savingWebSearch || savingAuto || savingPrompt}
                onRegenerate={regenerate}
                canFork={message.id !== undefined}
                forkDisabled={phase !== 'idle' || savingThink || savingWebSearch || savingAuto || savingPrompt}
                onFork={() => void forkFrom(message)}
                hitOutputLimit={Boolean(message.hitOutputLimit)}
                outputTokens={message.outputTokens ?? 0}
              />
            </div>
          {/if}
        {/each}
      </div>
    </div>

    <footer>
      <div class="column footer-col">
        {#if awayFromBottom}
          <button type="button" class="jump" aria-label="Scroll to bottom" onclick={() => scrollDown()}>
            <svg width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
              <path d="M8 3.5v9M4 8.5l4 4 4-4" />
            </svg>
          </button>
        {/if}
        {#if contextNotice}
          <div class="context-strip" role="status">
            <span class="context-strip-text">
              <i class="warn"></i>
              <span>{contextNotice}</span>
            </span>
            <a class="context-adjust" href="/settings#context">Adjust</a>
          </div>
        {/if}
        {@render composerBlock()}
      </div>
    </footer>
  {/if}
</section>

<ExportPreview
  open={exportOpen}
  conversationId={id}
  title={activeTitle}
  updatedAt={activeUpdatedAt || (rows.find(row => row.id === id)?.updated_at ?? 0)}
  {messages}
  onClose={closeExport}
/>

{#if lightboxImage}
  <div
    class="lightbox-backdrop"
    role="dialog"
    aria-modal="true"
    aria-label={lightboxImage.filename}
    tabindex="-1"
    onclick={e => { if (e.target === e.currentTarget) closeLightbox(); }}
    onkeydown={e => {
      if (e.key === 'Escape') {
        e.preventDefault();
        e.stopPropagation();
        closeLightbox();
      }
    }}
  >
    <div class="lightbox-frame">
      <div class="lightbox-bar">
        <span class="lightbox-title">
          <span class="lightbox-name">{lightboxImage.filename}</span>
          <span class="lightbox-meta">{formatAttachmentMeta(lightboxImage)}</span>
        </span>
        <button
          type="button"
          class="lightbox-close"
          aria-label="Close image preview"
          bind:this={lightboxCloseBtn}
          onclick={closeLightbox}
        >
          <svg width="14" height="14" viewBox="0 0 14 14" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" aria-hidden="true">
            <path d="M3 3l8 8M11 3 3 11" />
          </svg>
        </button>
      </div>
      <div class="lightbox-stage">
        <img src={attachmentContentUrl(lightboxImage.id)} alt={lightboxImage.filename} />
      </div>
    </div>
  </div>
{/if}

<style>
  .chat-pane {
    height: 100%;
    min-height: 0;
    display: flex;
    flex-direction: column;
    background: var(--canvas);
    font-size: var(--text-body);
  }
  .centered-stage {
    flex: 1;
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 24px 28px;
  }
  .centered-col {
    display: flex;
    flex-direction: column;
    gap: 18px;
  }
  .empty-action {
    display: flex;
    justify-content: center;
  }

  /* Sidebar controls rendered inside the root workspace rail slot */
  .rail-controls {
    display: flex;
    flex-direction: column;
    gap: 8px;
    flex: none;
  }
  .mobile-actions {
    display: inline-flex;
    align-items: center;
    gap: 6px;
  }
  .mobile-export {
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
  }
  .mobile-export:hover:enabled { background: var(--elevated); color: var(--text); }
  .mobile-export:disabled { opacity: 0.45; cursor: default; }
  .mobile-new {
    min-width: 36px;
    min-height: 36px;
    padding: 0;
    border: 0;
    border-radius: var(--control-radius);
    background: var(--elevated);
    color: var(--text);
    box-shadow: var(--shadow-raise-md);
    display: inline-flex;
    align-items: center;
    justify-content: center;
  }
  .mobile-new:hover:enabled { background: var(--selected); }
  .mobile-new:disabled { opacity: 0.45; cursor: default; }

  .new {
    width: 100%;
    height: 36px;
    padding: 0 12px;
    border: 0;
    border-radius: var(--control-radius);
    background: var(--elevated);
    color: var(--text);
    box-shadow: var(--shadow-raise-md);
    font-size: var(--text-meta);
    font-weight: 600;
    display: flex;
    align-items: center;
    gap: 8px;
  }
  .new:hover:enabled { background: var(--selected); }
  .new:disabled { opacity: 0.45; cursor: default; }

  .filter {
    height: 34px;
    padding: 0 10px;
    border-radius: var(--control-radius);
    background: var(--surface-inset);
    box-shadow: var(--shadow-inset-md);
    display: flex;
    align-items: center;
    gap: 8px;
    color: var(--muted);
  }
  .filter.has-clear { padding-right: 5px; }
  .filter:focus-within { box-shadow: var(--shadow-inset-md), inset 0 0 0 1px var(--hairline-focus); }
  .filter input {
    width: 100%;
    min-width: 0;
    border: 0;
    background: transparent;
    color: var(--text);
    font-size: var(--text-meta);
    padding: 0;
  }
  .filter input::placeholder { color: var(--muted); }
  .filter input:focus-visible { outline: none; }
  .filter-clear {
    width: 24px;
    height: 24px;
    padding: 0;
    border: 0;
    border-radius: 6px;
    background: transparent;
    color: var(--muted);
    display: inline-flex;
    align-items: center;
    justify-content: center;
    flex: none;
  }
  .filter-clear:hover { background: var(--elevated); color: var(--text); }

  .conversations {
    flex: 1;
    min-height: 0;
    overflow: auto;
    padding: 3px 2px;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .conversations h2 {
    color: var(--muted);
    font-size: var(--text-meta);
    font-weight: 600;
    margin: 14px 10px 4px;
  }
  .conversations h2:first-of-type { margin-top: 2px; }
  .row, .row form, .row-actions { display: flex; align-items: center; }
  .row {
    height: 36px;
    flex: none;
    border-radius: var(--control-radius);
    padding: 0 6px 0 10px;
    gap: 4px;
    font-size: var(--text-meta);
    color: var(--muted);
  }
  .row:hover { background: var(--elevated); color: var(--text); }
  .row.selected,
  .row.selected:hover {
    background: var(--surface-inset);
    color: var(--text);
    box-shadow: var(--shadow-inset-sm);
  }
  .row a {
    flex: 1;
    min-width: 0;
    padding: 6px 0;
    color: inherit;
    text-decoration: none;
    text-overflow: ellipsis;
    white-space: nowrap;
    overflow: hidden;
  }
  .row.selected a { font-weight: 600; }
  .row.hit-row {
    position: relative;
    color: var(--text);
  }
  .row.hit-row .hit-title {
    color: var(--text);
    font-weight: 400;
  }
  .row.hit-row.selected .hit-title {
    font-weight: 600;
  }
  .row.hit-row .row-actions {
    position: relative;
    z-index: 1;
  }
  .row.hit-message {
    height: auto;
    min-height: 74px;
    padding: 6px 6px 6px 10px;
    flex-direction: column;
    align-items: stretch;
    gap: 3px;
  }
  .hit-head {
    display: flex;
    align-items: center;
    gap: 4px;
    min-height: 24px;
    width: 100%;
  }
  .row.hit-message .hit-title {
    padding: 0;
    line-height: 1.35;
  }
  .row.hit-message .hit-title::after {
    content: '';
    position: absolute;
    inset: 0;
    border-radius: var(--control-radius);
  }
  .hit-mark {
    background: transparent;
    color: inherit;
    font-weight: 700;
  }
  .hit-snippet {
    margin: 0;
    padding-right: 4px;
    font-size: var(--text-meta);
    line-height: 1.4;
    color: var(--muted);
    display: -webkit-box;
    -webkit-line-clamp: 2;
    line-clamp: 2;
    -webkit-box-orient: vertical;
    overflow: hidden;
    overflow-wrap: anywhere;
  }
  .snippet-mark {
    background: transparent;
    color: var(--text);
    font-weight: 600;
  }
  .search-empty {
    margin: 14px 10px;
    font-size: var(--text-meta);
    color: var(--muted);
  }
  .search-error[role=alert] {
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: 8px;
    padding: 10px 12px;
    border-radius: var(--control-radius);
    background: var(--surface-inset);
    box-shadow: var(--shadow-inset-sm);
    font-size: var(--text-meta);
    color: var(--text);
  }
  .search-retry {
    height: 28px;
    padding: 0 10px;
    border: 0;
    border-radius: var(--control-radius);
    background: var(--elevated);
    color: var(--text);
    box-shadow: var(--shadow-raise-md);
    font-size: var(--text-meta);
    font-weight: 600;
  }
  .search-retry:hover { background: var(--selected); }
  .row-actions { gap: 2px; flex: none; }
  .row-icon {
    width: 24px;
    height: 24px;
    padding: 0;
    border: 0;
    border-radius: 6px;
    background: transparent;
    color: var(--muted);
    display: inline-flex;
    align-items: center;
    justify-content: center;
  }
  .row-icon:hover:enabled { background: var(--selected); color: var(--text); }
  .row-icon:disabled { opacity: 0.4; cursor: default; }
  .row form { gap: 6px; min-width: 0; width: 100%; }
  .row input {
    flex: 1;
    min-width: 0;
    height: 28px;
    padding: 0 8px;
    border: 0;
    border-radius: var(--control-radius);
    background: var(--surface-inset);
    color: var(--text);
    font-size: var(--text-meta);
    box-shadow: var(--shadow-inset-sm), inset 0 0 0 1px var(--hairline-focus);
  }
  .row .save {
    height: 28px;
    padding: 0 10px;
    border: 0;
    border-radius: var(--control-radius);
    font-size: var(--text-meta);
    font-weight: 700;
    background: var(--text);
    color: var(--on-primary);
    box-shadow: var(--shadow-primary);
  }

  /* Thread and messages */
  .thread { flex: 1; min-height: 0; overflow: auto; padding: 28px 28px 20px; }
  .column { max-width: 740px; margin: 0 auto; width: 100%; }
  .thread .column { display: flex; align-items: flex-start; flex-direction: column; gap: 24px; }
  .thread-tools {
    width: 100%;
    display: flex;
    align-items: center;
    justify-content: flex-end;
    margin-top: -12px;
    margin-bottom: -12px;
  }
  .export-trigger {
    min-height: 36px;
    padding: 0 11px;
    border: 0;
    border-radius: var(--control-radius);
    background: transparent;
    color: var(--muted);
    font-size: var(--text-meta);
    font-weight: 600;
    display: inline-flex;
    align-items: center;
    gap: 6px;
    white-space: nowrap;
  }
  .export-trigger:hover:enabled {
    background: var(--elevated);
    color: var(--text);
  }
  .export-trigger:disabled {
    opacity: 0.45;
    cursor: default;
  }
  .open, .retry {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    border: 0;
    border-radius: var(--control-radius);
    font-size: var(--text-meta);
    text-decoration: none;
  }
  .open { background: var(--text); color: var(--on-primary); font-weight: 700; padding: 9px 18px; box-shadow: var(--shadow-primary); }
  .open:hover { background: #ffffff; }
  .retry { background: var(--elevated); color: var(--text); font-weight: 600; padding: 7px 14px; box-shadow: var(--shadow-raise-md); }
  .retry:hover { background: var(--selected); }
  [role=alert] { width: 100%; background: var(--surface); border-radius: var(--card-radius); padding: 12px 16px; box-shadow: var(--shadow-raise-md); }
  .user-turn {
    align-self: flex-end;
    max-width: 76%;
    display: flex;
    flex-direction: column;
    align-items: flex-end;
    gap: 4px;
  }
  .file-input {
    position: absolute;
    width: 1px;
    height: 1px;
    margin: -1px;
    padding: 0;
    overflow: hidden;
    clip-path: inset(50%);
    border: 0;
  }

  .user {
    max-width: 100%;
    background: var(--surface);
    border-radius: var(--card-radius);
    box-shadow: var(--shadow-raise-md);
    padding: 12px 16px;
    line-height: 1.6;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
  .user-images {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
    white-space: normal;
  }
  .user-images.with-below {
    margin-bottom: 10px;
  }
  .user-image-btn {
    padding: 0;
    border: 0;
    border-radius: var(--control-radius);
    background: var(--surface-inset);
    box-shadow: var(--shadow-inset-sm);
    overflow: hidden;
    display: block;
    line-height: 0;
  }
  .user-image-btn:hover {
    box-shadow: var(--shadow-inset-sm), 0 0 0 1px var(--hairline-focus);
  }
  .user-images.single .user-image-btn {
    max-width: 240px;
    max-height: 220px;
  }
  .user-images.single .user-image-btn img {
    display: block;
    max-width: 240px;
    max-height: 220px;
    width: auto;
    height: auto;
    object-fit: cover;
  }
  .user-images.multi .user-image-btn {
    width: 112px;
    height: 112px;
  }
  .user-images.multi .user-image-btn img {
    display: block;
    width: 100%;
    height: 100%;
    object-fit: cover;
  }
  .user-attachments {
    display: flex;
    flex-direction: column;
    gap: 6px;
    white-space: normal;
  }
  .user-attachments.with-text {
    margin-bottom: 10px;
  }
  .user-att-item {
    display: flex;
    flex-direction: column;
    gap: 6px;
    min-width: 0;
  }
  .att-row {
    width: 100%;
    min-height: 32px;
    padding: 6px 10px;
    border: 0;
    border-radius: var(--control-radius);
    background: var(--surface-inset);
    box-shadow: var(--shadow-inset-sm);
    color: var(--muted);
    display: flex;
    align-items: center;
    gap: 7px;
    text-align: left;
    font-size: var(--text-meta);
  }
  .att-row:hover { color: var(--text); }
  .att-row.expanded {
    color: var(--text);
    box-shadow: var(--shadow-inset-sm), inset 0 0 0 1px var(--hairline-focus);
  }
  .att-chev { flex: none; margin-left: 2px; color: var(--muted); }
  .user-text {
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
  .user-actions {
    display: flex;
    align-items: center;
    justify-content: flex-end;
    gap: 4px;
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

  .edit-card {
    width: 100%;
    display: flex;
    flex-direction: column;
    gap: 10px;
    padding: 14px 14px 10px 16px;
    border-radius: var(--composer-radius);
    background: var(--surface);
    box-shadow: var(--shadow-raise-lg), inset 0 0 0 1px var(--hairline-focus);
  }
  .edit-card textarea {
    max-height: 220px;
  }
  .edit-actions {
    display: flex;
    align-items: center;
    justify-content: flex-end;
    gap: 8px;
  }
  .edit-attach {
    margin-right: auto;
  }
  .edit-cancel {
    height: 34px;
    padding: 0 14px;
    border: 0;
    border-radius: var(--control-radius);
    background: var(--elevated);
    color: var(--text);
    box-shadow: var(--shadow-raise-md);
    font-size: var(--text-meta);
    font-weight: 600;
    display: inline-flex;
    align-items: center;
    justify-content: center;
  }
  .edit-cancel:hover:enabled { background: var(--selected); }
  .edit-cancel:disabled { opacity: 0.45; cursor: default; }

  .reply-turn { width: 100%; }
  .dimmed {
    opacity: 0.38;
    pointer-events: none;
  }

  /* Docked composer, jump button, and inline weights switcher */
  footer {
    flex: none;
    padding: 8px 28px 18px;
    background: linear-gradient(to top, var(--canvas) 78%, transparent);
  }
  .footer-col { position: relative; }
  .jump {
    position: absolute;
    left: 50%;
    top: -42px;
    transform: translateX(-50%);
    width: 32px;
    height: 32px;
    padding: 0;
    border: 0;
    border-radius: var(--control-radius);
    background: var(--elevated);
    color: var(--text);
    box-shadow: var(--shadow-raise-md);
    display: inline-flex;
    align-items: center;
    justify-content: center;
  }
  .jump:hover { background: var(--selected); }

  .context-strip {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    padding: 0 6px 8px;
    font-size: var(--text-meta);
    color: var(--muted);
    font-variant-numeric: tabular-nums;
  }
  .context-strip-text {
    display: inline-flex;
    align-items: center;
    gap: 7px;
    min-width: 0;
    flex: 1;
  }
  .context-strip-text span {
    overflow-wrap: anywhere;
    line-height: 1.4;
  }
  .context-adjust {
    flex: none;
    height: 24px;
    padding: 0 8px;
    border-radius: 6px;
    color: var(--muted);
    font-size: var(--text-meta);
    font-weight: 600;
    text-decoration: none;
    display: inline-flex;
    align-items: center;
  }
  .context-adjust:hover { background: var(--elevated); color: var(--text); }

  .composer {
    position: relative;
    display: flex;
    flex-direction: column;
    gap: 10px;
    padding: 14px 14px 10px 16px;
    border-radius: var(--composer-radius);
    background: var(--surface);
    box-shadow: var(--shadow-raise-lg);
  }
  .composer:has(textarea:focus-visible),
  .composer.drop-active,
  .edit-card.drop-active {
    box-shadow: var(--shadow-raise-lg), inset 0 0 0 1px var(--hairline-focus);
  }

  .attachment-tray {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px;
  }
  .att-image-tile {
    position: relative;
    width: 56px;
    height: 56px;
    flex: none;
    border-radius: var(--control-radius);
    background: var(--surface-inset);
    box-shadow: var(--shadow-inset-sm);
    overflow: visible;
  }
  .att-image-btn,
  .att-image-loading {
    width: 100%;
    height: 100%;
    padding: 0;
    border: 0;
    border-radius: var(--control-radius);
    background: transparent;
    overflow: hidden;
    display: block;
    line-height: 0;
  }
  .att-image-btn img,
  .att-image-loading img {
    width: 100%;
    height: 100%;
    object-fit: cover;
    display: block;
  }
  .att-image-loading img {
    opacity: 0.45;
  }
  .att-image-dot {
    position: absolute;
    inset: 0;
    display: flex;
    align-items: center;
    justify-content: center;
    pointer-events: none;
  }
  .att-image-remove {
    position: absolute;
    top: -6px;
    right: -6px;
    width: 20px;
    height: 20px;
    padding: 0;
    border: 0;
    border-radius: var(--round-radius);
    background: rgba(22, 22, 22, 0.92);
    color: var(--text);
    box-shadow: var(--shadow-raise-md);
    display: inline-flex;
    align-items: center;
    justify-content: center;
  }
  .att-image-remove:hover {
    background: var(--selected);
  }
  .att-chip {
    display: inline-flex;
    align-items: center;
    min-height: 32px;
    max-width: 100%;
    border-radius: var(--control-radius);
    background: var(--surface-inset);
    box-shadow: var(--shadow-inset-sm);
    color: var(--muted);
  }
  .att-chip-main {
    display: inline-flex;
    align-items: center;
    gap: 7px;
    min-width: 0;
    max-width: 260px;
    min-height: 32px;
    padding: 4px 6px 4px 10px;
    border: 0;
    border-radius: var(--control-radius);
    background: transparent;
    color: var(--muted);
    font-size: var(--text-meta);
    text-align: left;
  }
  .att-chip-main.static { cursor: default; }
  .att-chip-main:not(.static):hover { color: var(--text); }
  .att-chip-main.active { color: var(--text); }
  .att-name {
    color: var(--text);
    font-weight: 600;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    min-width: 0;
    flex: 1;
  }
  .att-meta {
    color: var(--muted);
    font-size: var(--text-meta);
    font-variant-numeric: tabular-nums;
    white-space: nowrap;
    flex: none;
  }
  .att-remove {
    width: 24px;
    height: 24px;
    margin-right: 4px;
    padding: 0;
    border: 0;
    border-radius: 6px;
    background: transparent;
    color: var(--muted);
    display: inline-flex;
    align-items: center;
    justify-content: center;
    flex: none;
  }
  .att-remove:hover { background: var(--elevated); color: var(--text); }

  .att-preview {
    border-radius: var(--control-radius);
    background: var(--surface-inset);
    box-shadow: var(--shadow-inset-md);
    overflow: hidden;
    text-align: left;
  }
  .att-preview-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    padding: 7px 10px 7px 12px;
    background: var(--surface-deep);
    font-size: var(--text-meta);
  }
  .att-preview-head.compact {
    justify-content: flex-end;
    padding: 5px 8px;
  }
  .att-preview-title {
    display: inline-flex;
    align-items: center;
    gap: 8px;
    min-width: 0;
    flex: 1;
  }
  .att-preview-name {
    color: var(--text);
    font-weight: 600;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    min-width: 0;
  }
  .att-preview-actions {
    display: inline-flex;
    align-items: center;
    gap: 2px;
    flex: none;
  }
  .att-preview-status {
    padding: 10px 12px;
    color: var(--muted);
    font-size: var(--text-meta);
  }
  .att-preview-body {
    margin: 0;
    padding: 10px 12px;
    max-height: 190px;
    overflow: auto;
    font-family: inherit;
    font-size: var(--text-meta);
    line-height: 1.55;
    color: var(--text);
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
  .att-preview-body.mono {
    font-family: var(--font-mono);
    white-space: pre;
    overflow-wrap: normal;
  }

  .attach-btn {
    width: 32px;
    height: 32px;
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
  .attach-btn:hover:enabled { background: var(--elevated); color: var(--text); }
  .attach-btn:disabled { opacity: 0.45; cursor: default; }
  textarea {
    width: 100%;
    min-height: 24px;
    resize: none;
    field-sizing: content;
    max-height: 160px;
    padding: 0;
    line-height: 1.5;
    color: inherit;
    background: transparent;
    border: 0;
  }
  textarea::placeholder { color: var(--muted); }
  textarea:focus-visible { outline: none; }

  .composer-bar { display: flex; align-items: center; justify-content: space-between; gap: 10px; }
  .composer-left { display: flex; align-items: center; gap: 4px; flex: none; min-width: 0; }
  .composer-right { display: flex; align-items: center; gap: 8px; min-width: 0; }
  .think, .stop, .send, .weights-trigger, .prompt-trigger, .tools-trigger {
    border: 0;
    border-radius: var(--control-radius);
    font-size: var(--text-meta);
    font-weight: 600;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    gap: 7px;
    white-space: nowrap;
  }
  .think { height: 32px; padding: 0 11px; background: transparent; color: var(--muted); }
  .think:hover:enabled { background: var(--elevated); color: var(--text); }
  .think[aria-pressed=true],
  .think[aria-pressed=true]:hover:enabled {
    background: var(--surface-inset);
    color: var(--text);
    box-shadow: var(--shadow-inset-sm);
  }
  .think:disabled { opacity: 0.45; cursor: default; }

  .prompt-menu, .tools-menu { min-width: 0; }
  .prompt-trigger, .tools-trigger {
    height: 32px;
    padding: 0 10px;
    background: transparent;
    color: var(--muted);
    max-width: 164px;
  }
  .prompt-trigger span, .tools-trigger span { overflow: hidden; text-overflow: ellipsis; }
  .prompt-trigger:hover:enabled, .tools-trigger:hover:enabled { background: var(--elevated); color: var(--text); }
  .prompt-trigger.active,
  .prompt-trigger.active:hover:enabled,
  .prompt-trigger.open,
  .prompt-trigger.open:hover:enabled,
  .tools-trigger.active,
  .tools-trigger.active:hover:enabled,
  .tools-trigger.open,
  .tools-trigger.open:hover:enabled {
    background: var(--surface-inset);
    color: var(--text);
    box-shadow: var(--shadow-inset-sm);
  }
  .prompt-trigger:disabled, .tools-trigger:disabled { opacity: 0.45; cursor: default; }

  .prompt-popover, .tools-popover {
    position: absolute;
    left: 0;
    bottom: calc(100% + 8px);
    width: 296px;
    max-width: calc(100vw - 32px);
    background: var(--surface);
    border-radius: var(--card-radius);
    box-shadow: var(--shadow-raise-lg), 0 14px 36px rgba(0, 0, 0, 0.55);
    padding: 6px;
    display: flex;
    flex-direction: column;
    gap: 2px;
    z-index: 15;
  }
  .prompt-list {
    display: flex;
    flex-direction: column;
    gap: 2px;
    max-height: 200px;
    overflow: auto;
  }
  .pop-divider {
    height: 1px;
    background: var(--hairline);
    margin: 4px 0;
  }
  .custom-prompt-editor {
    display: flex;
    flex-direction: column;
    gap: 8px;
    padding: 6px 4px 2px;
  }
  .custom-prompt-editor textarea {
    width: 100%;
    min-height: 76px;
    max-height: 160px;
    padding: 9px 11px;
    border-radius: var(--control-radius);
    background: var(--surface-inset);
    box-shadow: var(--shadow-inset-md);
    font-size: var(--text-meta);
    line-height: 1.5;
  }
  .custom-prompt-editor textarea:focus-visible {
    outline: none;
    box-shadow: var(--shadow-inset-md), inset 0 0 0 1px var(--hairline-focus);
  }
  .custom-prompt-actions {
    display: flex;
    align-items: center;
    justify-content: flex-end;
    gap: 6px;
  }
  .pop-btn {
    height: 30px;
    padding: 0 12px;
    border: 0;
    border-radius: var(--control-radius);
    background: var(--elevated);
    color: var(--text);
    box-shadow: var(--shadow-raise-md);
    font-size: var(--text-meta);
    font-weight: 600;
    white-space: nowrap;
  }
  .pop-btn:hover:enabled { background: var(--selected); }
  .pop-btn.primary {
    background: var(--text);
    color: var(--on-primary);
    font-weight: 700;
    box-shadow: var(--shadow-primary);
  }
  .pop-btn.primary:hover:enabled { background: #ffffff; }
  .pop-btn:disabled { opacity: 0.45; cursor: default; }

  .weights-menu { min-width: 0; }
  .weights-trigger {
    height: 32px;
    padding: 0 10px;
    background: transparent;
    color: var(--muted);
    max-width: 260px;
  }
  .weights-trigger span { overflow: hidden; text-overflow: ellipsis; }
  .weights-trigger:hover { background: var(--elevated); color: var(--text); }
  .weights-trigger.open,
  .weights-trigger.open:hover {
    background: var(--surface-inset);
    color: var(--text);
    box-shadow: var(--shadow-inset-sm);
  }

  .weights-popover {
    position: absolute;
    right: 0;
    bottom: calc(100% + 8px);
    width: 296px;
    max-width: calc(100vw - 32px);
    background: var(--surface);
    border-radius: var(--card-radius);
    box-shadow: var(--shadow-raise-lg), 0 14px 36px rgba(0, 0, 0, 0.55);
    padding: 6px;
    display: flex;
    flex-direction: column;
    gap: 2px;
    z-index: 15;
  }
  .pop-item {
    display: flex;
    align-items: center;
    gap: 9px;
    width: 100%;
    padding: 8px 10px;
    border: 0;
    border-radius: var(--control-radius);
    background: transparent;
    color: var(--muted);
    font-size: var(--text-meta);
    text-align: left;
  }
  .pop-item:hover:enabled { background: var(--elevated); color: var(--text); }
  .pop-item.active,
  .pop-item.active:hover:enabled {
    background: var(--surface-inset);
    color: var(--text);
    box-shadow: var(--shadow-inset-sm);
    font-weight: 600;
  }
  .pop-item:disabled { opacity: 0.5; cursor: wait; }
  .pop-name { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; color: var(--text); }
  .pop-size { font-variant-numeric: tabular-nums; color: var(--muted); flex: none; }
  .pop-footer { display: flex; flex-direction: column; gap: 2px; }
  .pop-footer.spaced { margin-top: 4px; padding-top: 4px; border-top: 1px solid var(--hairline); }
  .pop-action, .pop-link {
    display: flex;
    align-items: center;
    justify-content: space-between;
    width: 100%;
    padding: 8px 10px;
    border: 0;
    border-radius: var(--control-radius);
    background: transparent;
    font-size: var(--text-meta);
    font-weight: 600;
    color: var(--muted);
    text-decoration: none;
    text-align: left;
  }
  .pop-action:hover:enabled, .pop-link:hover { background: var(--elevated); color: var(--text); }
  .pop-action:disabled { opacity: 0.45; cursor: default; }

  .stop { height: 34px; padding: 0 14px; background: var(--elevated); color: var(--text); box-shadow: var(--shadow-raise-md); }
  .stop:hover { background: var(--selected); }
  .send { height: 34px; padding: 0 14px; background: var(--text); color: var(--on-primary); font-weight: 700; box-shadow: var(--shadow-primary); }
  .send:hover:enabled { background: #ffffff; }
  .send:disabled { background: var(--elevated); color: var(--muted); box-shadow: none; opacity: 1; cursor: default; }

  i { display: inline-block; background: var(--muted); width: 6px; height: 6px; border-radius: var(--round-radius); flex: none; }
  i.live { background: var(--live); }
  i.warn { background: var(--warn); }

  .lightbox-backdrop {
    position: fixed;
    inset: 0;
    z-index: 40;
    background: rgba(12, 12, 12, 0.86);
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 20px;
  }
  .lightbox-frame {
    max-width: min(92vw, 960px);
    max-height: 90vh;
    background: var(--surface);
    border-radius: var(--card-radius);
    box-shadow: var(--shadow-raise-lg), 0 18px 48px rgba(0, 0, 0, 0.65);
    padding: 12px;
    display: flex;
    flex-direction: column;
    gap: 10px;
  }
  .lightbox-bar {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    padding: 0 2px;
  }
  .lightbox-title {
    display: inline-flex;
    align-items: center;
    gap: 8px;
    min-width: 0;
    flex: 1;
    font-size: var(--text-meta);
  }
  .lightbox-name {
    color: var(--text);
    font-weight: 600;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .lightbox-meta {
    color: var(--muted);
    font-variant-numeric: tabular-nums;
    white-space: nowrap;
    flex: none;
  }
  .lightbox-close {
    width: 32px;
    height: 32px;
    padding: 0;
    border: 0;
    border-radius: var(--control-radius);
    background: var(--elevated);
    color: var(--text);
    box-shadow: var(--shadow-raise-md);
    display: inline-flex;
    align-items: center;
    justify-content: center;
    flex: none;
  }
  .lightbox-close:hover { background: var(--selected); }
  .lightbox-stage {
    display: flex;
    align-items: center;
    justify-content: center;
    overflow: hidden;
    border-radius: var(--control-radius);
    background: var(--surface-inset);
  }
  .lightbox-stage img {
    display: block;
    max-width: 100%;
    max-height: calc(90vh - 76px);
    object-fit: contain;
  }

  @media (pointer: coarse) {
    .filter {
      min-height: 40px;
      height: auto;
    }
    .filter-clear,
    .row-icon {
      width: 36px;
      height: 36px;
    }
    .row {
      min-height: 42px;
      height: auto;
    }
    .hit-head {
      min-height: 36px;
    }
    .search-retry {
      min-height: 36px;
      padding: 0 12px;
    }
    .attach-btn,
    .think,
    .tools-trigger,
    .prompt-trigger,
    .weights-trigger,
    .send,
    .stop,
    .edit-cancel,
    .lightbox-close {
      min-height: 40px;
    }
    .attach-btn,
    .lightbox-close {
      min-width: 40px;
    }
    .copy-btn {
      min-height: 36px;
      padding: 0 11px;
    }
    .att-remove {
      width: 36px;
      height: 36px;
    }
    .att-image-remove {
      width: 24px;
      height: 24px;
    }
    .att-image-remove::after {
      content: '';
      position: absolute;
      inset: -10px;
    }
    .pop-item,
    .pop-action,
    .pop-link {
      min-height: 42px;
    }
  }

  @media (width < 760px) {
    .thread-tools { display: none; }
    .centered-stage { padding: 14px; }
    .thread { padding: 12px 14px 14px; }
    .thread .column { gap: 18px; }
    .user-turn { max-width: 86%; }
    .user { padding: 10px 14px; }
    .user-images.single .user-image-btn,
    .user-images.single .user-image-btn img {
      max-width: 200px;
      max-height: 180px;
    }
    .user-images.multi .user-image-btn {
      width: 96px;
      height: 96px;
    }
    .edit-card { padding: 12px 12px 10px 14px; }
    footer { padding: 6px 14px 16px; }
    .composer-bar { flex-wrap: wrap; row-gap: 8px; }
    .composer-left { flex: 1 0 100%; gap: 2px; }
    .composer-right { flex: 1 0 100%; justify-content: flex-end; }
    .attach-btn { width: 30px; height: 30px; }
    .think { padding: 0 7px; gap: 5px; }
    .tools-trigger { padding: 0 7px; gap: 5px; }
    .prompt-trigger { max-width: 108px; padding: 0 7px; gap: 5px; }
    .att-chip-main { max-width: calc(100vw - 104px); }
    .prompt-popover, .tools-popover { left: 0; right: 0; width: auto; max-width: none; }
    .weights-menu { max-width: calc(100% - 88px); }
    .weights-trigger { max-width: 100%; }
    .lightbox-backdrop { padding: 12px; }
  }
</style>
