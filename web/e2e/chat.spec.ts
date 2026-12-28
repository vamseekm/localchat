// Exercise the real composer and router with controlled HTTP responses.
import { expect, test, type Page } from '@playwright/test';

/** Model committed creates, selection writes and message dispatch at the HTTP boundary. */
async function chatApi(page: Page, hold: 'create' | 'select' | 'late' | 'reject') {
  const held = Promise.withResolvers<void>();
  const release = Promise.withResolvers<void>();
  const finished = Promise.withResolvers<void>();
  const keys: string[] = [];
  const selections: string[] = [];
  const messages: string[] = [];
  const chat = { id: 'first', title: 'New chat', updated_at: 1, messages: [] };
  const other = { ...chat, id: 'other', title: 'Other chat' };
  const initialRows = hold === 'late' || hold === 'select' ? [other] : [];
  let active: string | null = null;
  let issued = 0;
  const settings = () => ({ active_conversation_id: active, enable_thinking: true });

  await page.route('**/api/**', async route => {
    const request = route.request();
    const path = new URL(request.url()).pathname;
    if (path === '/api/conversations' && request.method() === 'POST') {
      keys.push(request.headers()['idempotency-key']);
      if (hold === 'create' && keys.length === 1) {
        held.resolve();
        await release.promise;
        await route.fulfill({ json: chat });
        finished.resolve();
        return;
      }
      await route.fulfill({ json: chat });
    } else if (path === '/api/settings/selection-tickets') {
      await route.fulfill({ json: ++issued });
    } else if (path === '/api/settings') {
      if (request.method() === 'PATCH') {
        const key = request.postDataJSON().active_conversation_id;
        selections.push(key);
        if ((hold === 'select' || hold === 'late') && selections.length === 1) {
          held.resolve();
          await release.promise;
          if (hold === 'select') {
            await route.fulfill({ status: 503, body: 'Late selection error' });
          } else {
            active = key;
            await route.fulfill({ json: settings() });
          }
          finished.resolve();
          return;
        }
        if (hold === 'reject') {
          if (selections.length === 1) {
            await route.fulfill({ status: 503, body: 'Selection unavailable' });
            return;
          }
          await release.promise;
        }
        active = key;
      }
      await route.fulfill({ json: settings() });
    } else if (path.endsWith('/messages')) {
      messages.push(request.postDataJSON().content);
      await route.fulfill({ contentType: 'text/event-stream', body: 'data: {"type":"done"}\n\n' });
    } else if (path === '/api/conversations') {
      await route.fulfill({ json: keys.length ? [chat, other] : initialRows });
    } else if (path === '/api/conversations/other') {
      await route.fulfill({ json: other });
    } else if (path === '/api/weights/status') {
      await route.fulfill({ json: { status: 'unloaded', weights_name: '' } });
    } else {
      await route.fulfill({ json: { weights: [] } });
    }
  });
  return { held, release, finished, keys, selections, messages };
}

/** Check the settings response, saved route and active link after reload. */
async function expectSavedOtherChat(page: Page) {
  const settings = await page.evaluate(async () => (await fetch('/api/settings')).json());
  expect(settings.active_conversation_id).toBe('other');
  await page.goto('/chat');
  await expect(page).toHaveURL(/\/chat\/other$/);
  await expect(page.getByRole('textbox', { name: 'Message' })).toBeFocused();
  await expect(page.getByRole('link', { name: 'Other chat' })).toHaveAttribute('aria-current', 'page');
}

for (const hold of ['create', 'select', 'late'] as const) {
  test(`Stop unlocks the composer while ${hold} is pending`, async ({ page }) => {
    const api = await chatApi(page, hold);
    await page.goto(hold === 'create' ? '/chat' : '/chat/missing');
    const draft = page.getByRole('textbox', { name: 'Message' });
    const send = page.getByRole('button', { name: 'Send', exact: true });
    try {
      await draft.fill(' Original ');
      await send.click();
      await api.held.promise;
      await page.getByRole('button', { name: /Stop/ }).click();
      await expect(draft).toBeEditable();
      await expect(draft).toHaveValue(' Original ');
      await expect(page.locator('.thread .user')).toHaveCount(0);

      await draft.fill('Edited');
      await send.click();
      if (hold !== 'create') api.release.resolve();
      await expect(page.locator('.thread .user')).toHaveText('Edited');
      await expect(send).toBeVisible();
      expect(api.messages).toEqual(['Edited']);
      expect(api.selections).toEqual(hold === 'select' ? ['first', 'first'] : ['first']);
      expect(api.keys).toHaveLength(hold === 'create' ? 2 : 1);
      expect(api.keys[0]).toBeTruthy();
      expect(new Set(api.keys).size).toBe(1);

      await page.getByRole('link', { name: 'Other chat' }).click();
      await expect(draft).toBeFocused();
      await draft.fill('Next draft');
      api.release.resolve();
      await api.finished.promise;
      await expect(page).toHaveURL(/\/chat\/other$/);
      await expect(draft).toHaveValue('Next draft');
      await expect(page.getByRole('alert')).toHaveCount(0);
      await expectSavedOtherChat(page);
      expect(api.messages).toEqual(['Edited']);
    } finally {
      api.release.resolve();
    }
  });
}

for (const hold of ['late', 'select'] as const) {
  test(`Navigation after a held ${hold} write skips the canceled retry`, async ({ page }) => {
    const api = await chatApi(page, hold);
    const draft = page.getByRole('textbox', { name: 'Message' });
    const send = page.getByRole('button', { name: 'Send', exact: true });
    try {
      // Start a first send on an empty thread with another chat in the sidebar.
      await page.goto('/chat/missing');
      await draft.fill('Original');
      await send.click();
      await api.held.promise;
      await page.getByRole('button', { name: /Stop/ }).click();
      await expect(draft).toHaveValue('Original');
      await draft.fill('Edited');
      await send.click();
      await page.getByRole('link', { name: 'Other chat' }).click();
      await expect(page).toHaveURL(/\/chat\/other$/);
      api.release.resolve();
      await api.finished.promise;
      await expect(draft).toBeFocused();
      await expectSavedOtherChat(page);
      expect(api.selections).toEqual(['first', 'other']);
      expect(api.messages).toEqual([]);
      expect(api.keys).toHaveLength(1);
    } finally {
      api.release.resolve();
    }
  });
}

test('Retry saves the rejected selection before sending the message', async ({ page }) => {
  const api = await chatApi(page, 'reject');
  await page.goto('/chat');
  const draft = page.getByRole('textbox', { name: 'Message' });
  const send = page.getByRole('button', { name: 'Send', exact: true });
  try {
    await draft.fill('First turn');
    await send.click();
    await expect(page.getByRole('alert')).toContainText('Selection unavailable');
    await expect(draft).toHaveValue('First turn');
    await expect(draft).toBeEditable();
    expect(api.messages).toEqual([]);

    await send.click();
    await expect.poll(() => api.selections).toEqual(['first', 'first']);
    expect(api.messages).toEqual([]);
    api.release.resolve();
    await expect(page.locator('.thread .user')).toHaveText('First turn');
    await expect(send).toBeVisible();
    expect(api.keys).toHaveLength(1);
    expect(api.messages).toEqual(['First turn']);
  } finally {
    api.release.resolve();
  }
});

