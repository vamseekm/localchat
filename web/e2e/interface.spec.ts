// Verify Option A tonal layout, icon controls, custom progress bars, and narrow geometry.
import { expect, test, type Page } from '@playwright/test';

/** Serve deterministic Chat, Weights, and Settings responses for UI behavior checks. */
async function mockApp(page: Page) {
  const now = Date.now();
  const conversations = [
    { id: 'c1', title: 'SQLite WAL checkpoint tuning', updated_at: now },
    { id: 'c2', title: 'Compare Q4_K_M and Q6_K memory', updated_at: now - 86_400_000 }
  ];
  const detail = {
    ...conversations[0],
    messages: [
      { role: 'user', content: 'Short prompt check?' },
      { role: 'assistant', content: '<think>Check passive vs truncate checkpoints.</think>Keep passive checkpoints during normal use.' }
    ]
  };
  let settings = {
    active_conversation_id: 'c1',
    active_weight_id: 'qwen3-8b:q4',
    auto_load_last_weights: true,
    enable_thinking: true,
    temperature: 0.7,
    top_p: 0.9,
    system_prompt: null as string | null,
    storage_path: '/tmp/lchat.db'
  };
  const weights = [
    {
      id: 'qwen3-14b', name: 'Qwen3 14B', parameters: '14.8B', license: 'Apache-2.0',
      variants: [{
        id: 'qwen3-14b:q4', quantization: 'Q4_K_M', size_bytes: 9_663_676_416,
        repo: 'unsloth/Qwen3-14B-GGUF', files: ['qwen3-14b-q4.gguf'], active: false,
        download: { state: 'downloading', downloaded_bytes: 6_184_752_906, total_bytes: 9_663_676_416, bytes_per_sec: 65_431_142 }
      }]
    },
    {
      id: 'qwen3-8b', name: 'Qwen3 8B', parameters: '8.2B', license: 'Apache-2.0',
      variants: [
        {
          id: 'qwen3-8b:q4', quantization: 'Q4_K_M', size_bytes: 5_368_709_120,
          repo: 'unsloth/Qwen3-8B-GGUF', files: ['qwen3-8b-q4.gguf'], active: true,
          download: { state: 'downloaded', size_bytes: 5_368_709_120 }
        },
        {
          id: 'qwen3-8b:q6', quantization: 'Q6_K', size_bytes: 7_194_070_220,
          repo: 'unsloth/Qwen3-8B-GGUF', files: ['qwen3-8b-q6.gguf'], active: false,
          download: { state: 'paused', downloaded_bytes: 2_230_161_768, total_bytes: 7_194_070_220 }
        }
      ]
    }
  ];

  await page.route('**/api/**', async route => {
    const req = route.request();
    const path = new URL(req.url()).pathname;
    if (path === '/api/conversations') return route.fulfill({ json: conversations });
    if (path === '/api/conversations/c1') return route.fulfill({ json: detail });
    if (path === '/api/settings/selection-tickets') return route.fulfill({ json: 1 });
    if (path === '/api/settings') {
      if (req.method() === 'PATCH') settings = { ...settings, ...req.postDataJSON() };
      return route.fulfill({ json: settings });
    }
    if (path === '/api/weights/status') {
      return route.fulfill({ json: { status: 'ready', weights_name: 'Qwen3 8B · Q4_K_M' } });
    }
    if (path === '/api/weights') return route.fulfill({ json: { weights } });
    return route.fulfill({ json: {} });
  });
}

