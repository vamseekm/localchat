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
  const webBtn = page.getByRole('button', { name: 'Web', exact: true });
  await expect(webBtn).toHaveAttribute('aria-pressed', 'true');
  await webBtn.click();
  await expect(webBtn).toHaveAttribute('aria-pressed', 'false');
  await webBtn.click();
  await expect(webBtn).toHaveAttribute('aria-pressed', 'true');

  await page.getByRole('textbox', { name: 'Message' }).fill('What is Rust?');
  await page.getByRole('button', { name: 'Send', exact: true }).click();
  await expect(page.getByText('Rust is a systems language [1].')).toBeVisible();
  const sourceLink = page.getByRole('link', { name: /Rust Docs/ });
  await expect(sourceLink).toHaveAttribute('href', 'https://doc.rust-lang.org');

  await page.reload();
  await expect(page.getByRole('button', { name: 'Web', exact: true })).toHaveAttribute('aria-pressed', 'true');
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