for (const destination of ['empty', 'existing'] as const) {
  test(`Retry resolves an empty composer to ${destination} after read failures`, async ({ page }) => {
    await chatApi(page, 'create');
    const held = Promise.withResolvers<void>();
    const release = Promise.withResolvers<void>();
    let reads = 0;
    await page.route('**/api/settings', async route => {
      if (route.request().method() !== 'GET') return route.fallback();
      if (++reads <= 2) return route.fulfill({ status: 503, body: 'Settings unavailable' });
      held.resolve();
      await release.promise;
      return route.fallback();
    });
    const draft = page.getByRole('textbox', { name: 'Message' });
    const retry = page.getByRole('button', { name: 'Retry' });
    try {
      await page.goto('/chat');
      await expect(retry).toBeVisible();
      await draft.fill('  Unsent\ntext  ');
      await retry.click();
      await expect(retry).toBeVisible();
      await expect(draft).toHaveValue('  Unsent\ntext  ');
      if (destination === 'existing') {
        await page.route('**/api/conversations', route =>
          route.fulfill({ json: [{ id: 'other', title: 'Other chat', updated_at: 1 }] }));
        await page.route('**/api/conversations/other', route =>
          route.fulfill({ status: 503, body: 'Conversation unavailable' }), { times: 1 });
      }
      await retry.click();
      await held.promise;
      await expect(draft).toHaveValue('  Unsent\ntext  ');
      await draft.fill('  Edited\nwhile waiting  ');
      release.resolve();
      if (destination === 'existing') {
        await expect(retry).toBeVisible();
        await expect(draft).toHaveValue('  Edited\nwhile waiting  ');
        await retry.click();
      }
      await expect(page.getByRole('button', { name: 'Think' })).toBeEnabled();
      await expect(page).toHaveURL(destination === 'empty' ? /\/chat$/ : /\/chat\/other$/);
      await expect(draft).toHaveValue(destination === 'empty' ? '  Edited\nwhile waiting  ' : '');
    } finally {
      release.resolve();
    }
  });
}

test('Web toggle defaults on, persists changes, and reply renders cited sources', async ({ page }) => {
  let webEnabled = true;
  const chat = { id: 'web-chat', title: 'New chat', updated_at: 1, messages: [] as unknown[] };
  await page.route('**/api/**', async route => {
    const request = route.request();
    const path = new URL(request.url()).pathname;
    if (path === '/api/settings') {
      if (request.method() === 'PATCH') {
        const body = request.postDataJSON();
        if (typeof body.enable_web_search === 'boolean') webEnabled = body.enable_web_search;
      }
      await route.fulfill({
        json: { active_conversation_id: chat.id, enable_thinking: true, enable_web_search: webEnabled }
      });
    } else if (path === '/api/settings/selection-tickets') {
      await route.fulfill({ json: 1 });
    } else if (path === '/api/conversations') {
      await route.fulfill({ json: [chat] });
    } else if (path === `/api/conversations/${chat.id}`) {
      await route.fulfill({ json: chat });
    } else if (path === `/api/conversations/${chat.id}/messages`) {
      const sources = [{ title: 'Rust Docs', url: 'https://doc.rust-lang.org' }];
      chat.messages = [
        { role: 'user', content: 'What is Rust?' },
        { role: 'assistant', content: 'Rust is a systems language [1].', sources }
      ];
      await route.fulfill({
        contentType: 'text/event-stream',
        body: [
          'data: {"type":"research_status","data":{"phase":"searching","detail":"what is rust"}}',
          `data: ${JSON.stringify({ type: 'sources', data: sources })}`,
          'data: {"type":"token","data":"Rust is a systems language [1]."}',
          'data: {"type":"done"}'
        ].join('\n\n') + '\n\n'
      });
    } else if (path === '/api/weights/status') {
      await route.fulfill({ json: { status: 'ready', weights_name: 'Test Weights' } });
    } else {
      await route.fulfill({ json: { weights: [] } });
    }
  });

  await page.goto(`/chat/${chat.id}`);
  const toolsTrigger = page.getByRole('button', { name: 'Tools', exact: true });
  await toolsTrigger.click();
  const toolsMenu = page.getByRole('menu', { name: 'Tools' });
  const webItem = toolsMenu.getByRole('menuitemcheckbox', { name: 'Web search' });
  await expect(webItem).toHaveAttribute('aria-checked', 'true');
  await webItem.click();
  await expect(webItem).toHaveAttribute('aria-checked', 'false');
  await webItem.click();
  await expect(webItem).toHaveAttribute('aria-checked', 'true');
  await page.keyboard.press('Escape');

  await page.getByRole('textbox', { name: 'Message' }).fill('What is Rust?');
  await page.getByRole('button', { name: 'Send', exact: true }).click();
  await expect(page.getByText('Rust is a systems language [1].')).toBeVisible();
  const sourceLink = page.getByRole('link', { name: /Rust Docs/ });
  await expect(sourceLink).toHaveAttribute('href', 'https://doc.rust-lang.org');

  await page.reload();
  await page.getByRole('button', { name: 'Tools', exact: true }).click();
  await expect(
    page.getByRole('menu', { name: 'Tools' }).getByRole('menuitemcheckbox', { name: 'Web search' })
  ).toHaveAttribute('aria-checked', 'true');
  await page.keyboard.press('Escape');
  await expect(page.getByRole('link', { name: /Rust Docs/ })).toBeVisible();
});

test('Regenerate appears only on the last assistant reply, syncs IDs in place, and persists across reload', async ({ page }) => {
  const regenBodies: unknown[] = [];
  let nextId = 21;
  const chat = {
    id: 'regen-chat',
    title: 'WAL discussion',
    updated_at: 1,
    messages: [
      { id: 10, role: 'user', content: 'First question' },
      { id: 11, role: 'assistant', content: 'First answer' },
      { id: 12, role: 'user', content: 'Second question' },
      { id: 20, role: 'assistant', content: 'Initial second answer' }
    ] as { id: number; role: string; content: string; sources?: { title: string; url: string }[] }[]
  };
  await page.route('**/api/**', async route => {
    const request = route.request();
    const path = new URL(request.url()).pathname;
    if (path === '/api/settings') {
      await route.fulfill({ json: { active_conversation_id: chat.id, enable_thinking: true } });
    } else if (path === '/api/settings/selection-tickets') {
      await route.fulfill({ json: 1 });
    } else if (path === '/api/conversations') {
      await route.fulfill({ json: [chat] });
    } else if (path === `/api/conversations/${chat.id}`) {
      await route.fulfill({ json: chat });
    } else if (path === `/api/conversations/${chat.id}/regenerate`) {
      regenBodies.push(request.postDataJSON());
      const replyId = nextId++;
      const replyText = replyId === 21 ? 'Fresh second answer' : 'Third version answer';
      const sources = replyId === 21 ? [{ title: 'SQLite WAL', url: 'https://www.sqlite.org/wal.html' }] : [];
      chat.messages[chat.messages.length - 1] = {
        id: replyId,
        role: 'assistant',
        content: replyText,
        sources
      };
      const frames = [
        ...(sources.length ? [`data: ${JSON.stringify({ type: 'sources', data: sources })}`] : []),
        `data: ${JSON.stringify({ type: 'token', data: replyText })}`,
        'data: {"type":"done"}'
      ];
      await route.fulfill({ contentType: 'text/event-stream', body: frames.join('\n\n') + '\n\n' });
    } else if (path === `/api/conversations/${chat.id}/messages`) {
      const content = request.postDataJSON().content;
      const userId = nextId++;
      const replyId = nextId++;
      chat.messages.push(
        { id: userId, role: 'user', content },
        { id: replyId, role: 'assistant', content: 'Sent answer' }
      );
      await route.fulfill({
        contentType: 'text/event-stream',
        body: 'data: {"type":"token","data":"Sent answer"}\n\ndata: {"type":"done"}\n\n'
      });
    } else if (path === '/api/weights/status') {
      await route.fulfill({ json: { status: 'ready', weights_name: 'Test Weights' } });
    } else {
      await route.fulfill({ json: { weights: [] } });
    }
  });

  await page.goto(`/chat/${chat.id}`);
  await expect(page.getByRole('button', { name: 'Copy reply' })).toHaveCount(2);
  await expect(page.getByRole('button', { name: 'Regenerate reply' })).toHaveCount(1);

  // Unsent composer text stays intact across regeneration.
  const draft = page.getByRole('textbox', { name: 'Message' });
  await draft.fill('Keep my draft');
  await page.getByRole('button', { name: 'Regenerate reply' }).click();
  await expect(page.getByText('Fresh second answer')).toBeVisible();
  await expect(page.getByText('Initial second answer')).toHaveCount(0);
  await expect(page.getByRole('link', { name: /SQLite WAL/ })).toBeVisible();
  await expect(draft).toHaveValue('Keep my draft');
  expect(regenBodies).toEqual([{ expected_message_id: 20 }]);

  // Back-to-back regenerate uses the in-place synced ID (21) without requiring a reload.
  await page.getByRole('button', { name: 'Regenerate reply' }).click();
  await expect(page.getByText('Third version answer')).toBeVisible();
  expect(regenBodies).toEqual([{ expected_message_id: 20 }, { expected_message_id: 21 }]);

  // Persisted replacement survives reload.
  await page.reload();
  await expect(page.getByText('Third version answer')).toBeVisible();
  await expect(page.getByRole('button', { name: 'Regenerate reply' })).toHaveCount(1);

  // Immediate Regenerate after Send carries the newly synced persisted ID.
  await draft.fill('Third question');
  await page.getByRole('button', { name: 'Send', exact: true }).click();
  await expect(page.getByText('Sent answer')).toBeVisible();
  await page.getByRole('button', { name: 'Regenerate reply' }).click();
  await expect.poll(() => regenBodies.length).toBe(3);
  expect(regenBodies[2]).toEqual({ expected_message_id: 24 });
});