test('Chat uses borderless tonal surfaces, icon row actions, and right-aligned user turns', async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  await mockApp(page);
  await page.goto('/chat/c1');

  await expect(page.getByRole('textbox', { name: 'Message' })).toBeFocused();

  // Top bar and composer footer omit harsh horizontal dividers.
  const borders = await page.evaluate(() => ({
    headerBottom: getComputedStyle(document.querySelector('header')!).borderBottomWidth,
    footerTop: getComputedStyle(document.querySelector('footer')!).borderTopWidth,
    overflowX: document.documentElement.scrollWidth > window.innerWidth
  }));
  expect(borders).toEqual({ headerBottom: '0px', footerTop: '0px', overflowX: false });

  // Active sidebar row uses accessible icon actions rather than text Edit/Del buttons.
  const rename = page.getByRole('button', { name: 'Rename conversation' });
  const remove = page.getByRole('button', { name: 'Delete conversation' });
  await expect(rename).toBeVisible();
  await expect(remove).toBeVisible();
  await expect(rename).toHaveText('');
  await expect(remove).toHaveText('');
  await rename.click();
  await expect(page.getByRole('textbox', { name: 'Conversation title' })).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(page.getByRole('textbox', { name: 'Message' })).toBeFocused();

  // Short user prompt renders as a compact right-aligned borderless tonal card.
  const geometry = await page.evaluate(() => {
    const col = document.querySelector('.thread .column')!.getBoundingClientRect();
    const user = document.querySelector('.thread .user')!;
    const rect = user.getBoundingClientRect();
    return {
      borderTop: getComputedStyle(user).borderTopWidth,
      widthRatio: rect.width / col.width,
      rightDelta: Math.abs(col.right - rect.right)
    };
  });
  expect(geometry.borderTop).toBe('0px');
  expect(geometry.widthRatio).toBeLessThan(0.6);
  expect(geometry.rightDelta).toBeLessThan(2);
});

test('Narrow Chat drawer toggles cleanly without horizontal overflow', async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await mockApp(page);
  await page.goto('/chat/c1');

  await expect(page.getByRole('complementary', { name: 'Conversations' })).toBeHidden();
  await page.getByRole('button', { name: 'Toggle chat sidebar' }).click();
  await expect(page.getByRole('complementary', { name: 'Conversations' })).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(page.getByRole('complementary', { name: 'Conversations' })).toBeHidden();

  const overflowX = await page.evaluate(() => document.documentElement.scrollWidth > window.innerWidth);
  expect(overflowX).toBe(false);
});

test('Weights uses borderless cards and custom accessible progress bars', async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  await mockApp(page);
  await page.goto('/weights');

  await expect(page.getByRole('heading', { name: 'Weights', exact: true })).toBeVisible();
  const bars = page.getByRole('progressbar', { name: 'Download progress' });
  await expect(bars).toHaveCount(2);
  await expect(bars.nth(0)).toHaveAttribute('aria-valuenow', '64');
  await expect(bars.nth(1)).toHaveAttribute('aria-valuenow', '31');

  const layout = await page.evaluate(() => ({
    nativeProgressCount: document.querySelectorAll('progress').length,
    cardBorder: getComputedStyle(document.querySelector('.weights article')!).borderTopWidth,
    overflowX: document.documentElement.scrollWidth > window.innerWidth
  }));
  expect(layout).toEqual({ nativeProgressCount: 0, cardBorder: '0px', overflowX: false });
});

test('Settings uses borderless cards and preserves switch and stepper controls', async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await mockApp(page);
  await page.goto('/settings');

  const autoLoad = page.getByRole('switch', { name: 'Auto-load last weights' });
  await expect(autoLoad).toHaveAttribute('aria-checked', 'true');
  await autoLoad.click();
  await expect(autoLoad).toHaveAttribute('aria-checked', 'false');

  await page.getByRole('button', { name: 'Increase Temperature' }).click();
  await expect(page.getByRole('status', { name: 'Temperature' })).toHaveText('0.80');

  const layout = await page.evaluate(() => ({
    sectionBorder: getComputedStyle(document.querySelector('.page section')!).borderTopWidth,
    overflowX: document.documentElement.scrollWidth > window.innerWidth
  }));
  expect(layout).toEqual({ sectionBorder: '0px', overflowX: false });
});
