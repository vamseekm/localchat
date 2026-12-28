// Forward an old browser request after its document closes. Both writes reach SQLite.
import { test, expect, type APIRequestContext } from '@playwright/test';

test.skip(process.env.LOCALCHAT_TEST_ISOLATED_BACKEND !== '1', 'Requires a disposable embedded server');

async function createChat(request: APIRequestContext, title: string): Promise<string> {
  const response = await request.post('/api/conversations', { data: { title } });
  expect(response.ok()).toBe(true);
  return (await response.json()).id;
}

async function savedChat(request: APIRequestContext): Promise<string | null> {
  const response = await request.get('/api/settings');
  expect(response.ok()).toBe(true);
  return (await response.json()).active_conversation_id;
}

test('Reload keeps the newer chat after an old selection reaches SQLite', async ({ page, request }) => {
  const first = await createChat(request, 'First');
  const other = await createChat(request, 'Other');
  const settings = '/api/settings';
  // Also cover a reload where the destination is already saved.
  expect((await request.patch(settings, { data: { active_conversation_id: other } })).ok()).toBe(true);
  const held = Promise.withResolvers<void>();
  const release = Promise.withResolvers<void>();
  const forwarded = Promise.withResolvers<number>();
  await page.route('**/api/settings', async route => {
    const pending = route.request();
    if (pending.method() !== 'PATCH' || pending.postDataJSON().active_conversation_id !== first) {
      await route.continue();
      return;
    }
    const data = pending.postDataJSON();
    held.resolve();
    await release.promise;
    try {
      const response = await request.patch(settings, { data, headers: pending.headers() });
      forwarded.resolve(response.status());
    } catch (error) {
      forwarded.reject(error);
    }
    await route.abort();
  });
  try {
    await page.goto('/chat/' + first);
    await held.promise;
    await page.getByRole('link', { name: 'Other', exact: true }).click();
    await expect(page).toHaveURL(new RegExp('/chat/' + other + '$'));
    await page.reload();
    await expect(page.getByRole('textbox', { name: 'Message' })).toBeFocused();
    expect(await savedChat(request)).toBe(other);
    release.resolve();
    expect(await forwarded.promise).toBe(409);
    expect(await savedChat(request)).toBe(other);
    await page.goto('/chat');
    await expect(page).toHaveURL(new RegExp('/chat/' + other + '$'));
    await page.unrouteAll({ behavior: 'wait' });
    // A fresh choice of the first chat must still work.
    await page.getByRole('link', { name: 'First', exact: true }).click();
    await expect(page.getByRole('textbox', { name: 'Message' })).toBeFocused();
    await expect.poll(() => savedChat(request)).toBe(first);
  } finally {
    release.resolve();
    await page.unrouteAll({ behavior: 'wait' });
  }
});

test('An old page cannot retry a rejected selection over a fresh choice', async ({ page, context, request }) => {
  const first = await createChat(request, 'Earlier tab');
  const other = await createChat(request, 'Later tab');
  const held = Promise.withResolvers<void>();
  const release = Promise.withResolvers<void>();
  await page.route('**/api/settings', async route => {
    if (route.request().method() === 'PATCH') {
      held.resolve();
      await release.promise;
    }
    await route.continue();
  });
  try {
    await page.goto('/chat/' + first);
    await held.promise;
    const draft = page.getByRole('textbox', { name: 'Message' });
    await draft.fill(' Draft on the earlier tab ');
    const later = await context.newPage();
    await later.goto('/chat/' + other);
    await expect(later.getByRole('textbox', { name: 'Message' })).toBeFocused();
    release.resolve();
    await expect(page.getByRole('alert').filter({ hasText: 'selected conversation changed' })).toBeVisible();
    expect(await savedChat(request)).toBe(other);
    await expect(draft).toHaveValue(' Draft on the earlier tab ');
    await page.getByRole('button', { name: 'Retry' }).click();
    await expect(draft).toBeFocused();
    expect(await savedChat(request)).toBe(first);
    await expect(draft).toHaveValue(' Draft on the earlier tab ');
    await page.getByRole('link', { name: 'Later tab', exact: true }).click();
    await expect(draft).toBeFocused();
    await expect(draft).toHaveValue('');
  } finally {
    release.resolve();
    await page.unrouteAll({ behavior: 'wait' });
  }
});

for (const outcome of ['conflict', 'lost response'] as const) {
  test(`Explicit Send retries a selection after ${outcome}`, async ({ page, request }) => {
    const other = await createChat(request, 'Other conversation');
    const tickets: number[] = [];
    const uploads: string[] = [];
    const initialRead = Promise.withResolvers<void>();
    page.on('request', req => {
      if (req.method() === 'POST' && req.url().endsWith('/messages')) uploads.push(req.postDataJSON().content);
    });
    await page.route('**/api/settings', async route => {
      if (route.request().method() !== 'PATCH') {
        await initialRead.promise;
        return route.continue();
      }
      tickets.push(route.request().postDataJSON().selection_ticket);
      if (tickets.length !== 1) return route.continue();
      if (outcome === 'conflict') {
        const newer = await request.patch('/api/settings', { data: { active_conversation_id: other } });
        expect(newer.ok()).toBe(true);
      }
      const response = await route.fetch();
      if (outcome === 'lost response') {
        expect(response.ok()).toBe(true);
        return route.abort();
      }
      expect(response.status()).toBe(409);
      return route.fulfill({ response });
    });
    await page.goto('/chat/missing');
    const draft = page.getByRole('textbox', { name: 'Message' });
    const send = page.getByRole('button', { name: 'Send', exact: true });
    try {
      await draft.fill('Original');
    } finally {
      initialRead.resolve();
    }
    await expect(send).toBeEnabled();
    await send.click();
    await expect(send).toBeEnabled();
    await expect(draft).toHaveValue('Original');
    expect(uploads).toEqual([]);
    expect(tickets).toHaveLength(1);

    const chatUrl = page.url();
    await draft.fill('Edited message');
    await send.click();
    await expect(draft).toHaveValue('');
    await expect(send).toBeVisible();
    expect(uploads).toEqual(['Edited message']);
    expect(tickets).toHaveLength(2);
    if (outcome === 'conflict') expect(tickets[1]).toBeGreaterThan(tickets[0]);
    else expect(tickets[1]).toBe(tickets[0]);
    expect(page.url()).toBe(chatUrl);
    await page.reload();
    await expect(page.locator('.thread .user')).toHaveText(['Edited message']);
  });
}