test('Regenerate handles thinking-only stopped replies, pre-token stop, errors, and 409 conflicts', async ({ page }) => {
  const held = Promise.withResolvers<void>();
  const release = Promise.withResolvers<void>();
  let mode: 'think_fix' | 'hold' | 'sse_error' | 'conflict' = 'think_fix';
  const chat = {
    id: 'edge-chat',
    title: 'Edge cases',
    updated_at: 1,
    messages: [
      { id: 1, role: 'user', content: 'Solve this' },
      { id: 2, role: 'assistant', content: '<think>Stopped before any answer' }
    ]
  };
  await page.route('**/api/**', async route => {
    const request = route.request();
    const path = new URL(request.url()).pathname;
    if (path === '/api/settings') {
      await route.fulfill({ json: { active_conversation_id: chat.id, enable_thinking: true } });
    } else if (path === '/api/settings/selection-tickets') {
      await route.fulfill({ json: 1 });
    } else if (path === '/api/conversations') {
      await route.fulfill({ json: [chat] });
    } else if (path === `/api/conversations/${chat.id}`) {
      await route.fulfill({ json: chat });
    } else if (path === `/api/conversations/${chat.id}/regenerate`) {
      if (mode === 'think_fix') {
        chat.messages[1] = { id: 3, role: 'assistant', content: 'Completed answer.' };
        await route.fulfill({
          contentType: 'text/event-stream',
          body: 'data: {"type":"token","data":"Completed answer."}\n\ndata: {"type":"done"}\n\n'
        });
      } else if (mode === 'hold') {
        held.resolve();
        await release.promise;
        await route.abort('failed');
      } else if (mode === 'sse_error') {
        await route.fulfill({
          contentType: 'text/event-stream',
          body: 'data: {"type":"error","data":"Download weights on the Weights page to run locally."}\n\n'
        });
      } else {
        await route.fulfill({
          status: 409,
          body: 'The last assistant reply changed. Reload the chat and try again.'
        });
      }
    } else if (path === '/api/weights/status') {
      await route.fulfill({ json: { status: 'ready', weights_name: 'Test Weights' } });
    } else {
      await route.fulfill({ json: { weights: [] } });
    }
  });

  try {
    // 1. Thinking-only stopped reply hides Copy but still exposes Regenerate.
    await page.goto(`/chat/${chat.id}`);
    await expect(page.getByRole('button', { name: 'Copy reply' })).toHaveCount(0);
    await expect(page.getByRole('button', { name: 'Regenerate reply' })).toBeVisible();
    await page.getByRole('button', { name: 'Regenerate reply' }).click();
    await expect(page.getByText('Completed answer.')).toBeVisible();
    await expect(page.getByRole('button', { name: 'Copy reply' })).toBeVisible();

    // 2. Pre-token Stop restores the prior reply without showing an alert.
    mode = 'hold';
    await page.getByRole('button', { name: 'Regenerate reply' }).click();
    await held.promise;
    await expect(page.getByRole('button', { name: 'Regenerate reply' })).toHaveCount(0);
    await page.getByRole('button', { name: /Stop/ }).click();
    await expect(page.getByText('Completed answer.')).toBeVisible();
    await expect(page.getByRole('alert')).toHaveCount(0);
    await expect(page.getByRole('button', { name: 'Regenerate reply' })).toBeVisible();

    // 3. Pre-token SSE error (e.g. unloaded weights) restores the prior reply and shows an alert.
    mode = 'sse_error';
    await page.getByRole('button', { name: 'Regenerate reply' }).click();
    await expect(page.getByRole('alert')).toContainText('Weights page');
    await expect(page.getByText('Completed answer.')).toBeVisible();

    // 4. HTTP 409 conflict restores the prior reply and shows the conflict alert.
    mode = 'conflict';
    await page.getByRole('button', { name: 'Regenerate reply' }).click();
    await expect(page.getByRole('alert')).toContainText('changed');
    await expect(page.getByText('Completed answer.')).toBeVisible();
  } finally {
    release.resolve();
  }
});

