// Exercise the real composer and router with controlled HTTP responses.
import { expect, test, type Page } from '@playwright/test';

/** Model committed creates, selection writes and message dispatch at the HTTP boundary. */
async function chatApi(page: Page, hold: 'create' | 'select' | 'reject') {
  const held = Promise.withResolvers<void>();
  const release = Promise.withResolvers<void>();
  const finished = Promise.withResolvers<void>();
  const keys: string[] = [];
  const selections: string[] = [];
  const messages: string[] = [];
  const chat = { id: 'first', title: 'New chat', updated_at: 1, messages: [] };
  const other = { ...chat, id: 'other', title: 'Other chat' };
  let active: string | null = null;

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
    } else if (path === '/api/settings') {
      if (request.method() === 'PATCH') {
        const key = request.postDataJSON().active_conversation_id;
        selections.push(key);
        if (hold === 'select' && selections.length === 1) {
          held.resolve();
          await release.promise;
          await route.fulfill({ status: 503, body: 'Late selection error' });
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
      await route.fulfill({ json: { active_conversation_id: active, enable_thinking: true } });
    } else if (path.endsWith('/messages')) {
      messages.push(request.postDataJSON().content);
      await route.fulfill({ contentType: 'text/event-stream', body: 'data: {"type":"done"}\n\n' });
    } else if (path === '/api/conversations') {
      await route.fulfill({ json: keys.length ? [chat, other] : [] });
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

for (const hold of ['create', 'select'] as const) {
  test(`Stop unlocks the composer while ${hold} is pending`, async ({ page }) => {
    const api = await chatApi(page, hold);
    await page.goto('/chat');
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
      await expect(page.locator('.thread .user')).toHaveText('Edited');
      await expect(send).toBeVisible();
      expect(api.messages).toEqual(['Edited']);
      expect(api.selections).toEqual(hold === 'create' ? ['first'] : ['first', 'first']);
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
      expect(api.selections.at(-1)).toBe('other');
      expect(api.messages).toEqual(['Edited']);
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