test('Retry clears the draft when another tab deleted its chat', async ({ page, context, request }) => {
  const chat = await createChat(request, 'Chat to delete');
  await page.route('**/api/settings', route => route.request().method() === 'PATCH'
    ? route.fulfill({ status: 503, body: 'Selection unavailable' })
    : route.continue());
  await page.goto('/chat/' + chat);
  const retry = page.getByRole('button', { name: 'Retry' });
  await expect(retry).toBeVisible();
  const draft = page.getByRole('textbox', { name: 'Message' });
  await draft.fill('Only for the deleted chat');

  const other = await context.newPage();
  await other.goto('/chat/' + chat);
  await expect(other.getByRole('textbox', { name: 'Message' })).toBeFocused();
  await other.getByRole('button', { name: 'Delete conversation' }).click();
  await expect.poll(async () => (await request.get('/api/conversations/' + chat)).status()).toBe(404);

  await retry.click();
  await expect(page).toHaveURL(/\/chat$/);
  await expect(page.getByText('Conversation not found.', { exact: true })).toBeVisible();
  await expect(draft).toHaveValue('');
  await expect(page.getByRole('button', { name: 'Send', exact: true })).toBeDisabled();
});

test('Delete follows the selected conversation state', async ({ page, request }) => {
  const id = await createChat(request, 'Delete state');
  const path = '/api/conversations/' + id;
  const releaseDetail = Promise.withResolvers<void>();
  const releaseReply = Promise.withResolvers<void>();
  await page.route('**' + path, async route => {
    await releaseDetail.promise;
    await route.fulfill({ status: 503, body: 'Conversation unavailable' });
  }, { times: 1 });
  await page.route('**' + path + '/messages', async route => {
    await releaseReply.promise;
    await route.abort();
  });
  const remove = page.getByRole('button', { name: 'Delete conversation' });
  try {
    await page.goto('/chat/' + id);
    await expect(remove).toBeVisible();
    await expect(remove).toBeDisabled();
    releaseDetail.resolve();
    const retry = page.getByRole('button', { name: 'Retry' });
    await expect(retry).toBeVisible();
    await expect(remove).toBeDisabled();
    const opacity = () => remove.evaluate(button => Number(getComputedStyle(button).opacity));
    const disabledOpacity = await opacity();
    await retry.click();
    await expect(remove).toBeEnabled();
    expect(disabledOpacity).toBeLessThan(await opacity());

    await page.getByRole('textbox', { name: 'Message' }).fill('Pending reply');
    const dispatched = page.waitForRequest(req => req.url().endsWith(path + '/messages'));
    await page.getByRole('button', { name: 'Send', exact: true }).click();
    await dispatched;
    await remove.click();
    await expect.poll(async () => (await request.get(path)).status()).toBe(404);
  } finally {
    releaseDetail.resolve();
    releaseReply.resolve();
    await page.unrouteAll({ behavior: 'wait' });
  }
});

test('Attached file persists across reload and soft-deletes with its conversation', async ({ page, request }) => {
  const createResp = await request.post('/api/conversations', { data: {} });
  expect(createResp.ok()).toBe(true);
  const convId: string = (await createResp.json()).id;

  await page.goto('/chat/' + convId);
  await expect(page.getByRole('textbox', { name: 'Message' })).toBeFocused();

  const fileInput = page.locator('input[type="file"]');
  await fileInput.setInputFiles({
    name: 'metrics.csv',
    mimeType: 'text/csv',
    buffer: Buffer.from('metric,value\nlatency_ms,42\n')
  });

  const chip = page.locator('.att-chip');
  await expect(chip).toContainText('metrics.csv');
  await expect(chip).toContainText('27 B');

  const send = page.getByRole('button', { name: 'Send', exact: true });
  await expect(send).toBeEnabled();
  await send.click();

  await expect(page.locator('.user .att-row')).toContainText('metrics.csv');

  // Reloading from SQLite restores the attachment row, auto-title, and extracted preview text.
  await page.reload();
  const row = page.locator('.user .att-row', { hasText: 'metrics.csv' });
  await expect(row).toBeVisible();
  await row.click();
  await expect(page.locator('.user .att-preview-body')).toContainText('latency_ms,42');

  // Fetch bound attachment ID, then delete conversation and verify soft-delete cascade.
  const conv = await (await request.get('/api/conversations/' + convId)).json();
  expect(conv.title).toBe('metrics.csv');
  const attId: string = conv.messages[0].attachments[0].id;
  expect((await request.get('/api/attachments/' + attId)).status()).toBe(200);
  expect((await request.delete('/api/conversations/' + convId)).status()).toBe(204);
  expect((await request.get('/api/attachments/' + attId)).status()).toBe(404);
});
