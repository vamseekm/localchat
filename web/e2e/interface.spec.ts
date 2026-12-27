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
    active_weight_id: 'qwen3-8b:q4' as string | null,
    auto_load_last_weights: true,
    idle_unload_minutes: null as number | null,
    enable_thinking: true,
    enable_web_search: true,
    enable_python: true,
    temperature: 0.7,
    top_p: 0.9,
    system_prompt: 'Answer directly.\nUse verified SQLite settings.' as string | null,
    storage_path: '/tmp/localchat.db'
  };
  let activeId = 'qwen3-8b:q4';
  const loadCalls: string[] = [];
  let unloadCalls = 0;
  const settingsPatches: Record<string, unknown>[] = [];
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
        },
        {
          id: 'qwen3-8b:q8', quantization: 'Q8_0', size_bytes: 8_700_000_000,
          repo: 'unsloth/Qwen3-8B-GGUF', files: ['qwen3-8b-q8.gguf'], active: activeId === 'qwen3-8b:q8',
          download: { state: 'queued', position: 1, downloaded_bytes: 0, total_bytes: 8_700_000_000 }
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
      if (req.method() === 'PATCH') {
        const patch = req.postDataJSON();
        settingsPatches.push(patch);
        settings = { ...settings, ...patch };
      }
      return route.fulfill({ json: settings });
    }
    if (path === '/api/weights/status') {
      if (!activeId) {
        return route.fulfill({
          json: {
            status: 'unloaded',
            weights_name: 'No weights loaded',
            error: 'Download weights on the Weights page to run locally.'
          }
        });
      }
      const weightsName = activeId === 'qwen3-14b:q8' ? 'Qwen3 14B · Q8_0' : 'Qwen3 8B · Q4_K_M';
      return route.fulfill({ json: { status: 'ready', weights_name: weightsName } });
    }
    if (path === '/api/weights') return route.fulfill({ json: { weights: makeWeights() } });
    if (path === '/api/weights/unload' && req.method() === 'POST') {
      unloadCalls += 1;
      activeId = '';
      settings = { ...settings, active_weight_id: null };
      return route.fulfill({ json: { weights: makeWeights() } });
    }
    if (path.startsWith('/api/weights/') && path.endsWith('/load') && req.method() === 'POST') {
      activeId = decodeURIComponent(path.slice('/api/weights/'.length, -'/load'.length));
      settings = { ...settings, active_weight_id: activeId };
      loadCalls.push(activeId);
      return route.fulfill({ json: { weights: makeWeights() } });
    }
    if (path === '/api/weights/search') {
      const sort = new URL(req.url()).searchParams.get('sort') ?? 'trending';
      const repos = [
        {
          repo: 'unsloth/Muse-Glimmer-1.5-30B-GGUF',
          author: 'unsloth',
          name: 'Muse-Glimmer-1.5-30B',
          base_repo: 'org/Muse-Glimmer-1.5-30B',
          downloads: 1_540_000,
          likes: 640,
          gated: false,
          private: false,
          license: 'Apache-2.0',
          created_at: new Date(now - 4 * 86_400_000).toISOString(),
          last_modified: new Date(now - 86_400_000).toISOString(),
          parameters: '27.9B',
          context_length: 1_048_576,
          architecture: 'muse-glimmer'
        },
        {
          repo: 'ggml-org/Muse-Glimmer-1.5-30B-GGUF',
          author: 'ggml-org',
          name: 'Muse-Glimmer-1.5-30B',
          base_repo: 'org/Muse-Glimmer-1.5-30B',
          downloads: 203_000,
          likes: 120,
          gated: false,
          private: false,
          license: 'Apache-2.0',
          created_at: new Date(now - 3 * 86_400_000).toISOString(),
          last_modified: new Date(now - 3 * 86_400_000).toISOString(),
          parameters: '27.9B',
          context_length: 1_048_576,
          architecture: 'muse-glimmer'
        },
        {
          repo: 'unsloth/gemma-3-4b-it-GGUF',
          author: 'unsloth',
          name: 'gemma-3-4b-it',
          base_repo: 'google/gemma-3-4b-it',
          downloads: 200_000,
          likes: 220,
          gated: false,
          private: false,
          license: 'gemma',
          created_at: '2025-03-12T09:04:23.000Z',
          last_modified: '2025-08-14T19:57:28.000Z',
          parameters: '3.9B',
          context_length: 131_072,
          architecture: 'gemma3'
        }
      ];
      const ordered = sort === 'newest' ? [repos[1], repos[0], repos[2]] : repos;
      return route.fulfill({ json: { query: '', results: ordered } });
    }
    if (path === '/api/weights/search/files') {
      const repos = new URL(req.url()).searchParams.get('repos') ?? '';
      if (repos === 'ggml-org/Muse-Glimmer-1.5-30B-GGUF') {
        return route.fulfill({
          json: {
            repo: 'ggml-org/Muse-Glimmer-1.5-30B-GGUF',
            card: {
              summary: 'Official ggml-org quantization build.',
              architecture: 'muse-glimmer',
              parameters: '27.9B',
              context_length: 1_048_576,
              license: 'Apache-2.0',
              pipeline_tag: 'text-generation',
              created_at: new Date(now - 3 * 86_400_000).toISOString(),
              last_modified: new Date(now - 3 * 86_400_000).toISOString(),
              source_url: 'https://huggingface.co/org/Muse-Glimmer-1.5-30B'
            },
            variants: [
              {
                weight_id: 'muse-ggml-q4', repo: 'ggml-org/Muse-Glimmer-1.5-30B-GGUF',
                files: ['Muse-Glimmer-1.5-30B-Q4_K_M.gguf'],
                quantization: 'Q4_K_M', size_bytes: 19_220_000_000, download: { state: 'not_downloaded' }
              }
            ],
            auxiliary_files: []
          }
        });
      }
      return route.fulfill({
        json: {
          repo: 'unsloth/Muse-Glimmer-1.5-30B-GGUF',
          card: {
            summary: 'Instruction-tuned 30B model with long-context reasoning support.',
            architecture: 'muse-glimmer',
            parameters: '27.9B',
            context_length: 1_048_576,
            license: 'Apache-2.0',
            pipeline_tag: 'text-generation',
            created_at: new Date(now - 4 * 86_400_000).toISOString(),
            last_modified: new Date(now - 86_400_000).toISOString(),
            source_url: 'https://huggingface.co/org/Muse-Glimmer-1.5-30B'
          },
          variants: [
            {
              weight_id: 'muse-unsloth-nvfp4', repo: 'unsloth/Muse-Glimmer-1.5-30B-GGUF',
              files: ['Muse-Glimmer-1.5-30B-NVFP4.gguf'],
              quantization: 'NVFP4', size_bytes: 16_320_875_725, download: { state: 'not_downloaded' }
            },
            {
              weight_id: 'muse-unsloth-q8', repo: 'unsloth/Muse-Glimmer-1.5-30B-GGUF',
              files: ['Muse-Glimmer-1.5-30B-Q8_0.gguf'],
              quantization: 'Q8_0', size_bytes: 29_635_274_342, download: { state: 'not_downloaded' }
            }
          ],
          auxiliary_files: [
            {
              path: 'dflash/dflash-Muse-Glimmer-1.5-30B-Q8_0.gguf',
              role: 'draft',
              size_bytes: 2_963_527_434,
              files: ['dflash/dflash-Muse-Glimmer-1.5-30B-Q8_0.gguf']
            },
            {
              path: 'mmproj-Muse-Glimmer-1.5-30B-BF16.gguf',
              role: 'vision',
              size_bytes: 900_000_000,
              files: ['mmproj-Muse-Glimmer-1.5-30B-BF16.gguf']
            }
          ]
        }
      });
    }
    return route.fulfill({ json: {} });
  });
  return { loadCalls, getUnloadCalls: () => unloadCalls, settingsPatches };
}

