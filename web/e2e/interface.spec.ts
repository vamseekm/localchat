// Verify Option A workspace rail, Markdown replies, weights switcher, split view, and narrow geometry.
import { expect, test, type Page } from '@playwright/test';

/** Serve deterministic Chat, Weights, Hub search, and Settings responses for UI checks. */
async function mockApp(page: Page) {
  const now = Date.now();
  const conversations = [
    { id: 'c1', title: 'SQLite WAL checkpoint tuning', updated_at: now },
    { id: 'c2', title: 'Compare Q4_K_M and Q6_K memory', updated_at: now - 86_400_000 }
  ];
  const longThought = [
    'Line 1: Inspect WAL locking semantics during active streaming persistence.',
    'Line 2: Compare PASSIVE, RESTART, and TRUNCATE checkpoint behavior.',
    'Line 3: Confirm busy_timeout avoids SQLITE_BUSY under brief reader overlap.',
    'Line 4: Keep wal_autocheckpoint at 1000 pages for steady local chat writes.',
    'Line 5: Reserve TRUNCATE for clean server shutdown only.'
  ].join('\n');
  const detail = {
    ...conversations[0],
    messages: [
      { role: 'user', content: 'Short prompt check?' },
      {
        role: 'assistant',
        content: [
          `<think>${longThought}</think>`,
          'Use `WAL` mode with **PASSIVE** checkpoints.',
          '',
          '### Recommended pragmas',
          '',
          '```sql',
          'PRAGMA journal_mode = WAL;',
          'PRAGMA busy_timeout = 5000;',
          '```',
          '',
          '| Mode | Blocks writers |',
          '| --- | --- |',
          '| `PASSIVE` | No |',
          '| `TRUNCATE` | Yes |'
        ].join('\n')
      }
    ]
  };
  let settings = {
    active_conversation_id: 'c1',
    active_weight_id: 'qwen3-8b:q4',
    auto_load_last_weights: true,
    enable_thinking: true,
    temperature: 0.7,
    top_p: 0.9,
    system_prompt: 'Answer directly.\nUse verified SQLite settings.' as string | null,
    storage_path: '/tmp/lchat.db'
  };
  let activeId = 'qwen3-8b:q4';
  const loadCalls: string[] = [];
  const makeWeights = () => [
    {
      id: 'qwen3-14b', name: 'Qwen3 14B', parameters: '14.8B', license: 'Apache-2.0',
      variants: [
        {
          id: 'qwen3-14b:q4', quantization: 'Q4_K_M', size_bytes: 9_663_676_416,
          repo: 'unsloth/Qwen3-14B-GGUF', files: ['qwen3-14b-q4.gguf'], active: activeId === 'qwen3-14b:q4',
          download: { state: 'downloading', downloaded_bytes: 6_184_752_906, total_bytes: 9_663_676_416, bytes_per_sec: 65_431_142 }
        },
        {
          id: 'qwen3-14b:q8', quantization: 'Q8_0', size_bytes: 15_700_000_000,
          repo: 'unsloth/Qwen3-14B-GGUF', files: ['qwen3-14b-q8.gguf'], active: activeId === 'qwen3-14b:q8',
          download: { state: 'downloaded', size_bytes: 15_700_000_000 }
        }
      ]
    },
    {
      id: 'qwen3-8b', name: 'Qwen3 8B', parameters: '8.2B', license: 'Apache-2.0',
      variants: [
        {
          id: 'qwen3-8b:q4', quantization: 'Q4_K_M', size_bytes: 5_368_709_120,
          repo: 'unsloth/Qwen3-8B-GGUF', files: ['qwen3-8b-q4.gguf'], active: activeId === 'qwen3-8b:q4',
          download: { state: 'downloaded', size_bytes: 5_368_709_120 }
        },
        {
          id: 'qwen3-8b:q6', quantization: 'Q6_K', size_bytes: 7_194_070_220,
          repo: 'unsloth/Qwen3-8B-GGUF', files: ['qwen3-8b-q6.gguf'], active: activeId === 'qwen3-8b:q6',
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
    if (path === '/api/conversations/c2') return route.fulfill({ json: { ...conversations[1], messages: [] } });
    if (path === '/api/settings/selection-tickets') return route.fulfill({ json: 1 });
    if (path === '/api/settings') {
      if (req.method() === 'PATCH') settings = { ...settings, ...req.postDataJSON() };
      return route.fulfill({ json: settings });
    }
    if (path === '/api/weights/status') {
      const weightsName = activeId === 'qwen3-14b:q8' ? 'Qwen3 14B · Q8_0' : 'Qwen3 8B · Q4_K_M';
      return route.fulfill({ json: { status: 'ready', weights_name: weightsName } });
    }
    if (path === '/api/weights') return route.fulfill({ json: { weights: makeWeights() } });
    if (path.startsWith('/api/weights/') && path.endsWith('/load') && req.method() === 'POST') {
      activeId = decodeURIComponent(path.slice('/api/weights/'.length, -'/load'.length));
      loadCalls.push(activeId);
      return route.fulfill({ json: { weights: makeWeights() } });
    }
    if (path === '/api/weights/search') {
      return route.fulfill({
        json: {
          results: [{
            id: 'qwen3-8b',
            display_name: 'Qwen3 8B',
            base_repo: 'Qwen/Qwen3-8B',
            total_downloads: 412_800,
            max_likes: 1_900,
            sources: [{ repo: 'unsloth/Qwen3-8B-GGUF', author: 'unsloth', gated: false, license: 'Apache-2.0' }]
          }]
        }
      });
    }
    if (path === '/api/weights/search/files') {
      return route.fulfill({
        json: {
          repo: 'unsloth/Qwen3-8B-GGUF',
          card: {
            summary: 'Dense 8.2B multilingual reasoning checkpoint with native thinking toggle support.',
            architecture: 'qwen3',
            parameters: '8.2B',
            context_length: 131072,
            license: 'Apache-2.0',
            pipeline_tag: 'text-generation',
            last_modified: '2026-04-28T00:00:00Z',
            source_url: 'https://huggingface.co/Qwen/Qwen3-8B'
          },
          variants: [
            {
              weight_id: 'qwen3-8b:q4', repo: 'unsloth/Qwen3-8B-GGUF', files: ['qwen3-8b-q4.gguf'],
              quantization: 'Q4_K_M', size_bytes: 5_368_709_120, download: { state: 'not_downloaded' }
            }
          ]
        }
      });
    }
    return route.fulfill({ json: {} });
  });
  return { loadCalls };
}

test('Option A desktop Chat renders full-height rail, Markdown, thinking toggle, filter, and weights switcher', async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  const api = await mockApp(page);
  await page.goto('/chat/c1');

  await expect(page.getByRole('textbox', { name: 'Message' })).toBeFocused();

  // Desktop uses the full-height left rail without a top header bar or horizontal overflow.
  const shellGeometry = await page.evaluate(() => {
    const rail = document.querySelector('aside.rail')!.getBoundingClientRect();
    const brand = document.querySelector('aside.rail .brand')!.getBoundingClientRect();
    return {
      mobileBarCount: document.querySelectorAll('header.mobile-bar').length,
      railHeight: rail.height,
      brandLeft: brand.left,
      overflowX: document.documentElement.scrollWidth > window.innerWidth
    };
  });
  expect(shellGeometry.mobileBarCount).toBe(0);
  expect(shellGeometry.railHeight).toBe(800);
  expect(shellGeometry.overflowX).toBe(false);

  // Markdown blocks render structured headings, code blocks with Copy, and tables.
  await expect(page.getByRole('heading', { name: 'Recommended pragmas' })).toBeVisible();
  await expect(page.locator('.code-block pre code')).toContainText('PRAGMA journal_mode = WAL;');
  await expect(page.locator('.table-wrap table tbody tr')).toHaveCount(2);
  await expect(page.getByRole('button', { name: 'Copy reply' })).toBeVisible();

  // Thinking disclosure expands and collapses cleanly while keeping text selectable.
  const thinkingToggle = page.getByRole('button', { name: 'Thinking' });
  await expect(thinkingToggle).toHaveAttribute('aria-expanded', 'false');
  await thinkingToggle.click();
  await expect(thinkingToggle).toHaveAttribute('aria-expanded', 'true');
  await thinkingToggle.click();
  await expect(thinkingToggle).toHaveAttribute('aria-expanded', 'false');

  // Sidebar filter narrows conversations and Escape clears back to the composer.
  const filter = page.getByRole('textbox', { name: 'Filter conversations' });
  await filter.fill('memory');
  await expect(page.getByRole('link', { name: 'Compare Q4_K_M and Q6_K memory' })).toBeVisible();
  await expect(page.getByRole('link', { name: 'SQLite WAL checkpoint tuning' })).toHaveCount(0);
  await filter.press('Escape');
  await expect(filter).toHaveValue('');
  await expect(page.getByRole('textbox', { name: 'Message' })).toBeFocused();

  // Inline composer weights switcher opens cleanly above the composer and loads another weight.
  const switcher = page.getByRole('button', { name: 'Qwen3 8B · Q4_K_M' });
  await switcher.click();
  const menu = page.getByRole('menu', { name: 'Switch weights' });
  await expect(menu).toBeVisible();
  const popoverClearance = await page.evaluate(() => {
    const pop = document.querySelector('.weights-popover')!.getBoundingClientRect();
    const box = document.querySelector('.composer')!.getBoundingClientRect();
    return pop.bottom <= box.top;
  });
  expect(popoverClearance).toBe(true);
  await menu.getByRole('menuitem', { name: /Qwen3 14B · Q8_0/ }).click();
  await expect.poll(() => api.loadCalls).toEqual(['qwen3-14b:q8']);

  // Active sidebar row uses accessible icon actions and Escape cancels rename cleanly.
  const rename = page.getByRole('button', { name: 'Rename conversation' });
  const remove = page.getByRole('button', { name: 'Delete conversation' });
  await expect(rename).toHaveText('');
  await expect(remove).toHaveText('');
  await rename.click();
  await expect(page.getByRole('textbox', { name: 'Conversation title' })).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(page.getByRole('textbox', { name: 'Message' })).toBeFocused();

  // Short user prompt remains right-aligned and borderless.
  const userGeometry = await page.evaluate(() => {
    const col = document.querySelector('.thread .column')!.getBoundingClientRect();
    const user = document.querySelector('.thread .user')!;
    const rect = user.getBoundingClientRect();
    return {
      borderTop: getComputedStyle(user).borderTopWidth,
      widthRatio: rect.width / col.width,
      rightDelta: Math.abs(col.right - rect.right)
    };
  });
  expect(userGeometry.borderTop).toBe('0px');
  expect(userGeometry.widthRatio).toBeLessThan(0.6);
  expect(userGeometry.rightDelta).toBeLessThan(2);

  // Visiting an empty conversation centers the composer optically in the canvas.
  await page.getByRole('link', { name: 'Compare Q4_K_M and Q6_K memory' }).click();
  await expect(page.locator('.centered-stage')).toBeVisible();
  const centeredMid = await page.evaluate(() => {
    const box = document.querySelector('.composer')!.getBoundingClientRect();
    return box.top + box.height / 2;
  });
  expect(centeredMid).toBeGreaterThan(280);
  expect(centeredMid).toBeLessThan(520);

  // Switching to Weights keeps the rail brand anchored at the exact same x coordinate.
  await page.getByRole('link', { name: /^Weights/ }).click();
  await expect(page.getByRole('heading', { name: 'Weights', exact: true })).toBeVisible();
  const weightsBrandLeft = await page.evaluate(() =>
    document.querySelector('aside.rail .brand')!.getBoundingClientRect().left
  );
  expect(Math.abs(weightsBrandLeft - shellGeometry.brandLeft)).toBeLessThan(1);

  // Desktop rail collapses to the slim 52 px icon rail without overflow.
  await page.getByRole('button', { name: 'Toggle sidebar' }).click();
  const collapsedWidth = await page.evaluate(() => document.querySelector('aside.rail')!.getBoundingClientRect().width);
  expect(collapsedWidth).toBe(52);
});

test('Narrow Chat uses a single compact header bar and slide-over workspace drawer', async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await mockApp(page);
  await page.goto('/chat/c1');

  const toggle = page.getByRole('button', { name: 'Toggle sidebar' });
  await expect(toggle).toBeVisible();
  await expect(page.getByRole('complementary', { name: 'Workspace' })).toBeHidden();
  const barHeight = await page.evaluate(() => document.querySelector('header.mobile-bar')!.getBoundingClientRect().height);
  expect(barHeight).toBe(48);

  await toggle.click();
  await expect(page.getByRole('complementary', { name: 'Workspace' })).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(page.getByRole('complementary', { name: 'Workspace' })).toBeHidden();

  const overflowX = await page.evaluate(() => document.documentElement.scrollWidth > window.innerWidth);
  expect(overflowX).toBe(false);
});