test('Edit user message opens inline card, dims downstream turns, syncs IDs, and persists across reload', async ({ page }) => {
  const editCalls: { messageId: string; body: unknown }[] = [];
  let nextId = 20;
  let thinkEnabled = true;
  const chat = {
    id: 'edit-chat',
    title: 'First question',
    updated_at: 1,
    messages: [
      { id: 10, role: 'user', content: 'First question' },
      { id: 11, role: 'assistant', content: 'First answer' },
      { id: 12, role: 'user', content: 'Second question' },
      { id: 13, role: 'assistant', content: 'Second answer' },
      { id: 14, role: 'user', content: 'Third question' },
      { id: 15, role: 'assistant', content: 'Third answer' }
    ] as { id: number; role: string; content: string; sources?: { title: string; url: string }[] }[]
  };

  await page.route('**/api/**', async route => {
    const request = route.request();
    const path = new URL(request.url()).pathname;
    const editMatch = path.match(/^\/api\/conversations\/edit-chat\/messages\/(\d+)\/edit$/);
    if (path === '/api/settings') {
      if (request.method() === 'PATCH') {
        const body = request.postDataJSON();
        if (typeof body.enable_thinking === 'boolean') thinkEnabled = body.enable_thinking;
      }
      await route.fulfill({ json: { active_conversation_id: chat.id, enable_thinking: thinkEnabled } });
    } else if (path === '/api/settings/selection-tickets') {
      await route.fulfill({ json: 1 });
    } else if (path === '/api/conversations') {
      await route.fulfill({ json: [chat] });
    } else if (path === `/api/conversations/${chat.id}`) {
      await route.fulfill({ json: chat });
    } else if (editMatch) {
      const messageId = editMatch[1];
      const body = request.postDataJSON();
      editCalls.push({ messageId, body });
      const idx = chat.messages.findIndex(m => String(m.id) === messageId);
      const userId = nextId++;
      const assistantId = nextId++;
      const replyText =
        editCalls.length === 1
          ? 'Fresh second answer'
          : editCalls.length === 2
            ? 'Second answer v3'
            : editCalls.length === 3
              ? 'Fresh opening answer'
              : 'Edited sent reply';
      const sources =
        editCalls.length === 1
          ? [{ title: 'SQLite WAL', url: 'https://www.sqlite.org/wal.html' }]
          : [];
      chat.messages = [
        ...chat.messages.slice(0, idx),
        { id: userId, role: 'user', content: body.content.trim() },
        { id: assistantId, role: 'assistant', content: replyText, sources }
      ];
      if (idx === 0) chat.title = body.content.trim();
      const frames = [
        ...(sources.length ? [`data: ${JSON.stringify({ type: 'sources', data: sources })}`] : []),
        `data: ${JSON.stringify({ type: 'token', data: replyText })}`,
        'data: {"type":"done"}'
      ];
      await route.fulfill({ contentType: 'text/event-stream', body: frames.join('\n\n') + '\n\n' });
    } else if (path === `/api/conversations/${chat.id}/messages`) {
      const content = request.postDataJSON().content;
      const userId = nextId++;
      const assistantId = nextId++;
      chat.messages.push(
        { id: userId, role: 'user', content },
        { id: assistantId, role: 'assistant', content: 'Newly sent reply' }
      );
      await route.fulfill({
        contentType: 'text/event-stream',
        body: 'data: {"type":"token","data":"Newly sent reply"}\n\ndata: {"type":"done"}\n\n'
      });
    } else if (path === '/api/weights/status') {
      await route.fulfill({ json: { status: 'ready', weights_name: 'Test Weights' } });
    } else {
      await route.fulfill({ json: { weights: [] } });
    }
  });

  await page.goto(`/chat/${chat.id}`);
  const editButtons = page.getByRole('button', { name: 'Edit message' });
  await expect(editButtons).toHaveCount(3);

  // Unsent bottom composer text stays intact and composer toggles remain usable while editing.
  const composerDraft = page.getByRole('textbox', { name: 'Message', exact: true });
  await composerDraft.fill('Unsent follow-up');
  await editButtons.nth(1).click();

  const editCard = page.locator('.edit-card');
  const editBox = page.getByRole('textbox', { name: 'Edit message' });
  const editSend = editCard.getByRole('button', { name: 'Send', exact: true });
  await expect(editCard).toBeVisible();
  await expect(editBox).toBeFocused();
  await expect(editBox).toHaveValue('Second question');

  // Inline edit card uses full column width matching the bottom composer.
  const cardWidth = (await editCard.boundingBox())!.width;
  const composerWidth = (await page.locator('.composer').boundingBox())!.width;
  expect(Math.abs(cardWidth - composerWidth)).toBeLessThan(2);

  // Downstream turns (a2, u3, a3) are dimmed and inert while earlier turns stay active.
  await expect(page.locator('.thread .dimmed')).toHaveCount(3);
  await expect(page.locator('.thread [inert]')).toHaveCount(3);
  await expect(composerDraft).toHaveValue('Unsent follow-up');
  const thinkBtn = page.getByRole('button', { name: 'Think', exact: true });
  await thinkBtn.click();
  await expect(thinkBtn).toHaveAttribute('aria-pressed', 'false');

  // Shift+Enter inserts a newline without submitting; Escape cancels and un-dims the thread.
  await editBox.focus();
  await editBox.press('Shift+Enter');
  await editBox.type('line two');
  await expect(editBox).toHaveValue('Second question\nline two');
  expect(editCalls).toHaveLength(0);
  await editBox.press('Escape');
  await expect(editCard).toHaveCount(0);
  await expect(page.locator('.thread .dimmed')).toHaveCount(0);
  await expect(composerDraft).toHaveValue('Unsent follow-up');

  // Blank edit disables Send; valid Enter submission truncates turn 3 and streams fresh turn 2.
  await editButtons.nth(1).click();
  await editBox.fill('   ');
  await expect(editSend).toBeDisabled();
  await editBox.fill('Second question revised');
  await editBox.press('Enter');

  await expect(page.getByText('Fresh second answer')).toBeVisible();
  await expect(page.getByText('Third question')).toHaveCount(0);
  await expect(page.getByRole('link', { name: /SQLite WAL/ })).toBeVisible();
  await expect(composerDraft).toHaveValue('Unsent follow-up');
  expect(editCalls).toEqual([
    {
      messageId: '12',
      body: { content: 'Second question revised', expected_last_message_id: 15 }
    }
  ]);

  // Back-to-back edit uses the newly synced user and assistant IDs (20 and 21) without reload.
  await editButtons.nth(1).click();
  await editBox.fill('Second question v3');
  await editSend.click();
  await expect(page.getByText('Second answer v3')).toBeVisible();
  expect(editCalls[1]).toEqual({
    messageId: '20',
    body: { content: 'Second question v3', expected_last_message_id: 21 }
  });

  // Editing the first prompt updates the auto-derived sidebar title and survives reload.
  await editButtons.nth(0).click();
  await editBox.fill('Fresh opening topic');
  await editSend.click();
  await expect(page.getByText('Fresh opening answer')).toBeVisible();
  await expect(page.getByRole('link', { name: 'Fresh opening topic' })).toBeVisible();
  await expect(page.locator('.thread .user')).toHaveText(['Fresh opening topic']);
  expect(editCalls[2]).toEqual({
    messageId: '10',
    body: { content: 'Fresh opening topic', expected_last_message_id: 23 }
  });

  await page.reload();
  await expect(page.locator('.thread .user')).toHaveText(['Fresh opening topic']);
  await expect(page.getByText('Fresh opening answer')).toBeVisible();

  // Immediately editing a freshly sent prompt works without reload because send() syncs both tail IDs.
  await composerDraft.fill('Brand new prompt');
  await page.locator('footer .composer').getByRole('button', { name: 'Send', exact: true }).click();
  await expect(page.getByText('Newly sent reply')).toBeVisible();
  await expect(editButtons).toHaveCount(2);
  await expect(editButtons.nth(1)).toBeEnabled();
  await editButtons.nth(1).click();
  await editBox.fill('Brand new prompt edited');
  await editSend.click();
  await expect(page.getByText('Edited sent reply')).toBeVisible();
  expect(editCalls[3]).toEqual({
    messageId: '26',
    body: { content: 'Brand new prompt edited', expected_last_message_id: 27 }
  });
});

test('Edit handles pre-token stop, SSE error, 409 conflict, dangling prompt sync, and narrow layout', async ({ page }) => {
  const held = Promise.withResolvers<void>();
  const release = Promise.withResolvers<void>();
  let mode: 'hold' | 'sse_error' | 'conflict' | 'ok' = 'hold';
  let nextId = 50;
  const chat = {
    id: 'edit-edge',
    title: 'Edge edits',
    updated_at: 1,
    messages: [
      { id: 1, role: 'user', content: 'Turn one' },
      { id: 2, role: 'assistant', content: 'Reply one' },
      { id: 3, role: 'user', content: 'Turn two' },
      { id: 4, role: 'assistant', content: 'Reply two' }
    ] as { id: number; role: string; content: string }[]
  };

  await page.route('**/api/**', async route => {
    const request = route.request();
    const path = new URL(request.url()).pathname;
    if (path === '/api/settings') {
      await route.fulfill({ json: { active_conversation_id: chat.id, enable_thinking: true } });
    } else if (path === '/api/settings/selection-tickets') {
      await route.fulfill({ json: 1 });
    } else if (path === '/api/conversations') {
      await route.fulfill({ json: [chat] });
    } else if (path === `/api/conversations/${chat.id}`) {
      await route.fulfill({ json: chat });
    } else if (path.endsWith('/edit')) {
      if (mode === 'hold') {
        held.resolve();
        await release.promise;
        await route.abort('failed');
      } else if (mode === 'sse_error') {
        await route.fulfill({
          contentType: 'text/event-stream',
          body: 'data: {"type":"error","data":"Download weights on the Weights page to run locally."}\n\n'
        });
      } else if (mode === 'conflict') {
        await route.fulfill({
          status: 409,
          body: 'The conversation changed. Reload the chat and try again.'
        });
      } else {
        const body = request.postDataJSON();
        chat.messages = [
          ...chat.messages.slice(0, -1),
          { id: nextId++, role: 'user', content: body.content },
          { id: nextId++, role: 'assistant', content: 'Recovered reply' }
        ];
        await route.fulfill({
          contentType: 'text/event-stream',
          body: 'data: {"type":"token","data":"Recovered reply"}\n\ndata: {"type":"done"}\n\n'
        });
      }
    } else if (path === `/api/conversations/${chat.id}/messages`) {
      const content = request.postDataJSON().content;
      chat.messages.push({ id: nextId++, role: 'user', content });
      await route.fulfill({
        contentType: 'text/event-stream',
        body: 'data: {"type":"error","data":"Download weights on the Weights page to run locally."}\n\n'
      });
    } else if (path === '/api/weights/status') {
      await route.fulfill({ json: { status: 'ready', weights_name: 'Test Weights' } });
    } else {
      await route.fulfill({ json: { weights: [] } });
    }
  });

  try {
    await page.goto(`/chat/${chat.id}`);
    const editButtons = page.getByRole('button', { name: 'Edit message' });
    const editCard = page.locator('.edit-card');
    const editBox = page.getByRole('textbox', { name: 'Edit message' });
    const editSend = editCard.getByRole('button', { name: 'Send', exact: true });

    // 1. Pre-token Stop restores prior turns and reopens inline edit with the draft intact.
    await editButtons.nth(0).click();
    await editBox.fill('Turn one revised');
    await editSend.click();
    await held.promise;
    await page.getByRole('button', { name: /Stop/ }).click();
    await expect(editCard).toBeVisible();
    await expect(editBox).toHaveValue('Turn one revised');
    await expect(editBox).toBeFocused();
    await expect(page.getByText('Reply two')).toBeVisible();
    await expect(page.getByRole('alert')).toHaveCount(0);

    // 2. Pre-token SSE error restores prior turns, alerts, and keeps the inline edit draft open.
    mode = 'sse_error';
    await editSend.click();
    await expect(page.getByRole('alert')).toContainText('Weights page');
    await expect(editCard).toBeVisible();
    await expect(editBox).toHaveValue('Turn one revised');
    await expect(page.getByText('Reply two')).toBeVisible();

    // 3. HTTP 409 conflict restores prior turns, alerts, and keeps the inline edit draft open.
    mode = 'conflict';
    await editSend.click();
    await expect(page.getByRole('alert')).toContainText('changed');
    await expect(editCard).toBeVisible();
    await expect(editBox).toHaveValue('Turn one revised');
    await expect(page.getByText('Reply two')).toBeVisible();
    await editCard.getByRole('button', { name: 'Cancel', exact: true }).click();

    // 4. Dangling user turn after pre-token send() error still syncs its persisted ID for Edit.
    await page.getByRole('textbox', { name: 'Message' }).fill('Dangling prompt');
    await page.locator('footer .composer').getByRole('button', { name: 'Send', exact: true }).click();
    await expect(page.getByRole('alert')).toContainText('Weights page');
    await expect(editButtons).toHaveCount(3);
    await expect(editButtons.nth(2)).toBeEnabled();
    mode = 'ok';
    await editButtons.nth(2).click();
    await editBox.fill('Dangling prompt fixed');
    await editSend.click();
    await expect(page.getByText('Recovered reply')).toBeVisible();

    // 5. Narrow mobile layout (390x844): inline edit card fits cleanly without horizontal overflow.
    await page.setViewportSize({ width: 390, height: 844 });
    await editButtons.nth(0).click();
    await expect(editCard).toBeVisible();
    const overflow = await page.evaluate(() => document.documentElement.scrollWidth > window.innerWidth);
    expect(overflow).toBe(false);
    const cardRect = (await editCard.boundingBox())!;
    expect(cardRect.x).toBeGreaterThanOrEqual(0);
    expect(cardRect.x + cardRect.width).toBeLessThanOrEqual(390);
    await expect(page.locator('.thread [inert]')).toHaveCount(5);
  } finally {
    release.resolve();
  }
});