test('Option A desktop Chat renders full-height rail, Markdown, thinking toggle, filter, and weights switcher', async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  const api = await mockApp(page);
  await page.goto('/chat/c1');

  await expect(page.getByRole('textbox', { name: 'Message' })).toBeFocused();
  await expect(page.locator('aside.rail .brand')).toHaveText('localchat');
  await expect(page).toHaveTitle('Chat - localchat');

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
  await expect(page).toHaveTitle('Weights - localchat');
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

test('Weights renders compact local strip, live repository table with publish ages, and inline accordion files', async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  await mockApp(page);
  await page.goto('/weights');

  await expect(page.getByRole('heading', { name: 'Weights', exact: true })).toBeVisible();
  const bars = page.getByRole('progressbar', { name: 'Download progress' });
  await expect(bars).toHaveCount(2);
  await expect(bars.nth(0)).toHaveAttribute('aria-valuenow', '64');
  await expect(bars.nth(1)).toHaveAttribute('aria-valuenow', '31');
  await expect(page.locator('.local-box .variant').nth(1)).toContainText('Queued #1');

  // Live Trending repositories load automatically on first visit with publish ages and scale.
  const rows = page.locator('.repo-card .repo-head');
  await expect(rows).toHaveCount(3);
  await expect(rows.nth(0)).toContainText('Muse-Glimmer-1.5-30B');
  await expect(rows.nth(0)).toContainText('unsloth');
  await expect(rows.nth(0)).toContainText('27.9B · 1M');
  await expect(rows.nth(0)).toContainText('4d ago');
  await expect(rows.nth(2)).toContainText('Mar 2025');

  // Clicking a repository expands its 2-column quantization grid in place with Model card and Other files.
  await rows.nth(0).click();
  await expect(rows.nth(0)).toHaveAttribute('aria-expanded', 'true');
  await expect(page.locator('.qgrid .variant')).toHaveCount(2);
  await expect(page.locator('.qgrid .variant').nth(0)).toContainText('NVFP4');
  await expect(page.locator('.qgrid .variant').nth(0)).toContainText('15.2 GB');
  await expect(page.locator('.qgrid .variant').nth(1)).toContainText('Q8_0');
  await expect(page.locator('.qgrid .variant').nth(1)).toContainText('27.6 GB');

  // Model card and Other files stay collapsed until toggled open.
  const cardToggle = page.getByRole('button', { name: /Model card/ });
  await expect(cardToggle).toHaveAttribute('aria-expanded', 'false');
  await cardToggle.click();
  await expect(page.getByText('Instruction-tuned 30B model with long-context reasoning support.')).toBeVisible();
  await cardToggle.click();

  const auxToggle = page.getByRole('button', { name: /Other files \(2\)/ });
  await expect(auxToggle).toHaveAttribute('aria-expanded', 'false');
  await auxToggle.click();
  await expect(page.locator('.aux-row')).toHaveCount(2);
  await expect(page.locator('.aux-row').nth(0)).toContainText('dflash/dflash-Muse-Glimmer-1.5-30B-Q8_0.gguf');
  await expect(page.locator('.aux-row').nth(0)).toContainText('Draft');
  await expect(page.locator('.aux-row').nth(0)).toContainText('2.8 GB');

  // Switching to Newest sort re-orders repositories by publish date cleanly.
  await page.getByRole('button', { name: 'Newest', exact: true }).click();
  await expect(rows.nth(0)).toContainText('ggml-org');
  await expect(rows.nth(0)).toContainText('3d ago');

  // Expanding ggml-org shows its own repository quantizations directly.
  await rows.nth(0).click();
  await expect(page.locator('.qgrid .variant')).toHaveCount(1);
  await expect(page.locator('.qgrid .variant').nth(0)).toContainText('Q4_K_M');

  const layout = await page.evaluate(() => {
    const localSizes = [...document.querySelectorAll('.local-box .variant .size')].map(el => el.getBoundingClientRect().right);
    return {
      nativeProgressCount: document.querySelectorAll('progress').length,
      localBoxBorder: getComputedStyle(document.querySelector('.local-box')!).borderTopWidth,
      alignedLocalSizes: localSizes.length >= 2 && Math.abs(localSizes[0] - localSizes[1]) < 1,
      overflowX: document.documentElement.scrollWidth > window.innerWidth
    };
  });
  expect(layout).toEqual({
    nativeProgressCount: 0,
    localBoxBorder: '0px',
    alignedLocalSizes: true,
    overflowX: false
  });

  // Narrow viewport stacks cleanly with zero horizontal overflow.
  await page.setViewportSize({ width: 390, height: 844 });
  const narrowOverflow = await page.evaluate(() => document.documentElement.scrollWidth > window.innerWidth);
  expect(narrowOverflow).toBe(false);
});