test('Weights uses two-tone Split View, tabular precision alignment, and custom progress bars', async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  await mockApp(page);
  await page.goto('/weights');

  await expect(page.getByRole('heading', { name: 'Weights', exact: true })).toBeVisible();
  const bars = page.getByRole('progressbar', { name: 'Download progress' });
  await expect(bars).toHaveCount(2);
  await expect(bars.nth(0)).toHaveAttribute('aria-valuenow', '64');
  await expect(bars.nth(1)).toHaveAttribute('aria-valuenow', '31');

  // Hub search renders distinct surface tones between results list and detail pane.
  await page.getByRole('textbox', { name: 'Search Hugging Face' }).fill('qwen3');
  await page.getByRole('button', { name: 'Search', exact: true }).click();
  await expect(page.getByText('Model card', { exact: true })).toBeVisible();
  await expect(page.getByText('128K', { exact: true })).toBeVisible();

  const layout = await page.evaluate(() => {
    const listBg = getComputedStyle(document.querySelector('.split .list')!).backgroundColor;
    const detailBg = getComputedStyle(document.querySelector('.split .detail')!).backgroundColor;
    const sizes = [...document.querySelectorAll('.weights article .variant .size')].map(el => el.getBoundingClientRect().left);
    return {
      nativeProgressCount: document.querySelectorAll('progress').length,
      cardBorder: getComputedStyle(document.querySelector('.weights article')!).borderTopWidth,
      distinctSplitTones: listBg !== detailBg,
      alignedSizes: sizes.length >= 2 && Math.abs(sizes[0] - sizes[1]) < 1,
      overflowX: document.documentElement.scrollWidth > window.innerWidth
    };
  });
  expect(layout).toEqual({
    nativeProgressCount: 0,
    cardBorder: '0px',
    distinctSplitTones: true,
    alignedSizes: true,
    overflowX: false
  });
});