test('Fork assistant and user messages navigate cleanly, prefill prompts, sync new IDs, and stay independent', async ({ page }) => {
  type Msg = { id: number; role: 'user' | 'assistant'; content: string; sources?: { title: string; url: string }[] };
  type Conv = { id: string; title: string; updated_at: number; messages: Msg[] };

  let nextMsgId = 100;
  let nextForkNum = 1;
  let now = 10;
  let activeId: string | null = 'src';
  const forkCalls: { convId: string; messageId: number; key: string | undefined }[] = [];
  const sentCalls: { convId: string; content: string }[] = [];
  const regenCalls: { convId: string; expected: number | undefined }[] = [];

  const convs = new Map<string, Conv>([
    [
      'src',
      {
        id: 'src',
        title: 'SQLite WAL',
        updated_at: 1,
        messages: [
          { id: 10, role: 'user', content: 'Explain WAL mode' },
          { id: 11, role: 'assistant', content: 'WAL allows concurrent reads.' },
          { id: 12, role: 'user', content: 'Compare with rollback journal' },
          { id: 13, role: 'assistant', content: 'Rollback journals block readers on commit.' }
        ]
      }
    ]
  ]);

  const sortedSummaries = () =>
    Array.from(convs.values())
      .sort((a, b) => b.updated_at - a.updated_at)
      .map(({ id, title, updated_at }) => ({ id, title, updated_at }));

  await page.route('**/api/**', async route => {
    const request = route.request();
    const path = new URL(request.url()).pathname;
    const forkMatch = path.match(/^\/api\/conversations\/([^/]+)\/fork$/);
    const msgMatch = path.match(/^\/api\/conversations\/([^/]+)\/messages$/);
    const regenMatch = path.match(/^\/api\/conversations\/([^/]+)\/regenerate$/);
    const convMatch = path.match(/^\/api\/conversations\/([^/]+)$/);

    if (path === '/api/settings') {
      if (request.method() === 'PATCH') {
        const body = request.postDataJSON();
        if ('active_conversation_id' in body) activeId = body.active_conversation_id;
      }
      await route.fulfill({ json: { active_conversation_id: activeId, enable_thinking: true } });
    } else if (path === '/api/settings/selection-tickets') {
      await route.fulfill({ json: ++now });
    } else if (path === '/api/conversations' && request.method() === 'GET') {
      await route.fulfill({ json: sortedSummaries() });
    } else if (forkMatch) {
      const convId = decodeURIComponent(forkMatch[1]);
      const body = request.postDataJSON();
      const key = request.headers()['idempotency-key'];
      forkCalls.push({ convId, messageId: body.message_id, key });
      const source = convs.get(convId)!;
      const targetIdx = source.messages.findIndex(m => m.id === body.message_id);
      const target = source.messages[targetIdx];
      const sliceEnd = target.role === 'assistant' ? targetIdx + 1 : targetIdx;
      const forkId = `fork-${nextForkNum}`;
      const suffix = nextForkNum === 1 ? '(fork)' : `(fork ${nextForkNum})`;
      nextForkNum += 1;
      const cloned: Conv = {
        id: forkId,
        title: `SQLite WAL ${suffix}`,
        updated_at: ++now,
        messages: source.messages.slice(0, sliceEnd).map(m => ({ ...m, id: nextMsgId++ }))
      };
      convs.set(forkId, cloned);
      await route.fulfill({ status: 201, json: cloned });
    } else if (msgMatch) {
      const convId = decodeURIComponent(msgMatch[1]);
      const content = request.postDataJSON().content;
      sentCalls.push({ convId, content });
      const conv = convs.get(convId)!;
      conv.updated_at = ++now;
      conv.messages.push(
        { id: nextMsgId++, role: 'user', content },
        { id: nextMsgId++, role: 'assistant', content: `Reply to: ${content}` }
      );
      await route.fulfill({
        contentType: 'text/event-stream',
        body: `data: ${JSON.stringify({ type: 'token', data: `Reply to: ${content}` })}\n\ndata: {"type":"done"}\n\n`
      });
    } else if (regenMatch) {
      const convId = decodeURIComponent(regenMatch[1]);
      const body = request.postDataJSON();
      regenCalls.push({ convId, expected: body.expected_message_id });
      const conv = convs.get(convId)!;
      conv.updated_at = ++now;
      conv.messages[conv.messages.length - 1] = {
        id: nextMsgId++,
        role: 'assistant',
        content: 'Regenerated forked answer.'
      };
      await route.fulfill({
        contentType: 'text/event-stream',
        body: 'data: {"type":"token","data":"Regenerated forked answer."}\n\ndata: {"type":"done"}\n\n'
      });
    } else if (convMatch) {
      const convId = decodeURIComponent(convMatch[1]);
      await route.fulfill({ json: convs.get(convId) });
    } else if (path === '/api/weights/status') {
      await route.fulfill({ json: { status: 'ready', weights_name: 'Test Weights' } });
    } else {
      await route.fulfill({ json: { weights: [] } });
    }
  });

  await page.goto('/chat/src');
  const draft = page.getByRole('textbox', { name: 'Message', exact: true });
  await expect(page.getByRole('button', { name: 'Fork from message' })).toHaveCount(2);
  await expect(page.getByRole('button', { name: 'Fork from reply' })).toHaveCount(2);

  // 1. Fork from the first assistant reply: navigates to fork, places it first in sidebar,
  // keeps composer empty & focused, supports Regenerate, and Back returns to untouched source.
  await page.getByRole('button', { name: 'Fork from reply' }).nth(0).click();
  await expect(page).toHaveURL(/\/chat\/fork-1$/);
  await expect(page.getByRole('link', { name: 'SQLite WAL (fork)' })).toHaveAttribute('aria-current', 'page');
  await expect(page.locator('.conversations .row a').first()).toHaveText('SQLite WAL (fork)');
  await expect(draft).toHaveValue('');
  await expect(draft).toBeFocused();
  await expect(page.locator('.thread .user')).toHaveText(['Explain WAL mode']);
  await expect(page.getByText('WAL allows concurrent reads.')).toBeVisible();
  await expect(page.getByText('Compare with rollback journal')).toHaveCount(0);
  expect(forkCalls[0]).toMatchObject({ convId: 'src', messageId: 11 });
  expect(forkCalls[0].key).toBeTruthy();

  await page.getByRole('button', { name: 'Regenerate reply' }).click();
  await expect(page.getByText('Regenerated forked answer.')).toBeVisible();
  expect(regenCalls).toHaveLength(1);
  expect(regenCalls[0].convId).toBe('fork-1');

  await page.goBack();
  await expect(page).toHaveURL(/\/chat\/src$/);
  await expect(page.getByText('WAL allows concurrent reads.')).toBeVisible();
  await expect(page.getByText('Rollback journals block readers on commit.')).toBeVisible();

  // 2. Fork from second user message: keeps prior context [u1, a1], prefills composer with u2
  // with caret at end, and edited send writes to fork-2 without mutating source.
  await page.getByRole('button', { name: 'Fork from message' }).nth(1).click();
  await expect(page).toHaveURL(/\/chat\/fork-2$/);
  await expect(page.locator('.thread .user')).toHaveText(['Explain WAL mode']);
  await expect(page.getByText('WAL allows concurrent reads.')).toBeVisible();
  await expect(draft).toHaveValue('Compare with rollback journal');
  await expect(draft).toBeFocused();
  const caretPos = await draft.evaluate(el => (el as HTMLTextAreaElement).selectionStart);
  expect(caretPos).toBe('Compare with rollback journal'.length);

  await draft.fill('Compare with journal_mode=MEMORY');
  await page.getByRole('button', { name: 'Send', exact: true }).click();
  await expect(page.getByText('Reply to: Compare with journal_mode=MEMORY')).toBeVisible();
  expect(sentCalls[0]).toEqual({ convId: 'fork-2', content: 'Compare with journal_mode=MEMORY' });
  expect(convs.get('src')!.messages[2].content).toBe('Compare with rollback journal');

  // 3. Immediate Fork on the freshly sent user turn works without reload via synced message IDs.
  const userForkButtons = page.getByRole('button', { name: 'Fork from message' });
  await expect(userForkButtons).toHaveCount(2);
  await expect(userForkButtons.nth(1)).toBeEnabled();
  await userForkButtons.nth(1).click();
  await expect(page).toHaveURL(/\/chat\/fork-3$/);
  await expect(draft).toHaveValue('Compare with journal_mode=MEMORY');

  // 4. Forking the very first user message opens an empty centered composer prefilled with u1,
  // and sending commits directly into fork-4.
  await page.goto('/chat/src');
  await page.getByRole('button', { name: 'Fork from message' }).nth(0).click();
  await expect(page).toHaveURL(/\/chat\/fork-4$/);
  await expect(page.locator('.centered-stage')).toBeVisible();
  await expect(draft).toHaveValue('Explain WAL mode');
  await expect(draft).toBeFocused();
  await draft.fill('Explain WAL checkpoints');
  await page.getByRole('button', { name: 'Send', exact: true }).click();
  await expect(page.getByText('Reply to: Explain WAL checkpoints')).toBeVisible();
  expect(sentCalls[1]).toEqual({ convId: 'fork-4', content: 'Explain WAL checkpoints' });
});

