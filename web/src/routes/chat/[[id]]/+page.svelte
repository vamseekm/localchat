<!-- Chat owns the current conversation, its draft, and its active reply stream. -->
<script lang="ts">
  import { afterNavigate, beforeNavigate, goto, replaceState } from '$app/navigation';
  import { onMount, tick } from 'svelte';
  import { HttpError, requestJson } from '$lib/shared/api.js';
  import { sidebarOpen } from '$lib/shared/shell';
  import { readReply } from '$lib/chat/protocol.js';
  import { ordered } from '$lib/settings/editor.js';
  import Reply from '$lib/chat/Reply.svelte';

  type Summary = { id: string; title: string; updated_at: number };
  type Message = { role: 'user' | 'assistant'; content: string };
  type Conversation = Summary & { messages: Message[] };
  type Settings = { active_conversation_id: string | null; enable_thinking: boolean };
  type Health = { status: string; weights_name: string; error?: string };
  type Phase = 'loading' | 'idle' | 'saving' | 'preparing' | 'streaming' | 'failed';
  let phase = $state<Phase>('loading');
  let rows = $state<Summary[]>([]);
  let messages = $state<Message[]>([]);
  let id = $state('');
  let savedSelection: string | null = null;
  let selectionTicket: number | undefined;
  let draft = $state('');
  let rename = $state<string | null>(null);
  let error = $state('');
  let health = $state<Health>();
  let think = $state(true);
  let savingThink = $state(false);
  let prompt: HTMLTextAreaElement;
  let thread: HTMLElement;
  let renameInput = $state<HTMLInputElement>();
  let session = new AbortController();
  let stream: AbortController | undefined;
  let creation: { action: 'new' | 'send'; key: string } | undefined;
  let narrow = $state(false);
  let canChangeConversation = $derived(phase === 'idle' || phase === 'streaming');
  let activeTitle = $derived(rows.find(row => row.id === id)?.title ?? 'New chat');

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
    if (!signal.aborted) rows = list;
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
      } catch (error) {
        if (selectionTicket === ticket && error instanceof HttpError && error.status === 409) {
          selectionTicket = undefined;
        }
        throw error;
      }
    });
  }

  /** Cancel old callbacks before loading another route. */
  function leave() {
    session.abort();
    stream?.abort();
    stream = undefined;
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
    selectionTicket = undefined;
    session = new AbortController();
    const { signal } = session;
    phase = 'loading';
    error = ''; messages = []; rename = null;
    savingThink = false;
    try {
      const [settings] = await Promise.all([ordered(() => json<Settings>('/api/settings', { signal })), refresh(signal)]);
      if (signal.aborted) return;
      think = settings.enable_thinking;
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
        if (!requested) replaceState('/chat/' + encodeURIComponent(key), {});
        if (requested || settings.active_conversation_id !== key) await select(key, signal, 'navigate');
      } else if (requested) {
        replaceState('/chat', {});
        error = 'Conversation not found.';
      }
      if (!signal.aborted) {
        phase = 'idle';
        prompt?.focus();
        await scrollDown();
      }
    } catch (e) {
      if (!signal.aborted) { error = String(e); phase = 'failed'; }
    }
  }

  /** Observe responsive layout and weights readiness until the screen closes. */
  onMount(() => {
    const media = matchMedia('(width < 760px)');
    const resize = () => { narrow = media.matches; };
    resize();
    media.addEventListener('change', resize);
    const control = new AbortController();
    let timer: ReturnType<typeof setTimeout>;
    async function poll() {
      try {
        const value = await json<Health>('/api/weights/status', { signal: control.signal });
        if (!control.signal.aborted) health = value;
      } catch (e) {
        if (!control.signal.aborted) health = { status: 'failed', weights_name: '', error: String(e) };
      }
      if (!control.signal.aborted) timer = setTimeout(poll, 2000);
    }
    void poll();
    return () => { leave(); control.abort(); clearTimeout(timer); media.removeEventListener('change', resize); };
  });

  /** Close the drawer when a thread is selected. */
  function closeDrawer() { if (narrow) sidebarOpen.set(false); }

  /** Group saved threads by local calendar date. */
  function bucket(time: number) {
    const today = new Date(); today.setHours(0, 0, 0, 0);
    if (time >= +today) return 'Today';
    today.setDate(today.getDate() - 1);
    return time >= +today ? 'Yesterday' : 'Earlier';
  }

  /** Keep the same key when the server commits a creation but its response is lost. */
  async function create(action: 'new' | 'send', signal: AbortSignal) {
    if (creation?.action !== action) {
      const bytes = crypto.getRandomValues(new Uint8Array(16));
      creation = { action, key: Array.from(bytes, b => b.toString(16).padStart(2, '0')).join('') };
    }
    const conv = await json<Conversation>('/api/conversations', {
      method: 'POST', headers: { 'Idempotency-Key': creation.key }, body: {}, signal
    });
    if (!signal.aborted) creation = undefined;
    return conv;
  }

  /** Create, rename, or delete one thread and restore the corresponding route. */
  async function change(action: 'new' | 'rename' | 'delete') {
    if (!canChangeConversation) return;
    const { signal } = session;
    if (action === 'rename' && !rename?.trim()) { rename = null; return; }
    stream?.abort();
    stream = undefined;
    phase = 'saving'; error = '';
    try {
      if (action === 'new') {
        const conv = await create('new', signal);
        if (!signal.aborted) { closeDrawer(); await goto('/chat/' + encodeURIComponent(conv.id)); }
      } else if (action === 'delete') {
        await requestJson(path(), { method: 'DELETE', signal });
        if (!signal.aborted) { closeDrawer(); await goto('/chat'); }
      } else {
        await requestJson(path(), { method: 'PATCH', body: { title: rename!.trim() }, signal });
        await refresh(signal);
        if (!signal.aborted) { rename = null; prompt.focus(); }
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
      const saved = await ordered(() => json<Settings>('/api/settings', { method: 'PATCH', body: { enable_thinking: enabled } }));
      if (!signal.aborted) think = saved.enable_thinking;
    } catch (e) { if (!signal.aborted) error = String(e); }
    finally { if (!signal.aborted) savingThink = false; }
  }

  /** Follow the newest turn after Svelte updates the thread. */
  async function scrollDown() { await tick(); if (thread) thread.scrollTop = thread.scrollHeight; }

  /** Release a pending send immediately. Dispatched turns finish through stream cleanup. */
  function stop() {
    stream?.abort();
    if (phase !== 'preparing') return;
    stream = undefined;
    phase = 'idle';
    prompt.focus();
  }

  /** Show the user turn immediately and accept tokens only for this session. */
  async function send() {
    const content = draft.trim();
    if (!content || phase !== 'idle' || savingThink) return;
    const { signal } = session;
    const reply = new AbortController();
    stream = reply;
    phase = 'preparing'; error = '';
    try {
      if (!id) {
        const conv = await create('send', reply.signal);
        if (reply.signal.aborted) return;
        id = conv.id;
        rows = [conv, ...rows.filter(row => row.id !== conv.id)];
        replaceState('/chat/' + encodeURIComponent(id), {});
      }
      await select(id, reply.signal, 'send');
      if (reply.signal.aborted) return;
      // Commit the draft to the visible thread only when dispatch starts.
      phase = 'streaming'; draft = '';
      messages.push({ role: 'user', content }, { role: 'assistant', content: '' });
      void scrollDown();
      const response = await fetch(path() + '/messages', {
        method: 'POST', headers: { 'Content-Type': 'application/json', Accept: 'text/event-stream' },
        body: JSON.stringify({ content }), signal: reply.signal
      });
      await readReply(response, token => {
        if (reply.signal.aborted || signal.aborted) return;
        const follow = thread.scrollHeight - thread.scrollTop - thread.clientHeight < 60;
        messages[messages.length - 1].content += token;
        if (follow) void scrollDown();
      });
    } catch (e) { if (!reply.signal.aborted && !signal.aborted) error = String(e); }
    finally {
      if (!signal.aborted && stream === reply) {
        if (phase === 'streaming') {
          if (!messages.at(-1)?.content) messages.pop();
          try { await refresh(signal); } catch (e) { if (!signal.aborted) error = String(e); }
        }
        if (!signal.aborted && stream === reply) { stream = undefined; phase = 'idle'; prompt.focus(); }
      }
    }
  }
</script>

<svelte:window onkeydown={e => { if (e.key === 'Escape' && rename === null) closeDrawer(); }} />
<div class="layout">
  {#if $sidebarOpen}
    {#if narrow}<button class="backdrop" aria-label="Close conversations" onclick={closeDrawer}></button>{/if}
    <aside aria-label="Conversations">
      <button class="new" disabled={phase === 'saving' || phase === 'preparing' || phase === 'loading'} onclick={() => change('new')}>+ New chat</button>
      {#each rows as row, index (row.id)}
        {#if index === 0 || bucket(rows[index - 1].updated_at) !== bucket(row.updated_at)}
          <h2>{bucket(row.updated_at)}</h2>
        {/if}
        <div class:selected={row.id === id} class="row">
          {#if row.id === id && rename !== null}
            <form onsubmit={e => { e.preventDefault(); void change('rename'); }}>
              <input aria-label="Conversation title" bind:this={renameInput} bind:value={rename}
                onkeydown={e => { if (e.key === 'Escape') { e.stopPropagation(); rename = null; prompt.focus(); } }} />
              <button disabled={phase === 'saving'}>Save</button>
            </form>
          {:else}
            <a href={'/chat/' + encodeURIComponent(row.id)} aria-current={id === row.id ? 'page' : undefined}
              onclick={closeDrawer}>{row.title}</a>
            {#if id === row.id}
              <button disabled={phase !== 'idle'} onclick={async () => { rename = row.title; await tick(); renameInput?.select(); }}>Edit</button>
              <button class="delete" disabled={!canChangeConversation} aria-label="Delete conversation" onclick={() => change('delete')}>Del</button>
            {/if}
          {/if}
        </div>
      {/each}
    </aside>
  {/if}
  <section aria-label="Chat" inert={narrow && $sidebarOpen}>
    {#if narrow}
      <div class="strip">
        <button onclick={() => sidebarOpen.set(true)}>{activeTitle}</button>
        <button disabled={phase === 'saving' || phase === 'preparing' || phase === 'loading'} onclick={() => change('new')}>+ New</button>
      </div>
    {/if}
    <div class="thread" bind:this={thread}>
      <div class="column">
        {#if phase === 'loading'}<div role="status">Loading...</div>{/if}
        {#if health?.error}<div role="alert">{health.error}</div>{/if}
        {#if error}<div role="alert">{error}</div>{/if}
        {#if phase === 'failed'}<button onclick={() => load(decodeURIComponent(location.pathname.split('/')[2] ?? ''), id)}>Retry</button>{/if}
        {#if !messages.length && health?.status === 'unloaded'}<a class="open" href="/weights">Open Weights</a>{/if}
        {#each messages as message, i (message)}
          {#if message.role === 'user'}<div class="user">{message.content}</div>
          {:else}<Reply content={message.content} live={phase === 'streaming' && i === messages.length - 1} />{/if}
        {/each}
      </div>
    </div>
    <footer><div class="column">
      <div class="composer">
        <textarea aria-label="Message" placeholder="Type a prompt..." rows="1" readonly={phase === 'preparing'} bind:value={draft} bind:this={prompt}
          onkeydown={e => {
            if (e.key === 'Enter' && !e.shiftKey && !e.isComposing) { e.preventDefault(); void send(); }
          }}></textarea>
        <button aria-pressed={think} disabled={savingThink || phase === 'loading' || phase === 'failed'}
          onclick={toggleThink}><i class:live={think}></i>Think</button>
        {#if phase === 'preparing' || phase === 'streaming'}
          <button onclick={stop}>■ Stop</button>
        {:else}
          <button class="send" disabled={!draft.trim() || phase !== 'idle' || savingThink} onclick={send}>Send</button>
        {/if}
      </div>
      {#if health?.weights_name.trim() && ['ready','loading'].includes(health.status)}
        <a class="weights" href="/weights"><i class:live={health.status === 'ready'}></i>{health.status === 'ready' ? health.weights_name : 'Loading ' + health.weights_name + '...'}</a>
      {/if}
    </div></footer>
  </section>
</div>

<style>
  .layout,section,aside { height:100%; min-height:0; }
  .layout { position:relative; display:flex; font-size:14px; }
  section { flex:1; min-width:0; display:flex; flex-direction:column; }
  aside { width:248px; padding:12px; background:var(--surface); border-right:1px solid var(--border); overflow:auto; }
  button,.open,input { background:var(--surface); color:var(--text); border:1px solid var(--border); border-radius:var(--control-radius); padding:5px 9px; font-size:13px; }
  button:hover,a:hover { background:var(--elevated); }
  button:disabled { cursor:default; }
  a { color:inherit; text-decoration:none; }
  .new,.strip button:first-child { width:100%; text-align:left; }
  h2,.weights { color:var(--muted); font-size:12px; }
  h2 { margin:20px 6px 6px; }
  .row,.row form,.strip,.composer { display:flex; align-items:center; gap:6px; }
  .row { border-radius:var(--control-radius); padding:4px; }
  .row.selected { background:var(--elevated); }
  .row a,.strip button:first-child { flex:1; min-width:0; text-overflow:ellipsis; white-space:nowrap; overflow:hidden; }
  .row a { padding:5px 2px; }
  .row button { padding:2px 5px; font-size:12px; }
  .delete:disabled { background:var(--surface); opacity:.55; }
  .row form,.row input { min-width:0; width:100%; }
  .strip { gap:10px; padding:8px 14px; border-bottom:1px solid var(--border); }
  .strip button { min-height:30px; font-weight:bold; white-space:nowrap; }
  .thread { flex:1; overflow:auto; padding:24px 20px; }
  .column { max-width:720px; margin:auto; }
  .thread .column { display:flex; align-items:flex-start; flex-direction:column; gap:20px; }
  .user,[role=alert] { background:var(--surface); border:1px solid var(--border); border-radius:var(--card-radius); padding:12px 14px; }
  .user { width:100%; line-height:22px; white-space:pre-wrap; overflow-wrap:anywhere; max-width:100%; }
  footer { border-top:1px solid var(--border); padding:14px 20px; }
  .composer { padding:8px 12px; gap:8px; border:1px solid var(--border-strong); border-radius:var(--composer-radius); background:var(--surface); }
  textarea { flex:1; min-width:0; resize:none; field-sizing:content; max-height:140px; padding:5px 4px; color:inherit; background:transparent; border:none; }
  textarea:focus-visible { outline:none; }
  .composer:has(textarea:focus-visible) { border-color:#565656; }
  .composer button { display:inline-flex; align-items:center; gap:6px; font-weight:bold; min-height:30px; }
  .composer [aria-pressed=true] { background:var(--elevated); }
  .composer .send { min-height:34px; padding-inline:14px; }
  .send:hover { background:white; }
  .send { background:var(--text); color:var(--canvas); }
  .weights { display:block; width:fit-content; max-width:100%; margin:7px 4px 0; overflow:hidden; text-overflow:ellipsis; white-space:nowrap; }
  i { display:inline-block; background:var(--muted); width:6px; height:6px; border-radius:50%; }
  .weights i { margin-right:6px; }
  i.live { background:var(--live); }
  @media (width < 760px) {
    aside { position:absolute; z-index:2; width:min(268px,85%); }
    .backdrop { position:absolute; inset:0; z-index:1; background:#0009; border:0; }
    .thread { padding:18px 14px; }
    footer { padding:12px 14px 14px; }
  }
</style>