test('Settings renders multi-line system prompt, synced sliders, switches, and storage copy', async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await mockApp(page);
  await page.goto('/settings');

  const prompt = page.getByRole('textbox', { name: 'System prompt' });
  await expect(prompt).toHaveJSProperty('tagName', 'TEXTAREA');
  await expect(prompt).toHaveValue('Answer directly.\nUse verified SQLite settings.');

  const autoLoad = page.getByRole('switch', { name: 'Auto-load last weights' });
  await expect(autoLoad).toHaveAttribute('aria-checked', 'true');
  await autoLoad.click();
  await expect(autoLoad).toHaveAttribute('aria-checked', 'false');

  await page.getByRole('button', { name: 'Increase Temperature' }).click();
  await expect(page.getByRole('status', { name: 'Temperature' })).toHaveText('0.80');
  await expect(page.getByRole('slider', { name: 'Temperature slider' })).toHaveValue('0.8');

  await expect(page.getByRole('button', { name: 'Copy', exact: true })).toBeVisible();

  const layout = await page.evaluate(() => ({
    sectionBorder: getComputedStyle(document.querySelector('.page section')!).borderTopWidth,
    overflowX: document.documentElement.scrollWidth > window.innerWidth
  }));
  expect(layout).toEqual({ sectionBorder: '0px', overflowX: false });
});