test('Fork disables while streaming, retries idempotently after error, and fits narrow layout', async ({ page }) => {
  const held = Promise.withResolvers<void>();
  const release = Promise.withResolvers<void>();
  const forkKeys: string[] = [];
  let failNextFork = true;

  const chat = {
    id: 'guard-chat',
    title: 'Guard chat',
    updated_at: 1,
    messages: [
      { id: 1, role: 'user', content: 'First prompt' },
      { id: 2, role: 'assistant', content: 'First answer' }
    ]
  };
  const forked = {
    id: 'guard-fork',
    title: 'Guard chat (fork)',
    updated_at: 2,
    messages: [
      { id: 11, role: 'user', content: 'First prompt' },
      { id: 12, role: 'assistant', content: 'First answer' }
    ]
  };

  await page.route('**/api/**', async route => {
    const request = route.request();
    const path = new URL(request.url()).pathname;
    if (path === '/api/settings') {
      await route.fulfill({ json: { active_conversation_id: chat.id, enable_thinking: true } });
    } else if (path === '/api/settings/selection-tickets') {
      await route.fulfill({ json: 1 });
    } else if (path === '/api/conversations') {
      await route.fulfill({ json: failNextFork ? [chat] : [forked, chat] });
    } else if (path === `/api/conversations/${chat.id}`) {
      await route.fulfill({ json: chat });
    } else if (path === `/api/conversations/${forked.id}`) {
      await route.fulfill({ json: forked });
    } else if (path === `/api/conversations/${chat.id}/messages`) {
      held.resolve();
      await release.promise;
      await route.abort('failed');
    } else if (path === `/api/conversations/${chat.id}/fork`) {
      forkKeys.push(request.headers()['idempotency-key'] ?? '');
      if (failNextFork) {
        failNextFork = false;
        await route.fulfill({ status: 503, body: 'Temporary fork failure' });
      } else {
        await route.fulfill({ status: 201, json: forked });
      }
    } else if (path === '/api/weights/status') {
      await route.fulfill({ json: { status: 'ready', weights_name: 'Test Weights' } });
    } else {
      await route.fulfill({ json: { weights: [] } });
    }
  });

  try {
    await page.goto(`/chat/${chat.id}`);

    // 1. Fork buttons disable while a reply is streaming.
    await page.getByRole('textbox', { name: 'Message' }).fill('Streaming turn');
    await page.getByRole('button', { name: 'Send', exact: true }).click();
    await held.promise;
    await expect(page.getByRole('button', { name: 'Fork from message' }).first()).toBeDisabled();
    await expect(page.getByRole('button', { name: 'Fork from reply' }).first()).toBeDisabled();
    await page.getByRole('button', { name: /Stop/ }).click();
    await expect(page.getByRole('button', { name: 'Fork from reply' }).first()).toBeEnabled();

    // 2. Transient fork failure alerts without leaving source, and retry reuses Idempotency-Key.
    await page.getByRole('button', { name: 'Fork from reply' }).first().click();
    await expect(page.getByRole('alert')).toContainText('Temporary fork failure');
    await expect(page).toHaveURL(/\/chat\/guard-chat$/);
    await page.getByRole('button', { name: 'Fork from reply' }).first().click();
    await expect(page).toHaveURL(/\/chat\/guard-fork$/);
    expect(forkKeys).toHaveLength(2);
    expect(forkKeys[0]).toBeTruthy();
    expect(forkKeys[0]).toBe(forkKeys[1]);

    // 3. Narrow mobile viewport (390x844): Edit + Fork and Copy + Regenerate + Fork fit cleanly.
    await page.setViewportSize({ width: 390, height: 844 });
    await expect(page.locator('.mobile-bar')).toBeVisible();
    await expect(page.getByRole('button', { name: 'Edit message' })).toBeVisible();
    await expect(page.getByRole('button', { name: 'Fork from message' })).toBeVisible();
    await expect(page.getByRole('button', { name: 'Copy reply' })).toBeVisible();
    await expect(page.getByRole('button', { name: 'Regenerate reply' })).toBeVisible();
    await expect(page.getByRole('button', { name: 'Fork from reply' })).toBeVisible();
    const overflow = await page.evaluate(() => document.documentElement.scrollWidth > window.innerWidth);
    expect(overflow).toBe(false);
    for (const locator of [
      page.getByRole('button', { name: 'Fork from message' }),
      page.getByRole('button', { name: 'Fork from reply' })
    ]) {
      const box = (await locator.boundingBox())!;
      expect(box.x).toBeGreaterThanOrEqual(0);
      expect(box.x + box.width).toBeLessThanOrEqual(390);
    }
  } finally {
    release.resolve();
  }
});