test('Settings renders multi-line system prompt, synced sliders, switches, and storage copy', async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await mockApp(page);
  await page.goto('/settings');
  await expect(page).toHaveTitle('Settings - localchat');

  const prompt = page.getByRole('textbox', { name: 'System prompt' });
  await expect(prompt).toHaveJSProperty('tagName', 'TEXTAREA');
  await expect(prompt).toHaveValue('Answer directly.\nUse verified SQLite settings.');

  const autoLoad = page.getByRole('switch', { name: 'Auto-load last weights' });
  await expect(autoLoad).toHaveAttribute('aria-checked', 'true');
  await autoLoad.click();
  await expect(autoLoad).toHaveAttribute('aria-checked', 'false');

  const enablePython = page.getByRole('switch', { name: 'Enable Python', exact: true });
  await expect(enablePython).toHaveAttribute('aria-checked', 'true');
  await enablePython.click();
  await expect(enablePython).toHaveAttribute('aria-checked', 'false');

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

test('Chat supports Python toggle, collapsible Python runs, and manual Python Run output', async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  await mockApp(page);
  const autoRecord = {
    code: 'print(round(20000 * (1 + 0.06 / 12) ** 72, 2))',
    status: 'completed',
    stdout: '28640.89\n',
    stderr: '',
    result: null,
    duration_ms: 4,
    truncated: false
  };
  await page.route('**/api/conversations/c1', route =>
    route.fulfill({
      json: {
        id: 'c1',
        title: 'Python sandbox check',
        updated_at: Date.now(),
        messages: [
          { role: 'user', content: 'Calculate compound interest and show a script.' },
          {
            role: 'assistant',
            content: [
              `<python_run>${JSON.stringify(autoRecord)}</python_run>`,
              'Total is **28640.89**.',
              '',
              '```python',
              'print(2 ** 10)',
              '```',
              '',
              '```sql',
              'SELECT 1;',
              '```'
            ].join('\n')
          }
        ]
      }
    })
  );
  await page.route('**/api/sandbox/run', route =>
    route.fulfill({
      json: {
        status: 'completed',
        stdout: '1024\n',
        stderr: '',
        result: null,
        duration_ms: 2,
        truncated: false
      }
    })
  );

  await page.goto('/chat/c1');

  // Python toggle starts active and persists when clicked.
  const pythonToggle = page.getByRole('button', { name: 'Python', exact: true });
  await expect(pythonToggle).toHaveAttribute('aria-pressed', 'true');
  await pythonToggle.click();
  await expect(pythonToggle).toHaveAttribute('aria-pressed', 'false');

  // Automatic <python_run> disclosure starts collapsed with concise preview and expands cleanly.
  const pythonDisclosure = page.getByRole('button', { name: /Python\s+28640\.89/ });
  await expect(pythonDisclosure).toHaveAttribute('aria-expanded', 'false');
  await pythonDisclosure.click();
  await expect(pythonDisclosure).toHaveAttribute('aria-expanded', 'true');
  await expect(page.locator('.auto-body pre.output-body')).toHaveText('28640.89');

  // Only the Python fence renders a Run button; clicking Run shows Output and Clear dismisses it.
  const runButtons = page.getByRole('button', { name: 'Run', exact: true });
  await expect(runButtons).toHaveCount(1);
  await runButtons.click();
  await expect(page.locator('.answer .code-output pre.output-body')).toHaveText('1024');
  await page.getByRole('button', { name: 'Clear', exact: true }).click();
  await expect(page.locator('.answer .code-output')).toHaveCount(0);

  // Narrow viewport wraps the composer bar into two rows with zero horizontal overflow.
  await page.setViewportSize({ width: 390, height: 844 });
  await expect(page.getByRole('banner')).toBeVisible();
  const narrowGeometry = await page.evaluate(() => {
    const think = document.querySelector('.composer-left button:first-child')!.getBoundingClientRect();
    const send = document.querySelector('.composer-right .send')!.getBoundingClientRect();
    const triggerLabel = document.querySelector('.weights-trigger span') as HTMLElement | null;
    return {
      wrappedTwoRows: send.top >= think.bottom - 1,
      overflowX: document.documentElement.scrollWidth > window.innerWidth,
      weightsLabelFits: triggerLabel ? triggerLabel.scrollWidth <= triggerLabel.clientWidth + 1 : true
    };
  });
  expect(narrowGeometry).toEqual({ wrappedTwoRows: true, overflowX: false, weightsLabelFits: true });
});

test('Weights Unload, Chat popover unload + quiet unloaded state, and Settings idle auto-unload work cleanly', async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  const api = await mockApp(page);

  // 1. Weights shows Active + Unload inline on desktop and narrow, and clicking Unload releases weights.
  await page.goto('/weights');
  const activeRow = page.locator('.local-box .variant').filter({ hasText: 'Qwen3 8B' }).filter({ hasText: 'Q4_K_M' });
  await expect(activeRow).toContainText('Active');
  const unloadBtn = activeRow.getByRole('button', { name: 'Unload', exact: true });
  await expect(unloadBtn).toBeVisible();

  await page.setViewportSize({ width: 390, height: 844 });
  await expect(unloadBtn).toBeVisible();
  expect(await page.evaluate(() => document.documentElement.scrollWidth > window.innerWidth)).toBe(false);

  await page.setViewportSize({ width: 1280, height: 800 });
  await unloadBtn.click();
  await expect.poll(() => api.getUnloadCalls()).toBe(1);
  await expect(activeRow.getByRole('button', { name: 'Use in chat', exact: true })).toBeVisible();
  await expect(activeRow.getByRole('button', { name: 'Delete', exact: true })).toBeVisible();

  // Load weights back for Chat switcher tests.
  await activeRow.getByRole('button', { name: 'Use in chat', exact: true }).click();
  await expect(activeRow.getByRole('button', { name: 'Unload', exact: true })).toBeVisible();

  // 2. Chat switcher disables Unload weights during an active stream and enables it when idle.
  await page.goto('/chat/c1');
  const releaseStream = Promise.withResolvers<void>();
  await page.route('**/api/conversations/c1/messages', async route => {
    await releaseStream.promise;
    await route.fulfill({ contentType: 'text/event-stream', body: 'data: {"type":"done"}\n\n' });
  });
  await page.getByRole('textbox', { name: 'Message' }).fill('Streaming guard check');
  await page.getByRole('button', { name: 'Send', exact: true }).click();
  await expect(page.getByRole('button', { name: /Stop/ })).toBeVisible();

  await page.getByRole('button', { name: 'Qwen3 8B · Q4_K_M' }).click();
  const menu = page.getByRole('menu', { name: 'Switch weights' });
  const popUnload = menu.getByRole('menuitem', { name: 'Unload weights' });
  await expect(popUnload).toBeDisabled();
  await page.getByRole('button', { name: /Stop/ }).click();
  releaseStream.resolve();
  await expect(page.getByRole('button', { name: 'Send', exact: true })).toBeVisible();
  await page.unroute('**/api/conversations/c1/messages');

  // 3. Unloading from empty Chat keeps canvas quiet (no alert, no Open Weights when downloaded weights exist).
  await page.getByRole('link', { name: 'Compare Q4_K_M and Q6_K memory' }).click();
  await expect(page.locator('.centered-stage')).toBeVisible();
  await page.getByRole('button', { name: 'Qwen3 8B · Q4_K_M' }).click();
  await expect(popUnload).toBeEnabled();
  await popUnload.click();
  await expect.poll(() => api.getUnloadCalls()).toBe(2);
  await expect(page.getByRole('button', { name: 'Select weights' })).toBeVisible();
  await expect(page.getByRole('alert')).toHaveCount(0);
  await expect(page.locator('.centered-stage')).toBeVisible();
  await expect(page.getByRole('link', { name: 'Open Weights' })).toHaveCount(0);
  await expect(page.getByRole('textbox', { name: 'Message' })).toBeFocused();

  await page.getByRole('button', { name: 'Select weights' }).click();
  await expect(menu.getByRole('menuitem', { name: 'Unload weights' })).toHaveCount(0);
  await page.keyboard.press('Escape');

  // 4. Settings renames Startup to Weights and saves Idle auto-unload without disturbing unsaved edits.
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto('/settings');
  await expect(page.getByRole('region', { name: 'Weights' })).toBeVisible();
  await expect(page.getByRole('heading', { name: 'Weights', exact: true })).toBeVisible();

  const idleGroup = page.getByRole('group', { name: 'Idle auto-unload' });
  await expect(idleGroup.getByRole('button', { name: 'Off', exact: true })).toHaveAttribute('aria-pressed', 'true');

  // Make an unsaved Generation edit first, then select 15m idle auto-unload.
  await page.getByRole('button', { name: 'Increase Temperature' }).click();
  await expect(page.getByRole('status', { name: 'Temperature' })).toHaveText('0.80');
  await expect(page.getByText('Unsaved', { exact: true })).toBeVisible();

  await idleGroup.getByRole('button', { name: '15m', exact: true }).click();
  await expect(idleGroup.getByRole('button', { name: '15m', exact: true })).toHaveAttribute('aria-pressed', 'true');
  await expect(idleGroup.getByRole('button', { name: 'Off', exact: true })).toHaveAttribute('aria-pressed', 'false');
  await expect(page.getByRole('status', { name: 'Temperature' })).toHaveText('0.80');
  await expect(page.getByText('Unsaved', { exact: true })).toBeVisible();
  expect(api.settingsPatches.at(-1)).toEqual({ idle_unload_minutes: 15 });

  await idleGroup.getByRole('button', { name: 'Off', exact: true }).click();
  await expect(idleGroup.getByRole('button', { name: 'Off', exact: true })).toHaveAttribute('aria-pressed', 'true');
  expect(api.settingsPatches.at(-1)).toEqual({ idle_unload_minutes: null });
  expect(await page.evaluate(() => document.documentElement.scrollWidth > window.innerWidth)).toBe(false);

  // 5. Empty Chat with zero downloaded weights shows Open Weights cleanly with zero alert.
  await page.route('**/api/weights', route => route.fulfill({ json: { weights: [] } }));
  await page.goto('/chat/c2');
  await expect(page.getByRole('link', { name: 'Open Weights' })).toBeVisible();
  await expect(page.getByRole('alert')).toHaveCount(0);
});