test('Export dialog renders Markdown, PDF, and HTML tabs with copy, download, print, guards, and narrow sheet', async ({ page }) => {
  const pyRecord = {
    code: 'print(21 * 2)',
    status: 'completed',
    stdout: '42\n',
    stderr: '',
    result: null,
    duration_ms: 2,
    truncated: false
  };
  const updatedAt = 1709217300000;
  const fullChat = {
    id: 'exp-1',
    title: 'SQLite WAL Guide',
    updated_at: updatedAt,
    messages: [
      { id: 1, role: 'user', content: 'Explain WAL mode and verify 21 * 2.' },
      {
        id: 2,
        role: 'assistant',
        weights_name: 'Qwen3.5 4B',
        content: `<think>Double check WAL concurrency and multiply.</think>\n<python_run>${JSON.stringify(pyRecord)}</python_run>\nWAL allows **concurrent reads** and \`21 * 2 = 42\`.`,
        sources: [{ title: 'SQLite WAL Docs', url: 'https://www.sqlite.org/wal.html' }]
      }
    ]
  };
  const emptyChat = {
    id: 'exp-empty',
    title: 'Empty chat',
    updated_at: updatedAt - 1000,
    messages: [] as unknown[]
  };
  const mdBody = [
    '# SQLite WAL Guide',
    '',
    'Updated: 2024-02-29 14:35 UTC',
    '',
    '---',
    '',
    '## User',
    '',
    'Explain WAL mode and verify 21 * 2.',
    '',
    '---',
    '',
    '## Assistant (Qwen3.5 4B)',
    '',
    '<details>',
    '<summary>Thinking</summary>',
    '',
    'Double check WAL concurrency and multiply.',
    '',
    '</details>',
    '',
    'WAL allows **concurrent reads** and `21 * 2 = 42`.',
    '',
    '### Sources',
    '',
    '1. [SQLite WAL Docs](https://www.sqlite.org/wal.html)',
    ''
  ].join('\n');
  const htmlBody = '<!DOCTYPE html>\n<html lang="en"><head><meta charset="utf-8"><title>SQLite WAL Guide</title></head><body><main><h1>SQLite WAL Guide</h1><details class="disclosure"><summary>Thinking</summary><p>Double check WAL concurrency and multiply.</p></details><p>WAL allows <strong>concurrent reads</strong>.</p></main></body></html>\n';
  const printBody = '<!DOCTYPE html>\n<html lang="en" data-print="true"><head><meta charset="utf-8"><title>SQLite WAL Guide</title></head><body><main><h1>SQLite WAL Guide</h1><details class="disclosure" open><summary>Thinking</summary><p>Double check WAL concurrency and multiply.</p></details><p>WAL allows <strong>concurrent reads</strong>.</p></main></body></html>\n';

  let failNextHtml = false;
  const exportRequests: string[] = [];
  const streamHeld = Promise.withResolvers<void>();
  const streamRelease = Promise.withResolvers<void>();

  await page.addInitScript(() => {
    const writes: { kind: string; text?: string; html?: string }[] = [];
    (window as unknown as { __clipWrites?: typeof writes; __printCalls?: { title: string; docTitle: string }[] }).__clipWrites = writes;
    (window as unknown as { __printCalls?: { title: string; docTitle: string }[] }).__printCalls = [];
    Object.defineProperty(navigator, 'clipboard', {
      configurable: true,
      value: {
        writeText: async (text: string) => {
          writes.push({ kind: 'text', text });
        },
        write: async (items: ClipboardItem[]) => {
          const item = items[0];
          const htmlBlob = await item.getType('text/html');
          const textBlob = await item.getType('text/plain');
          writes.push({
            kind: 'rich',
            html: await htmlBlob.text(),
            text: await textBlob.text()
          });
        }
      }
    });
    const origCreateElement = document.createElement.bind(document);
    document.createElement = ((tagName: string, options?: ElementCreationOptions) => {
      const el = origCreateElement(tagName, options);
      if (tagName.toLowerCase() === 'iframe') {
        el.addEventListener('load', () => {
          if (!el.hasAttribute('data-export-print-frame')) return;
          const win = (el as HTMLIFrameElement).contentWindow;
          if (!win) return;
          win.print = () => {
            const calls = (window as unknown as {
              __printCalls?: { title: string; docTitle: string; sandbox: string | null }[];
            }).__printCalls;
            calls?.push({
              title: document.title,
              docTitle: win.document.title,
              sandbox: el.getAttribute('sandbox')
            });
            win.dispatchEvent(new Event('afterprint'));
          };
        }, { once: true });
      }
      return el;
    }) as typeof document.createElement;
  });

  await page.route('**/api/**', async route => {
    const request = route.request();
    const url = new URL(request.url());
    const path = url.pathname;
    if (path === '/api/settings') {
      await route.fulfill({ json: { active_conversation_id: fullChat.id, enable_thinking: true } });
    } else if (path === '/api/settings/selection-tickets') {
      await route.fulfill({ json: 1 });
    } else if (path === '/api/conversations') {
      await route.fulfill({ json: [fullChat, emptyChat] });
    } else if (path === `/api/conversations/${fullChat.id}`) {
      await route.fulfill({ json: fullChat });
    } else if (path === `/api/conversations/${emptyChat.id}`) {
      await route.fulfill({ json: emptyChat });
    } else if (path === `/api/conversations/${fullChat.id}/export`) {
      const qs = url.searchParams.toString();
      exportRequests.push(qs);
      const format = url.searchParams.get('format') ?? 'markdown';
      const mode = url.searchParams.get('mode') ?? 'standard';
      if (format === 'html' && mode === 'standard' && failNextHtml) {
        failNextHtml = false;
        await route.fulfill({ status: 500, body: 'Temporary export failure' });
        return;
      }
      if (format === 'html' && mode === 'print') {
        await route.fulfill({
          status: 200,
          headers: {
            'Content-Type': 'text/html; charset=utf-8',
            'Content-Disposition': 'attachment; filename="sqlite-wal-guide.html"; filename*=UTF-8\'\'sqlite-wal-guide.html',
            'Cache-Control': 'no-store',
            'X-Content-Type-Options': 'nosniff'
          },
          body: printBody
        });
        return;
      }
      if (format === 'html') {
        await route.fulfill({
          status: 200,
          headers: {
            'Content-Type': 'text/html; charset=utf-8',
            'Content-Disposition': 'attachment; filename="sqlite-wal-guide.html"; filename*=UTF-8\'\'sqlite-wal-guide.html',
            'Cache-Control': 'no-store',
            'X-Content-Type-Options': 'nosniff'
          },
          body: htmlBody
        });
        return;
      }
      await route.fulfill({
        status: 200,
        headers: {
          'Content-Type': 'text/markdown; charset=utf-8',
          'Content-Disposition': 'attachment; filename="sqlite-wal-guide.md"; filename*=UTF-8\'\'sqlite-wal-guide.md',
          'Cache-Control': 'no-store',
          'X-Content-Type-Options': 'nosniff'
        },
        body: mdBody
      });
    } else if (path === `/api/conversations/${fullChat.id}/messages`) {
      streamHeld.resolve();
      await streamRelease.promise;
      await route.abort('failed');
    } else if (path === '/api/weights/status') {
      await route.fulfill({ json: { status: 'ready', weights_name: 'Qwen3.5 4B' } });
    } else {
      await route.fulfill({ json: { weights: [] } });
    }
  });

  try {
    // 1. Desktop (1280x800): Export is hidden on empty chat and visible right-aligned on saved chat.
    await page.setViewportSize({ width: 1280, height: 800 });
    await page.goto(`/chat/${emptyChat.id}`);
    await expect(page.getByRole('button', { name: 'Export', exact: true })).toHaveCount(0);

    await page.goto(`/chat/${fullChat.id}`);
    const exportBtn = page.getByRole('button', { name: 'Export', exact: true });
    await expect(exportBtn).toBeVisible();
    const exportBox = (await exportBtn.boundingBox())!;
    expect(exportBox.height).toBeGreaterThanOrEqual(36);

    // Export sits above the user bubble with zero overlap at 1280px and 760px.
    const userBox = (await page.locator('.thread .user').first().boundingBox())!;
    expect(exportBox.y + exportBox.height).toBeLessThanOrEqual(userBox.y + 1);

    // 2. Open dialog: strictly Markdown, PDF, HTML tabs with >= 36px touch hit areas.
    await exportBtn.click();
    const dialog = page.getByRole('dialog', { name: 'Export conversation' });
    await expect(dialog).toBeVisible();
    const tabs = dialog.getByRole('tab');
    await expect(tabs).toHaveText(['Markdown', 'PDF', 'HTML']);
    for (let i = 0; i < 3; i++) {
      expect((await tabs.nth(i).boundingBox())!.height).toBeGreaterThanOrEqual(36);
    }
    expect((await dialog.getByRole('button', { name: 'Close export preview' }).boundingBox())!.height).toBeGreaterThanOrEqual(36);

    // Markdown tab renders formatted content (never raw `# ` or `<details>` markup).
    const mdPreview = dialog.getByTestId('markdown-rendered-preview');
    await expect(mdPreview).toBeVisible();
    await expect(mdPreview.getByRole('heading', { name: 'SQLite WAL Guide' })).toBeVisible();
    await expect(mdPreview).toContainText('Updated: 2024-02-29 14:35 UTC');
    await expect(mdPreview).toContainText('Assistant (Qwen3.5 4B)');
    await expect(mdPreview.locator('details summary')).toHaveText(['Thinking', 'Python run']);
    await expect(mdPreview.locator('strong')).toHaveText('concurrent reads');
    await expect(mdPreview.getByRole('link', { name: 'SQLite WAL Docs' })).toHaveAttribute('href', 'https://www.sqlite.org/wal.html');
    const mdRenderedText = await mdPreview.textContent();
    expect(mdRenderedText).not.toContain('# SQLite WAL Guide');
    expect(mdRenderedText).not.toContain('<details>');
    expect(mdRenderedText).not.toContain('<python_run>');

    // Copy & Download on Markdown tab work with 1500ms feedback.
    await expect(dialog.locator('.filename')).toHaveText('sqlite-wal-guide.md');
    await dialog.getByRole('button', { name: 'Copy' }).click();
    await expect(dialog.getByRole('button', { name: 'Copied' })).toBeVisible();
    const mdDownloadPromise = page.waitForEvent('download');
    await dialog.getByRole('button', { name: 'Download' }).click();
    const mdDownload = await mdDownloadPromise;
    expect(mdDownload.suggestedFilename()).toBe('sqlite-wal-guide.md');
    await expect(dialog.getByRole('button', { name: 'Downloaded' })).toBeVisible();

    // 3. PDF tab renders sandboxed white-paper iframe, shows <slug>.pdf + Save as PDF (no Copy),
    // and prints via isolated hidden iframe with slug title and cleanup on afterprint.
    await dialog.getByRole('tab', { name: 'PDF' }).click();
    const pdfFrame = dialog.locator('iframe[title="PDF export preview"]');
    await expect(pdfFrame).toBeVisible();
    await expect(pdfFrame).toHaveAttribute('sandbox', '');
    const pdfSrcdoc = await pdfFrame.getAttribute('srcdoc');
    expect(pdfSrcdoc).toContain('data-print="true"');
    expect(pdfSrcdoc).toContain('<details class="disclosure" open>');
    await expect(dialog.locator('.filename')).toHaveText('sqlite-wal-guide.pdf');
    await expect(dialog.getByRole('button', { name: 'Copy' })).toHaveCount(0);
    await expect(dialog.getByRole('button', { name: 'Save as PDF' })).toBeVisible();

    await dialog.getByRole('button', { name: 'Save as PDF' }).click();
    await expect.poll(async () => {
      return await page.evaluate(() => (window as unknown as { __printCalls: { title: string; docTitle: string }[] }).__printCalls.length);
    }).toBe(1);
    const printCall = await page.evaluate(() => (window as unknown as {
      __printCalls: { title: string; docTitle: string; sandbox: string | null }[];
    }).__printCalls[0]);
    expect(printCall.title).toBe('sqlite-wal-guide');
    expect(printCall.docTitle).toBe('sqlite-wal-guide');
    expect(printCall.sandbox).toBe('allow-modals allow-same-origin');
    // Hidden print iframe cleaned up and top-level document title restored after afterprint.
    await expect(page.locator('iframe[data-export-print-frame]')).toHaveCount(0);
    await expect(page).toHaveTitle('Chat - localchat');

    // 4. HTML tab shows inline [role="alert"] error with Retry on failure, then renders sandboxed HTML.
    failNextHtml = true;
    await dialog.getByRole('tab', { name: 'HTML' }).click();
    await expect(dialog.getByRole('alert')).toContainText('Temporary export failure');
    await expect(dialog.getByRole('button', { name: 'Download' })).toBeDisabled();
    await dialog.getByRole('button', { name: 'Retry' }).click();

    const htmlFrame = dialog.locator('iframe[title="HTML export preview"]');
    await expect(htmlFrame).toBeVisible();
    await expect(htmlFrame).toHaveAttribute('sandbox', '');
    expect(await htmlFrame.getAttribute('srcdoc')).toContain('<details class="disclosure">');
    await expect(dialog.locator('.filename')).toHaveText('sqlite-wal-guide.html');

    await dialog.getByRole('button', { name: 'Copy' }).click();
    await expect(dialog.getByRole('button', { name: 'Copied' })).toBeVisible();
    const htmlDownloadPromise = page.waitForEvent('download');
    await dialog.getByRole('button', { name: 'Download' }).click();
    const htmlDownload = await htmlDownloadPromise;
    expect(htmlDownload.suggestedFilename()).toBe('sqlite-wal-guide.html');

    // Escape closes dialog and restores focus to Export button.
    await page.keyboard.press('Escape');
    await expect(dialog).toHaveCount(0);
    await expect(exportBtn).toBeFocused();

    // Verify rich HTML clipboard write + plain Markdown write both ran.
    const writes = await page.evaluate(() => (window as unknown as { __clipWrites: { kind: string; text?: string; html?: string }[] }).__clipWrites);
    expect(writes[0].kind).toBe('text');
    expect(writes[0].text).toContain('# SQLite WAL Guide');
    expect(writes[1].kind).toBe('rich');
    expect(writes[1].html).toContain('<!DOCTYPE html>');

    // 5. Export button disables while streaming and re-enables after Stop.
    await page.getByRole('textbox', { name: 'Message' }).fill('New streaming prompt');
    await page.getByRole('button', { name: 'Send', exact: true }).click();
    await streamHeld.promise;
    await expect(exportBtn).toBeDisabled();
    await page.getByRole('button', { name: /Stop/ }).click();
    await expect(exportBtn).toBeEnabled();

    // 6. Narrow 390x844 layout: Export icon in 48px mobile bar opens full-height sheet without overflow.
    await page.setViewportSize({ width: 760, height: 800 });
    await expect(exportBtn).toBeVisible();
    const export760 = (await exportBtn.boundingBox())!;
    const user760 = (await page.locator('.thread .user').first().boundingBox())!;
    expect(export760.y + export760.height).toBeLessThanOrEqual(user760.y + 1);

    await page.setViewportSize({ width: 390, height: 844 });
    await expect(page.locator('header.mobile-bar')).toBeVisible();
    await expect(exportBtn).toBeHidden();
    const mobileBarHeight = await page.evaluate(() => document.querySelector('header.mobile-bar')!.getBoundingClientRect().height);
    expect(mobileBarHeight).toBe(48);
    const mobileExport = page.getByRole('button', { name: 'Export conversation' });
    await expect(mobileExport).toBeVisible();
    expect((await mobileExport.boundingBox())!.height).toBeGreaterThanOrEqual(36);

    await mobileExport.click();
    await expect(dialog).toBeVisible();
    const sheetBox = (await dialog.boundingBox())!;
    expect(sheetBox.width).toBe(390);
    expect(sheetBox.height).toBe(844);
    const overflowX = await page.evaluate(() => document.documentElement.scrollWidth > window.innerWidth);
    expect(overflowX).toBe(false);
    await dialog.getByRole('button', { name: 'Close export preview' }).click();
    await expect(dialog).toHaveCount(0);

    expect(exportRequests).toContain('format=markdown');
    expect(exportRequests).toContain('format=html&mode=print');
    expect(exportRequests).toContain('format=html');
  } finally {
    streamRelease.resolve();
  }
});
