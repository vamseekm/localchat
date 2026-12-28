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
      { id: 1, role: 'user', content: 'Short prompt check?' },
      {
        id: 2,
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
    context_length: 8192,
    max_output_tokens: 4096 as number | null,
    kv_cache_quant: 'f16' as 'f16' | 'q8_0' | 'q4_0',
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
  const hostMemory = {
    kind: 'unified',
    total_ram_bytes: 36 * 1024 ** 3,
    gpu_memory_bytes: 27 * 1024 ** 3,
    usable_bytes: 27 * 1024 ** 3
  };
  const makeWeights = () => [
    {
      id: 'qwen3-14b', name: 'Qwen3 14B', parameters: '14.8B', license: 'Apache-2.0',
      variants: [
        {
          id: 'qwen3-14b:q4', quantization: 'Q4_K_M', size_bytes: 9_663_676_416,
          repo: 'unsloth/Qwen3-14B-GGUF', files: ['qwen3-14b-q4.gguf'], active: activeId === 'qwen3-14b:q4',
          download: { state: 'downloading', downloaded_bytes: 6_184_752_906, total_bytes: 9_663_676_416, bytes_per_sec: 65_431_142 },
          fit: {
            level: 'fits',
            weights_bytes: 9_663_676_416,
            kv_overhead_bytes: 2_362_232_012,
            estimated_bytes: 12_025_908_428,
            budget_bytes: hostMemory.usable_bytes
          }
        },
        {
          id: 'qwen3-14b:q8', quantization: 'Q8_0', size_bytes: 26_414_049_689,
          repo: 'unsloth/Qwen3-14B-GGUF', files: ['qwen3-14b-q8.gguf'], active: activeId === 'qwen3-14b:q8',
          download: { state: 'downloaded', size_bytes: 26_414_049_689 },
          fit: {
            level: 'too_large',
            weights_bytes: 26_414_049_689,
            kv_overhead_bytes: 3_650_722_201,
            estimated_bytes: 30_064_771_890,
            budget_bytes: hostMemory.usable_bytes
          }
        }
      ]
    },
    {
      id: 'qwen3-8b', name: 'Qwen3 8B', parameters: '8.2B', license: 'Apache-2.0',
      variants: [
        {
          id: 'qwen3-8b:q4', quantization: 'Q4_K_M', size_bytes: 5_368_709_120,
          repo: 'unsloth/Qwen3-8B-GGUF', files: ['qwen3-8b-q4.gguf'], active: activeId === 'qwen3-8b:q4',
          download: { state: 'downloaded', size_bytes: 5_368_709_120 },
          fit: {
            level: 'fits',
            weights_bytes: 5_368_709_120,
            kv_overhead_bytes: 1_825_361_100,
            estimated_bytes: 7_194_070_220,
            budget_bytes: hostMemory.usable_bytes
          }
        },
        {
          id: 'qwen3-8b:q6', quantization: 'Q6_K', size_bytes: 7_194_070_220,
          repo: 'unsloth/Qwen3-8B-GGUF', files: ['qwen3-8b-q6.gguf'], active: activeId === 'qwen3-8b:q6',
          download: { state: 'paused', downloaded_bytes: 2_230_161_768, total_bytes: 7_194_070_220 },
          fit: {
            level: 'tight',
            weights_bytes: 23_085_449_216,
            kv_overhead_bytes: 3_543_348_019,
            estimated_bytes: 26_628_797_235,
            budget_bytes: hostMemory.usable_bytes
          }
        },
        {
          id: 'qwen3-8b:q8', quantization: 'Q8_0', size_bytes: 8_700_000_000,
          repo: 'unsloth/Qwen3-8B-GGUF', files: ['qwen3-8b-q8.gguf'], active: activeId === 'qwen3-8b:q8',
          download: { state: 'queued', position: 1, downloaded_bytes: 0, total_bytes: 8_700_000_000 },
          fit: {
            level: 'fits',
            weights_bytes: 8_700_000_000,
            kv_overhead_bytes: 1_900_000_000,
            estimated_bytes: 10_600_000_000,
            budget_bytes: hostMemory.usable_bytes
          }
        }
      ]
    }
  ];

  const highlightSpans = (text: string, query: string) => {
    const idx = text.toLowerCase().indexOf(query.toLowerCase());
    if (idx === -1) return [{ text }];
    const out: { text: string; matched?: boolean }[] = [];
    if (idx > 0) out.push({ text: text.slice(0, idx) });
    out.push({ text: text.slice(idx, idx + query.length), matched: true });
    if (idx + query.length < text.length) out.push({ text: text.slice(idx + query.length) });
    return out;
  };

  await page.route('**/api/**', async route => {
    const req = route.request();
    const url = new URL(req.url());
    const path = url.pathname;
    if (path === '/api/conversations') return route.fulfill({ json: conversations });
    if (path === '/api/conversations/search') {
      const q = (url.searchParams.get('q') ?? '').trim();
      const lower = q.toLowerCase();
      const results = [];
      for (const conv of conversations) {
        if (conv.title.toLowerCase().includes(lower)) {
          results.push({
            conversation: { ...conv, message_count: conv.id === 'c1' ? detail.messages.length : 0 },
            match_kind: 'title',
            matched_message_id: null,
            title_spans: highlightSpans(conv.title, q),
            snippet: []
          });
        } else if (conv.id === 'c1') {
          const hitMsg = detail.messages.find(msg => msg.content.toLowerCase().includes(lower));
          if (hitMsg) {
            const plain = hitMsg.content.replace(/<think>[\s\S]*?<\/think>/g, '').replace(/\s+/g, ' ').trim();
            results.push({
              conversation: { ...conv, message_count: detail.messages.length },
              match_kind: 'message',
              matched_message_id: hitMsg.id,
              title_spans: [{ text: conv.title }],
              snippet: highlightSpans(plain, q)
            });
          }
        }
      }
      return route.fulfill({ json: { query: q, results, truncated: false } });
    }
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
      return route.fulfill({ json: { status: 'ready', weights_name: weightsName, max_context_length: 32768 } });
    }
    if (path === '/api/weights') return route.fulfill({ json: { host_memory: hostMemory, weights: makeWeights() } });
    if (path === '/api/weights/unload' && req.method() === 'POST') {
      unloadCalls += 1;
      activeId = '';
      settings = { ...settings, active_weight_id: null };
      return route.fulfill({ json: { host_memory: hostMemory, weights: makeWeights() } });
    }
    if (path.startsWith('/api/weights/') && path.endsWith('/load') && req.method() === 'POST') {
      activeId = decodeURIComponent(path.slice('/api/weights/'.length, -'/load'.length));
      settings = { ...settings, active_weight_id: activeId };
      loadCalls.push(activeId);
      return route.fulfill({ json: { host_memory: hostMemory, weights: makeWeights() } });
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
                quantization: 'Q4_K_M', size_bytes: 19_220_000_000, download: { state: 'not_downloaded' },
                fit: {
                  level: 'tight',
                  weights_bytes: 19_220_000_000,
                  kv_overhead_bytes: 5_900_000_000,
                  estimated_bytes: 25_120_000_000,
                  budget_bytes: hostMemory.usable_bytes
                }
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
              quantization: 'NVFP4', size_bytes: 16_320_875_725, download: { state: 'not_downloaded' },
              fit: {
                level: 'fits',
                weights_bytes: 16_320_875_725,
                kv_overhead_bytes: 3_221_225_472,
                estimated_bytes: 19_542_101_197,
                budget_bytes: hostMemory.usable_bytes
              }
            },
            {
              weight_id: 'muse-unsloth-q8', repo: 'unsloth/Muse-Glimmer-1.5-30B-GGUF',
              files: ['Muse-Glimmer-1.5-30B-Q8_0.gguf'],
              quantization: 'Q8_0', size_bytes: 29_635_274_342, download: { state: 'not_downloaded' },
              fit: {
                level: 'too_large',
                weights_bytes: 29_635_274_342,
                kv_overhead_bytes: 3_758_096_384,
                estimated_bytes: 33_393_370_726,
                budget_bytes: hostMemory.usable_bytes
              }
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
  await expect(page.locator('.weights-head .host-mem')).toHaveText('27.0 GB usable · 36 GB unified');
  const bars = page.getByRole('progressbar', { name: 'Download progress' });
  await expect(bars).toHaveCount(2);
  await expect(bars.nth(0)).toHaveAttribute('aria-valuenow', '64');
  await expect(bars.nth(1)).toHaveAttribute('aria-valuenow', '31');
  await expect(page.locator('.local-box .variant').nth(1)).toContainText('Queued #1');

  // Local rows show Fits, Tight, and Too large; Too large demotes Use in chat without disabling it.
  const tooLargeRow = page.locator('.local-box .variant').filter({ hasText: 'Qwen3 14B' }).filter({ hasText: 'Q8_0' });
  await expect(tooLargeRow).toContainText('Too large (~28.0 GB)');
  const demotedLoad = tooLargeRow.getByRole('button', { name: 'Use in chat', exact: true });
  await expect(demotedLoad).toBeEnabled();
  await expect(demotedLoad).not.toHaveClass(/\bprimary\b/);

  // Live Trending repositories load automatically on first visit with publish ages and scale.
  const rows = page.locator('.repo-card .repo-head');
  await expect(rows).toHaveCount(3);
  await expect(rows.nth(0)).toContainText('Muse-Glimmer-1.5-30B');
  await expect(rows.nth(0)).toContainText('unsloth');
  await expect(rows.nth(0)).toContainText('27.9B · 1M');
  await expect(rows.nth(0)).toContainText('4d ago');
  await expect(rows.nth(2)).toContainText('Mar 2025');

  // Clicking a repository expands its Include Vision bar and 2-column quantization grid in place.
  await rows.nth(0).click();
  await expect(rows.nth(0)).toHaveAttribute('aria-expanded', 'true');
  const includeVisionBox = page.getByRole('checkbox', { name: 'Include Vision' });
  await expect(includeVisionBox).toBeChecked();
  await expect(page.locator('.qgrid .variant')).toHaveCount(2);
  await expect(page.locator('.qgrid .variant').nth(0)).toContainText('NVFP4');
  await expect(page.locator('.qgrid .variant').nth(0)).toContainText('15.2 GB');
  await expect(page.locator('.qgrid .variant').nth(0)).toContainText('Fits');
  await expect(page.locator('.qgrid .variant').nth(0).locator('.fit')).toHaveAttribute(
    'title',
    /15\.2 GB weights \+ 858 MB Vision \+ .* KV & runtime = 19\.1 GB of 27\.0 GB usable/
  );
  // Unchecking Include Vision returns quantization fit back to weights-only.
  await includeVisionBox.uncheck();
  await expect(page.locator('.qgrid .variant').nth(0).locator('.fit')).toHaveAttribute(
    'title',
    '15.2 GB weights + 3.0 GB KV & runtime = 18.2 GB of 27.0 GB usable'
  );
  await includeVisionBox.check();
  await expect(page.locator('.qgrid .variant').nth(1)).toContainText('Q8_0');
  await expect(page.locator('.qgrid .variant').nth(1)).toContainText('27.6 GB');
  await expect(page.locator('.qgrid .variant').nth(1)).toContainText('Too large (~32.0 GB)');
  await expect(page.locator('.qgrid .variant').nth(1).getByRole('button', { name: 'Download', exact: true })).toBeEnabled();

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
  await expect(page.locator('.qgrid .variant').nth(0)).toContainText('Tight (~23.4 GB)');

  const layout = await page.evaluate(() => {
    const localSizes = [...document.querySelectorAll('.local-box .variant .size')].map(el => el.getBoundingClientRect().right);
    const localFitDots = [...document.querySelectorAll('.local-box .variant .fit i')].map(el => el.getBoundingClientRect().left);
    return {
      nativeProgressCount: document.querySelectorAll('progress').length,
      localBoxBorder: getComputedStyle(document.querySelector('.local-box')!).borderTopWidth,
      alignedLocalSizes: localSizes.length >= 2 && Math.abs(localSizes[0] - localSizes[1]) < 1,
      alignedFitDots: localFitDots.length >= 2 && localFitDots.every(x => Math.abs(x - localFitDots[0]) < 1),
      overflowX: document.documentElement.scrollWidth > window.innerWidth
    };
  });
  expect(layout).toEqual({
    nativeProgressCount: 0,
    localBoxBorder: '0px',
    alignedLocalSizes: true,
    alignedFitDots: true,
    overflowX: false
  });

  // Narrow viewport stacks cleanly with zero horizontal overflow.
  await page.setViewportSize({ width: 390, height: 844 });
  const narrowOverflow = await page.evaluate(() => document.documentElement.scrollWidth > window.innerWidth);
  expect(narrowOverflow).toBe(false);

  // Graceful omission when backend omits host_memory and variant fit metadata.
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.route('**/api/weights', route =>
    route.fulfill({
      json: {
        weights: [
          {
            id: 'qwen3-8b',
            name: 'Qwen3 8B',
            parameters: '8.2B',
            license: 'Apache-2.0',
            variants: [
              {
                id: 'qwen3-8b:q4',
                quantization: 'Q4_K_M',
                size_bytes: 5_368_709_120,
                repo: 'unsloth/Qwen3-8B-GGUF',
                files: ['qwen3-8b-q4.gguf'],
                active: false,
                download: { state: 'downloaded', size_bytes: 5_368_709_120 }
              }
            ]
          }
        ]
      }
    })
  );
  await page.reload();
  await expect(page.locator('.weights-head .host-mem')).toHaveCount(0);
  await expect(page.locator('.local-box .variant .fit')).toHaveCount(0);
  await expect(page.locator('.local-box .variant').getByRole('button', { name: 'Use in chat', exact: true })).toHaveClass(/\bprimary\b/);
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

  // Python toggle starts active inside the Tools popover and persists when clicked.
  await page.getByRole('button', { name: 'Tools', exact: true }).click();
  const pythonToggle = page
    .getByRole('menu', { name: 'Tools' })
    .getByRole('menuitemcheckbox', { name: 'Python' });
  await expect(pythonToggle).toHaveAttribute('aria-checked', 'true');
  await pythonToggle.click();
  await expect(pythonToggle).toHaveAttribute('aria-checked', 'false');
  await page.keyboard.press('Escape');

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

test('Settings prompt presets CRUD and Chat prompt selector work across desktop and narrow views', async ({ page }) => {
  type Preset = { id: string; name: string; prompt: string; created_at: number; updated_at: number };
  type ChatDoc = {
    id: string;
    title: string;
    updated_at: number;
    prompt_preset_id: string | null;
    system_prompt: string | null;
    messages: { id: number; role: 'user' | 'assistant'; content: string }[];
  };

  let nextPresetNum = 1;
  let presets: Preset[] = [
    {
      id: 'p-review',
      name: 'Code reviewer',
      prompt: 'Review diffs for bugs, race conditions, and edge cases first.',
      created_at: 1000,
      updated_at: 1000
    }
  ];
  const chats: Record<string, ChatDoc> = {
    c1: {
      id: 'c1',
      title: 'SQLite WAL checkpoint tuning',
      updated_at: Date.now(),
      prompt_preset_id: null,
      system_prompt: null,
      messages: [
        { id: 1, role: 'user', content: 'Check WAL settings' },
        { id: 2, role: 'assistant', content: 'Use PASSIVE checkpoints.' }
      ]
    }
  };
  const createBodies: Record<string, unknown>[] = [];
  const patchBodies: Record<string, unknown>[] = [];
  let settings = {
    active_conversation_id: 'c1' as string | null,
    active_weight_id: 'qwen3-8b:q4',
    auto_load_last_weights: true,
    idle_unload_minutes: null,
    enable_thinking: true,
    enable_web_search: true,
    enable_python: true,
    temperature: 0.7,
    top_p: 0.9,
    system_prompt: 'Global default.' as string | null,
    storage_path: '/tmp/localchat.db'
  };

  await page.route('**/api/**', async route => {
    const req = route.request();
    const url = new URL(req.url());
    const path = url.pathname;
    if (path === '/api/prompt-presets' && req.method() === 'GET') {
      return route.fulfill({ json: presets });
    }
    if (path === '/api/prompt-presets' && req.method() === 'POST') {
      const body = req.postDataJSON();
      if (presets.some(p => p.name.toLowerCase() === body.name.trim().toLowerCase())) {
        return route.fulfill({ status: 409, body: `prompt preset \`${body.name.trim()}\` already exists` });
      }
      const created: Preset = {
        id: `p-${nextPresetNum++}`,
        name: body.name.trim(),
        prompt: body.prompt.trim(),
        created_at: 2000 + nextPresetNum,
        updated_at: 2000 + nextPresetNum
      };
      presets = [...presets, created];
      return route.fulfill({ status: 201, json: created });
    }
    if (path.startsWith('/api/prompt-presets/') && req.method() === 'PATCH') {
      const targetId = decodeURIComponent(path.slice('/api/prompt-presets/'.length));
      const body = req.postDataJSON();
      const idx = presets.findIndex(p => p.id === targetId);
      if (idx === -1) return route.fulfill({ status: 404, body: 'not found' });
      const updated = {
        ...presets[idx],
        name: body.name?.trim() ?? presets[idx].name,
        prompt: body.prompt?.trim() ?? presets[idx].prompt,
        updated_at: Date.now()
      };
      presets = presets.map(p => (p.id === targetId ? updated : p));
      return route.fulfill({ json: updated });
    }
    if (path.startsWith('/api/prompt-presets/') && req.method() === 'DELETE') {
      const targetId = decodeURIComponent(path.slice('/api/prompt-presets/'.length));
      presets = presets.filter(p => p.id !== targetId);
      return route.fulfill({ status: 204, body: '' });
    }
    if (path === '/api/conversations' && req.method() === 'GET') {
      return route.fulfill({
        json: Object.values(chats).map(c => ({ id: c.id, title: c.title, updated_at: c.updated_at }))
      });
    }
    if (path === '/api/conversations' && req.method() === 'POST') {
      const body = req.postDataJSON() ?? {};
      createBodies.push(body);
      const created: ChatDoc = {
        id: `new-${createBodies.length}`,
        title: 'New chat',
        updated_at: Date.now(),
        prompt_preset_id: body.prompt_preset_id ?? null,
        system_prompt: body.system_prompt ?? null,
        messages: []
      };
      chats[created.id] = created;
      return route.fulfill({ status: 201, json: created });
    }
    if (path.startsWith('/api/conversations/') && path.endsWith('/messages')) {
      const chatId = decodeURIComponent(path.slice('/api/conversations/'.length, -'/messages'.length));
      const content = req.postDataJSON().content;
      chats[chatId].messages.push(
        { id: 10, role: 'user', content },
        { id: 11, role: 'assistant', content: 'Acknowledged.' }
      );
      return route.fulfill({
        contentType: 'text/event-stream',
        body: 'data: {"type":"token","data":"Acknowledged."}\n\ndata: {"type":"done"}\n\n'
      });
    }
    if (path.startsWith('/api/conversations/')) {
      const chatId = decodeURIComponent(path.slice('/api/conversations/'.length));
      const chat = chats[chatId];
      if (!chat) return route.fulfill({ status: 404, body: 'not found' });
      if (req.method() === 'PATCH') {
        const body = req.postDataJSON();
        patchBodies.push(body);
        if ('prompt_preset_id' in body || 'system_prompt' in body) {
          chat.prompt_preset_id = body.prompt_preset_id ?? null;
          chat.system_prompt = body.prompt_preset_id ? null : (body.system_prompt ?? null);
        }
        if (body.title) chat.title = body.title;
      }
      return route.fulfill({ json: chat });
    }
    if (path === '/api/settings/selection-tickets') return route.fulfill({ json: 1 });
    if (path === '/api/settings') {
      if (req.method() === 'PATCH') settings = { ...settings, ...req.postDataJSON() };
      return route.fulfill({ json: settings });
    }
    if (path === '/api/weights/status') {
      return route.fulfill({ json: { status: 'ready', weights_name: 'Qwen3 8B · Q4_K_M' } });
    }
    if (path === '/api/weights') return route.fulfill({ json: { weights: [] } });
    return route.fulfill({ json: {} });
  });

  // 1. Settings Prompt presets CRUD stays independent of unsaved Generation edits (desktop + narrow).
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.goto('/settings');
  const presetsCard = page.getByRole('region', { name: 'Prompt presets' });
  await expect(presetsCard).toBeVisible();
  await expect(presetsCard.getByRole('button', { name: /Code reviewer/ })).toBeVisible();

  // Dirty Generation Temperature first to confirm preset CRUD does not disturb it.
  await page.getByRole('button', { name: 'Increase Temperature' }).click();
  await expect(page.getByText('Unsaved', { exact: true })).toBeVisible();

  // Create a duplicate name -> inline alert, then fix and save.
  await presetsCard.getByRole('button', { name: '+ New preset' }).click();
  await presetsCard.getByRole('textbox', { name: 'Name' }).fill('Code reviewer');
  await presetsCard.getByRole('textbox', { name: 'Prompt' }).fill('Duplicate test');
  await presetsCard.getByRole('button', { name: 'Save', exact: true }).click();
  await expect(presetsCard.getByRole('alert')).toContainText('already exists');

  await presetsCard.getByRole('textbox', { name: 'Name' }).fill('Plain writer');
  await presetsCard.getByRole('textbox', { name: 'Prompt' }).fill('Write in short, clear sentences.');
  await presetsCard.getByRole('button', { name: 'Save', exact: true }).click();
  await expect(presetsCard.getByRole('button', { name: /Plain writer/ })).toBeVisible();

  // Edit existing preset inline and verify narrow layout (390px) has zero horizontal overflow.
  await page.setViewportSize({ width: 390, height: 844 });
  await presetsCard.getByRole('button', { name: /Plain writer/ }).click();
  await presetsCard.getByRole('textbox', { name: 'Prompt' }).fill('Use plain English with zero jargon.');
  expect(await page.evaluate(() => document.documentElement.scrollWidth > window.innerWidth)).toBe(false);
  await presetsCard.getByRole('button', { name: 'Save', exact: true }).click();
  await expect(presetsCard.getByRole('button', { name: /Use plain English/ })).toBeVisible();

  // Unsaved Generation Temperature edit is still untouched.
  await expect(page.getByRole('status', { name: 'Temperature' })).toHaveText('0.80');
  await expect(page.getByText('Unsaved', { exact: true })).toBeVisible();
  expect(await page.evaluate(() => document.documentElement.scrollWidth > window.innerWidth)).toBe(false);

  // 2. Chat prompt selector switches Default -> Preset -> Custom -> Default and persists across reload.
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.goto('/chat/c1');
  const promptBtn = page.locator('.prompt-trigger');
  await expect(promptBtn).toHaveText('Prompt');
  await expect(promptBtn.locator('i.live')).toHaveCount(0);

  await promptBtn.click();
  const promptMenu = page.getByRole('menu', { name: 'Conversation prompt' });
  await expect(promptMenu).toBeVisible();
  await expect(promptMenu.getByRole('link', { name: 'Manage presets' })).toHaveAttribute('href', '/settings#presets');
  const clearance = await page.evaluate(() => {
    const pop = document.querySelector('.prompt-popover')!.getBoundingClientRect();
    const box = document.querySelector('.composer')!.getBoundingClientRect();
    return pop.bottom <= box.top;
  });
  expect(clearance).toBe(true);

  await promptMenu.getByRole('menuitem', { name: 'Code reviewer' }).click();
  await expect(promptBtn).toHaveText('Code reviewer');
  await expect(promptBtn.locator('i.live')).toHaveCount(1);
  expect(patchBodies.at(-1)).toEqual({ prompt_preset_id: 'p-review' });

  await page.reload();
  await expect(page.locator('.prompt-trigger')).toHaveText('Code reviewer');

  // Switch to Custom prompt inside popover and persist across reload.
  await page.locator('.prompt-trigger').click();
  await page.getByRole('menuitem', { name: 'Custom...' }).click();
  await page.getByRole('textbox', { name: 'Custom system prompt' }).fill('Respond in 3 bullets max.');
  await page.locator('.custom-prompt-editor').getByRole('button', { name: 'Save', exact: true }).click();
  await expect(page.locator('.prompt-trigger')).toHaveText('Custom');
  expect(patchBodies.at(-1)).toEqual({ system_prompt: 'Respond in 3 bullets max.' });

  await page.reload();
  await expect(page.locator('.prompt-trigger')).toHaveText('Custom');

  // Clear back to Default.
  await page.locator('.prompt-trigger').click();
  await page.getByRole('menuitem', { name: 'Default' }).click();
  await expect(page.locator('.prompt-trigger')).toHaveText('Prompt');
  expect(patchBodies.at(-1)).toEqual({ prompt_preset_id: null, system_prompt: null });

  // Narrow viewport keeps composer and popover inside 390px with zero overflow.
  await page.setViewportSize({ width: 390, height: 844 });
  await page.locator('.prompt-trigger').click();
  await expect(page.getByRole('menu', { name: 'Conversation prompt' })).toBeVisible();
  expect(await page.evaluate(() => document.documentElement.scrollWidth > window.innerWidth)).toBe(false);
  await page.keyboard.press('Escape');
  await expect(page.getByRole('textbox', { name: 'Message' })).toBeFocused();

  // 3. Unsaved empty /chat carries pending preset selection into POST /api/conversations on first Send.
  await page.setViewportSize({ width: 1280, height: 800 });
  for (const key of Object.keys(chats)) delete chats[key];
  settings.active_conversation_id = null;
  await page.goto('/chat');
  await expect(page.locator('.prompt-trigger')).toHaveText('Prompt');
  await page.locator('.prompt-trigger').click();
  await page.getByRole('menuitem', { name: 'Plain writer' }).click();
  await expect(page.locator('.prompt-trigger')).toHaveText('Plain writer');
  await page.getByRole('textbox', { name: 'Message' }).fill('Hello preset world');
  await page.getByRole('button', { name: 'Send', exact: true }).click();
  await expect(page.getByText('Acknowledged.')).toBeVisible();
  expect(createBodies.at(-1)).toEqual({ prompt_preset_id: 'p-1' });
  await expect(page.locator('.prompt-trigger')).toHaveText('Plain writer');

  // Delete preset on Settings and confirm it disappears.
  await page.goto('/settings');
  await presetsCard.getByRole('button', { name: /Plain writer/ }).click();
  await presetsCard.getByRole('button', { name: 'Delete', exact: true }).click();
  await expect(presetsCard.getByRole('button', { name: /Plain writer/ })).toHaveCount(0);
});

test('Option 1 local GGUF linking bar, Unlink vs Delete, Missing state, and narrow layout work cleanly', async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  const hostMemory = {
    kind: 'unified',
    total_ram_bytes: 36 * 1024 ** 3,
    gpu_memory_bytes: 27 * 1024 ** 3,
    usable_bytes: 27 * 1024 ** 3
  };
  let localItems: Array<{
    id: string;
    name: string;
    quantization: string;
    files: string[];
    size_bytes: number;
    local_path: string;
    missing?: boolean;
  }> = [
    {
      id: 'local--split-1',
      name: 'Qwen4 35B A3B',
      quantization: 'Q4_K',
      files: [
        'Qwen4-35B-A3B-Q4_K-00001-of-00003.gguf',
        'Qwen4-35B-A3B-Q4_K-00002-of-00003.gguf',
        'Qwen4-35B-A3B-Q4_K-00003-of-00003.gguf'
      ],
      size_bytes: 21_474_836_480,
      local_path: '/Volumes/SSD/models/Qwen4-35B-A3B-Q4_K-00001-of-00003.gguf'
    },
    {
      id: 'local--missing-1',
      name: 'Llama 3.1 8B',
      quantization: 'Q6_K',
      files: ['Llama-3.1-8B-Q6_K.gguf'],
      size_bytes: 6_979_321_856,
      local_path: '/Volumes/USB/Llama-3.1-8B-Q6_K.gguf',
      missing: true
    }
  ];
  const deletedIds: string[] = [];

  const makePayload = () => ({
    host_memory: hostMemory,
    weights: [
      {
        id: 'qwen3-8b',
        name: 'Qwen3 8B',
        parameters: '8.2B',
        license: 'Apache-2.0',
        variants: [
          {
            id: 'qwen3-8b:q4',
            quantization: 'Q4_K_M',
            repo: 'unsloth/Qwen3-8B-GGUF',
            files: ['qwen3-8b-q4.gguf'],
            size_bytes: 5_368_709_120,
            active: false,
            source: 'hub',
            local_path: null,
            download: { state: 'downloaded', size_bytes: 5_368_709_120 },
            fit: {
              level: 'fits',
              weights_bytes: 5_368_709_120,
              kv_overhead_bytes: 1_825_361_100,
              estimated_bytes: 7_194_070_220,
              budget_bytes: hostMemory.usable_bytes
            }
          }
        ]
      },
      ...localItems.map(item => ({
        id: `model--${item.id}`,
        name: item.name,
        parameters: '',
        license: '',
        variants: [
          {
            id: item.id,
            quantization: item.quantization,
            repo: '',
            files: item.files,
            size_bytes: item.size_bytes,
            active: false,
            source: 'local',
            local_path: item.local_path,
            download: item.missing
              ? { state: 'missing' }
              : { state: 'downloaded', size_bytes: item.size_bytes },
            fit: item.missing
              ? null
              : {
                  level: 'fits',
                  weights_bytes: item.size_bytes,
                  kv_overhead_bytes: 2_147_483_648,
                  estimated_bytes: item.size_bytes + 2_147_483_648,
                  budget_bytes: hostMemory.usable_bytes
                }
          }
        ]
      }))
    ]
  });

  await page.route('**/api/**', async route => {
    const req = route.request();
    const path = new URL(req.url()).pathname;
    if (path === '/api/weights') return route.fulfill({ json: makePayload() });
    if (path === '/api/weights/local' && req.method() === 'POST') {
      const body = req.postDataJSON() as { path: string };
      if (body.path.includes('bad.gguf')) {
        return route.fulfill({ status: 400, body: 'File is not a valid GGUF checkpoint.' });
      }
      localItems = [
        ...localItems,
        {
          id: 'local--linked-new',
          name: 'Gemma 3 12B',
          quantization: 'Q4_K_M',
          files: ['Gemma-3-12B-Q4_K_M.gguf'],
          size_bytes: 7_516_192_768,
          local_path: body.path
        }
      ];
      return route.fulfill({ status: 201, json: makePayload() });
    }
    if (path.startsWith('/api/weights/') && req.method() === 'DELETE') {
      const id = decodeURIComponent(path.slice('/api/weights/'.length));
      deletedIds.push(id);
      localItems = localItems.filter(item => item.id !== id);
      return route.fulfill({ json: makePayload() });
    }
    if (path === '/api/weights/search') return route.fulfill({ json: { query: '', results: [] } });
    if (path === '/api/settings') {
      return route.fulfill({
        json: {
          active_conversation_id: null,
          active_weight_id: 'local--missing-1',
          auto_load_last_weights: true,
          idle_unload_minutes: null,
          enable_thinking: true,
          enable_web_search: true,
          enable_python: true,
          temperature: 0.7,
          top_p: 0.9,
          system_prompt: null,
          storage_path: '/tmp/localchat.db'
        }
      });
    }
    if (path === '/api/prompt-presets') return route.fulfill({ json: [] });
    return route.fulfill({ json: {} });
  });

  await page.goto('/weights');

  // 1. Header toggle starts collapsed; rows show Local / N shards · Local, Unlink vs Delete, and Missing state.
  const toggle = page.getByRole('button', { name: '+ Link local file', exact: true });
  await expect(toggle).toHaveAttribute('aria-expanded', 'false');

  const hubRow = page.locator('.local-box .variant').filter({ hasText: 'Qwen3 8B' });
  await expect(hubRow.getByRole('button', { name: 'Delete', exact: true })).toBeVisible();

  const splitRow = page.locator('.local-box .variant').filter({ hasText: 'Qwen4 35B A3B' });
  await expect(splitRow.locator('.meta')).toHaveText('Q4_K · 3 shards · Local');
  await expect(splitRow.locator('.meta')).toHaveAttribute(
    'title',
    '/Volumes/SSD/models/Qwen4-35B-A3B-Q4_K-00001-of-00003.gguf'
  );
  await expect(splitRow.getByRole('button', { name: 'Unlink', exact: true })).toBeVisible();
  await expect(splitRow.getByRole('button', { name: 'Delete', exact: true })).toHaveCount(0);

  const missingRow = page.locator('.local-box .variant').filter({ hasText: 'Llama 3.1 8B' });
  await expect(missingRow).toHaveClass(/\bmissing\b/);
  await expect(missingRow).toContainText('Missing');
  await expect(missingRow.getByRole('button', { name: 'Unlink', exact: true })).toBeVisible();
  await expect(missingRow.getByRole('button', { name: 'Use in chat', exact: true })).toHaveCount(0);

  // 2. Toggle opens inline recessed bar, focuses input, Escape closes and returns focus to toggle.
  await toggle.click();
  await expect(toggle).toHaveAttribute('aria-expanded', 'true');
  const pathInput = page.getByRole('textbox', { name: 'Local GGUF file path' });
  await expect(pathInput).toBeFocused();
  await pathInput.press('Escape');
  await expect(pathInput).toHaveCount(0);
  await expect(toggle).toHaveAttribute('aria-expanded', 'false');
  await expect(toggle).toBeFocused();

  // 3. Error keeps bar open with inline alert and draft intact; valid path links via Enter and closes bar.
  await toggle.click();
  await pathInput.fill('/Volumes/SSD/bad.gguf');
  await pathInput.press('Enter');
  await expect(page.locator('.link-bar [role="alert"]')).toContainText('not a valid GGUF');
  await expect(pathInput).toHaveValue('/Volumes/SSD/bad.gguf');
  await expect(page.locator('[role="alert"]')).toHaveCount(1);

  await pathInput.fill('/Volumes/SSD/Gemma-3-12B-Q4_K_M.gguf');
  await pathInput.press('Enter');
  await expect(pathInput).toHaveCount(0);
  const linkedRow = page.locator('.local-box .variant').filter({ hasText: 'Gemma 3 12B' });
  await expect(linkedRow.locator('.meta')).toHaveText('Q4_K_M · Local');
  await expect(linkedRow.getByRole('button', { name: 'Unlink', exact: true })).toBeVisible();

  // 4. Narrow viewport (390px) keeps link bar and rows aligned with zero horizontal overflow.
  await page.setViewportSize({ width: 390, height: 844 });
  await toggle.click();
  await expect(pathInput).toBeVisible();
  expect(await page.evaluate(() => document.documentElement.scrollWidth > window.innerWidth)).toBe(false);
  await page.getByRole('button', { name: 'Cancel', exact: true }).click();

  // 5. Clicking Unlink sends DELETE and removes the row.
  await linkedRow.getByRole('button', { name: 'Unlink', exact: true }).click();
  await expect(linkedRow).toHaveCount(0);
  expect(deletedIds).toEqual(['local--linked-new']);

  // 6. Settings Last active shows Missing for a missing linked local weight.
  await page.goto('/settings');
  await expect(page.getByText('Llama 3.1 8B · Q6_K · Local · Missing')).toBeVisible();
});

test('Settings Context card saves immediately with active ceiling and Chat shows quiet context notice only at threshold', async ({ page }) => {
  let settings = {
    active_conversation_id: 'c1',
    active_weight_id: 'qwen3-8b:q4',
    auto_load_last_weights: true,
    idle_unload_minutes: null as number | null,
    context_length: 8192,
    max_output_tokens: 4096 as number | null,
    kv_cache_quant: 'f16' as 'f16' | 'q8_0' | 'q4_0',
    enable_thinking: true,
    enable_web_search: true,
    enable_python: true,
    temperature: 0.7,
    top_p: 0.9,
    system_prompt: 'Answer concisely.' as string | null,
    storage_path: '/tmp/localchat.db'
  };
  const patches: Record<string, unknown>[] = [];
  let streamTurn = 0;
  const now = Date.now();
  const conversations = [
    { id: 'c1', title: 'Long planning thread', updated_at: now },
    { id: 'c2', title: 'Fresh chat', updated_at: now - 10_000 }
  ];
  const messagesById: Record<string, { id: number; role: 'user' | 'assistant'; content: string }[]> = {
    c1: [
      { id: 1, role: 'user', content: 'Initial question' },
      { id: 2, role: 'assistant', content: 'Initial answer' }
    ],
    c2: []
  };

  await page.route('**/api/**', async route => {
    const req = route.request();
    const path = new URL(req.url()).pathname;
    if (path === '/api/settings') {
      if (req.method() === 'PATCH') {
        const patch = req.postDataJSON();
        patches.push(patch);
        settings = { ...settings, ...patch };
      }
      return route.fulfill({ json: settings });
    }
    if (path === '/api/settings/selection-tickets') return route.fulfill({ json: 1 });
    if (path === '/api/prompt-presets') return route.fulfill({ json: [] });
    if (path === '/api/weights') return route.fulfill({ json: { weights: [] } });
    if (path === '/api/weights/status') {
      return route.fulfill({
        json: { status: 'ready', weights_name: 'Qwen3 8B · Q4_K_M', max_context_length: 16384 }
      });
    }
    if (path === '/api/conversations') return route.fulfill({ json: conversations });
    if (path === '/api/conversations/c1') {
      return route.fulfill({ json: { ...conversations[0], messages: messagesById.c1 } });
    }
    if (path === '/api/conversations/c2') {
      return route.fulfill({ json: { ...conversations[1], messages: messagesById.c2 } });
    }
    if (path === '/api/conversations/c1/messages' && req.method() === 'POST') {
      const body = req.postDataJSON() as { content: string };
      streamTurn += 1;
      const baseId = 10 * streamTurn;
      messagesById.c1 = [
        ...messagesById.c1,
        { id: baseId, role: 'user', content: body.content },
        { id: baseId + 1, role: 'assistant', content: streamTurn === 1 ? 'Short reply' : 'Trimmed reply' }
      ];
      const frames =
        streamTurn === 1
          ? [
              'data: {"type":"context","data":{"prompt_tokens":1200,"output_tokens":0,"context_limit":8192,"weights_context_limit":16384,"omitted_messages":0,"hit_output_limit":false}}',
              'data: {"type":"token","data":"Short reply"}',
              'data: {"type":"context","data":{"prompt_tokens":1200,"output_tokens":80,"context_limit":8192,"weights_context_limit":16384,"omitted_messages":0,"hit_output_limit":false}}',
              'data: {"type":"done"}'
            ]
          : [
              'data: {"type":"context","data":{"prompt_tokens":7004,"output_tokens":0,"context_limit":8192,"weights_context_limit":16384,"omitted_messages":4,"hit_output_limit":false}}',
              'data: {"type":"token","data":"Trimmed reply"}',
              'data: {"type":"context","data":{"prompt_tokens":7004,"output_tokens":512,"context_limit":8192,"weights_context_limit":16384,"omitted_messages":4,"hit_output_limit":true}}',
              'data: {"type":"done"}'
            ];
      return route.fulfill({ contentType: 'text/event-stream', body: frames.join('\n\n') + '\n\n' });
    }
    return route.fulfill({ json: {} });
  });

  // 1. Settings Context card saves immediately without losing unsaved Generation edits, and shows Active ceiling only when configured > weights ceiling.
  await page.goto('/settings');
  const contextCard = page.locator('section#context');
  await expect(contextCard).toBeVisible();
  await expect(contextCard.getByText('Active ceiling')).toHaveCount(0);

  const systemPrompt = page.getByLabel('System prompt');
  await systemPrompt.fill('Unsaved draft prompt');
  await expect(page.locator('span[role="status"]')).toHaveText('Unsaved');

  const ctxGroup = contextCard.getByRole('group', { name: 'Context length' });
  await ctxGroup.getByRole('button', { name: '32K', exact: true }).click();
  await expect(ctxGroup.getByRole('button', { name: '32K', exact: true })).toHaveAttribute('aria-pressed', 'true');
  await expect(contextCard.getByText('Active ceiling')).toBeVisible();
  await expect(contextCard.getByText('16,384 tokens')).toBeVisible();
  await expect(systemPrompt).toHaveValue('Unsaved draft prompt');
  await expect(page.locator('span[role="status"]')).toHaveText('Unsaved');

  const outGroup = contextCard.getByRole('group', { name: 'Max output' });
  await outGroup.getByRole('button', { name: 'Max', exact: true }).click();
  await expect(outGroup.getByRole('button', { name: 'Max', exact: true })).toHaveAttribute('aria-pressed', 'true');

  const kvGroup = contextCard.getByRole('group', { name: 'KV cache' });
  await kvGroup.getByRole('button', { name: 'Q8_0', exact: true }).click();
  await expect(kvGroup.getByRole('button', { name: 'Q8_0', exact: true })).toHaveAttribute('aria-pressed', 'true');
  expect(patches).toEqual([
    { context_length: 32768 },
    { max_output_tokens: null },
    { kv_cache_quant: 'q8_0' }
  ]);

  await ctxGroup.getByRole('button', { name: '8K', exact: true }).click();
  await expect(contextCard.getByText('Active ceiling')).toHaveCount(0);

  // 2. Chat shows zero extra UI below 75% usage, then shows quiet strip + output limit note when trimmed/capped.
  await page.goto('/chat/c1');
  const box = page.getByRole('textbox', { name: 'Message' });
  await expect(box).toBeFocused();
  await box.fill('Normal short turn');
  await box.press('Enter');
  await expect(page.getByText('Short reply')).toBeVisible();
  await expect(page.locator('.context-strip')).toHaveCount(0);
  await expect(page.locator('.output-limit-note')).toHaveCount(0);

  await box.fill('Long overflow turn');
  await box.press('Enter');
  await expect(page.getByText('Trimmed reply')).toBeVisible();
  await expect(page.locator('.context-strip')).toContainText('4 earlier messages omitted · 7,516 / 8,192 tokens');
  await expect(page.locator('.output-limit-note')).toHaveText('Reached 512-token output limit');

  // Narrow viewport keeps both context strip and reply footer clean with zero horizontal overflow.
  await page.setViewportSize({ width: 390, height: 844 });
  await expect(page.locator('.context-strip')).toBeVisible();
  expect(await page.evaluate(() => document.documentElement.scrollWidth > window.innerWidth)).toBe(false);

  // Clicking Adjust navigates directly to /settings#context.
  await page.locator('.context-adjust').click();
  await expect(page).toHaveURL(/\/settings#context$/);
  await expect(page.locator('section#context')).toBeVisible();
  expect(await page.evaluate(() => document.documentElement.scrollWidth > window.innerWidth)).toBe(false);

  // Switching to another conversation clears the context strip.
  await page.setViewportSize({ width: 1280, height: 820 });
  await page.goto('/chat/c2');
  await expect(page.locator('.context-strip')).toHaveCount(0);
});

test('Local file attachments support picker, drop, paste, previews, edit, sandbox, and 390px layout', async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 820 });

  const now = Date.now();
  let uploadSeq = 0;
  const store = new Map<
    string,
    {
      summary: {
        id: string;
        filename: string;
        kind: 'csv' | 'json' | 'markdown' | 'code' | 'text' | 'pdf';
        media_type: string;
        size_bytes: number;
        extracted_chars: number;
        page_count?: number | null;
        truncated: boolean;
        created_at: number;
      };
      content_text: string;
    }
  >();
  const deletedIds: string[] = [];
  const sentPayloads: Record<string, unknown>[] = [];
  const editPayloads: Record<string, unknown>[] = [];
  const sandboxPayloads: Record<string, unknown>[] = [];
  let holdNextUpload: PromiseWithResolvers<void> | undefined;

  const conv = {
    id: 'att-chat',
    title: 'Attachment review',
    updated_at: now,
    messages: [] as Array<{
      id: number;
      role: 'user' | 'assistant';
      content: string;
      attachments?: Array<ReturnType<typeof store.get> extends infer V ? V extends { summary: infer S } ? S : never : never>;
    }>
  };
  let nextMsgId = 10;

  await page.route('**/api/**', async route => {
    const req = route.request();
    const url = new URL(req.url());
    const p = url.pathname;

    if (p === '/api/settings') {
      return route.fulfill({
        json: {
          active_conversation_id: conv.id,
          enable_thinking: true,
          enable_web_search: true,
          enable_python: true
        }
      });
    }
    if (p === '/api/settings/selection-tickets') return route.fulfill({ json: 1 });
    if (p === '/api/prompt-presets') return route.fulfill({ json: [] });
    if (p === '/api/weights/status') {
      return route.fulfill({ json: { status: 'ready', weights_name: 'Qwen3 8B · Q4_K_M' } });
    }
    if (p === '/api/weights') return route.fulfill({ json: { weights: [] } });
    if (p === '/api/conversations') {
      return route.fulfill({ json: [{ id: conv.id, title: conv.title, updated_at: conv.updated_at }] });
    }
    if (p === `/api/conversations/${conv.id}` && req.method() === 'GET') {
      return route.fulfill({ json: conv });
    }
    if (p === '/api/attachments' && req.method() === 'POST') {
      if (holdNextUpload) {
        const gate = holdNextUpload;
        holdNextUpload = undefined;
        await gate.promise;
      }
      const raw = req.postData() ?? '';
      const nameMatch = raw.match(/filename="([^"]+)"/);
      const filename = nameMatch?.[1] ?? 'file.txt';
      const bodyStart = raw.indexOf('\r\n\r\n');
      const bodyEnd = raw.lastIndexOf('\r\n--');
      const content =
        bodyStart !== -1 && bodyEnd > bodyStart ? raw.slice(bodyStart + 4, bodyEnd) : 'sample content';
      const ext = filename.split('.').pop()?.toLowerCase() ?? 'txt';
      const kind =
        ext === 'csv' ? 'csv' : ext === 'json' ? 'json' : ext === 'pdf' ? 'pdf' : ext === 'md' ? 'markdown' : 'code';
      const id = `att-${++uploadSeq}`;
      const summary = {
        id,
        filename,
        kind: kind as 'csv' | 'json' | 'markdown' | 'code' | 'text' | 'pdf',
        media_type: kind === 'csv' ? 'text/csv' : kind === 'pdf' ? 'application/pdf' : 'text/plain',
        size_bytes: kind === 'pdf' ? 1_258_291 : content.length,
        extracted_chars: content.length,
        page_count: kind === 'pdf' ? 8 : null,
        truncated: false,
        created_at: now + uploadSeq
      };
      store.set(id, { summary, content_text: content });
      return route.fulfill({ status: 201, json: summary });
    }
    if (p.startsWith('/api/attachments/') && req.method() === 'GET') {
      const id = decodeURIComponent(p.slice('/api/attachments/'.length));
      const item = store.get(id);
      if (!item) return route.fulfill({ status: 404, body: 'Not found' });
      return route.fulfill({ json: item });
    }
    if (p.startsWith('/api/attachments/') && req.method() === 'DELETE') {
      const id = decodeURIComponent(p.slice('/api/attachments/'.length));
      deletedIds.push(id);
      store.delete(id);
      return route.fulfill({ status: 204, body: '' });
    }
    if (p === `/api/conversations/${conv.id}/messages` && req.method() === 'POST') {
      const body = req.postDataJSON();
      sentPayloads.push(body);
      const ids: string[] = body.attachment_ids ?? [];
      const atts = ids.map(id => store.get(id)!.summary);
      conv.messages.push(
        { id: ++nextMsgId, role: 'user', content: body.content ?? '', attachments: atts },
        {
          id: ++nextMsgId,
          role: 'assistant',
          content: '```python\nprint(open("/attachments/sales.csv").read())\n```'
        }
      );
      const sse = [
        `data: ${JSON.stringify({ type: 'token', data: '```python\nprint(open("/attachments/sales.csv").read())\n```' })}`,
        'data: {"type":"done"}'
      ].join('\n\n') + '\n\n';
      return route.fulfill({ status: 200, contentType: 'text/event-stream', body: sse });
    }
    if (p.startsWith(`/api/conversations/${conv.id}/messages/`) && p.endsWith('/edit')) {
      const body = req.postDataJSON();
      editPayloads.push(body);
      const ids: string[] = body.attachment_ids ?? [];
      const atts = ids.map(id => store.get(id)!.summary);
      conv.messages = [
        { id: ++nextMsgId, role: 'user', content: body.content ?? '', attachments: atts },
        { id: ++nextMsgId, role: 'assistant', content: 'Updated analysis.' }
      ];
      const sse = [
        `data: ${JSON.stringify({ type: 'token', data: 'Updated analysis.' })}`,
        'data: {"type":"done"}'
      ].join('\n\n') + '\n\n';
      return route.fulfill({ status: 200, contentType: 'text/event-stream', body: sse });
    }
    if (p === '/api/sandbox/run' && req.method() === 'POST') {
      const body = req.postDataJSON();
      sandboxPayloads.push(body);
      return route.fulfill({
        json: {
          status: 'completed',
          stdout: 'region,amount\nwest,10\n',
          stderr: '',
          result: null,
          duration_ms: 4,
          truncated: false
        }
      });
    }
    return route.fulfill({ status: 404, body: `Unhandled ${p}` });
  });

  await page.goto(`/chat/${conv.id}`);
  await expect(page.getByRole('textbox', { name: 'Message' })).toBeFocused();
  const attachBtn = page.getByRole('button', { name: 'Attach files' });
  const sendBtn = page.getByRole('button', { name: 'Send', exact: true });
  await expect(attachBtn).toBeVisible();
  await expect(sendBtn).toBeDisabled();

  // 1. Unsupported extension reports inline alert without staging a chip.
  const fileInput = page.locator('input[type="file"]');
  await fileInput.setInputFiles({
    name: 'archive.exe',
    mimeType: 'application/octet-stream',
    buffer: Buffer.from('not-allowed')
  });
  await expect(page.getByRole('alert')).toContainText('Unsupported file type');
  await expect(page.locator('.att-chip')).toHaveCount(0);

  // 2. While an upload is in flight, chip shows Reading... and Send stays disabled.
  const uploadGate = Promise.withResolvers<void>();
  holdNextUpload = uploadGate;
  await fileInput.setInputFiles({
    name: 'sales.csv',
    mimeType: 'text/csv',
    buffer: Buffer.from('region,amount\nwest,10\neast,25\n')
  });
  await expect(page.locator('.att-chip')).toContainText('sales.csv');
  await expect(page.locator('.att-chip')).toContainText('Reading...');
  await expect(sendBtn).toBeDisabled();
  uploadGate.resolve();
  await expect(page.locator('.att-chip')).toContainText('30 B');
  await expect(sendBtn).toBeEnabled();

  // 3. Drag-and-drop PDF adds a second chip with plain page metadata ("1.2 MB · 8 pages").
  await page.evaluate(() => {
    const pane = document.querySelector('.chat-pane')!;
    const dt = new DataTransfer();
    dt.items.add(new File(['%PDF-1.4\nreport body'], 'q1-report.pdf', { type: 'application/pdf' }));
    pane.dispatchEvent(new DragEvent('dragenter', { bubbles: true, cancelable: true, dataTransfer: dt }));
    pane.dispatchEvent(new DragEvent('drop', { bubbles: true, cancelable: true, dataTransfer: dt }));
  });
  await expect(page.locator('.att-chip')).toHaveCount(2);
  await expect(page.locator('.att-chip').nth(1)).toContainText('1.2 MB · 8 pages');

  // 4. Clipboard paste of a file stages a third chip, while plain text paste still works untouched.
  await page.evaluate(() => {
    const textarea = document.querySelector('textarea[aria-label="Message"]')!;
    const dt = new DataTransfer();
    dt.items.add(new File(['{"ok":true}'], 'config.json', { type: 'application/json' }));
    textarea.dispatchEvent(new ClipboardEvent('paste', { bubbles: true, cancelable: true, clipboardData: dt }));
  });
  await expect(page.locator('.att-chip')).toHaveCount(3);

  // Remove the pasted JSON chip -> calls DELETE /api/attachments/{id}.
  await page.getByRole('button', { name: 'Remove config.json' }).click();
  await expect(page.locator('.att-chip')).toHaveCount(2);
  expect(deletedIds).toEqual(['att-3']);

  // Click a staged chip to preview extracted text inline before sending.
  await page.locator('.att-chip-main', { hasText: 'sales.csv' }).click();
  await expect(page.locator('.att-preview-body')).toContainText('region,amount');

  // 5. Send attachment-only message (blank text) -> attaches both files, renders inside .user card.
  await sendBtn.click();
  await expect(page.locator('.user .att-row')).toHaveCount(2);
  expect(sentPayloads).toEqual([{ content: '', attachment_ids: ['att-1', 'att-2'] }]);

  // Open thread attachment preview and verify Copy button + dark matte hover surface.
  const sentRow = page.locator('.user .att-row', { hasText: 'sales.csv' });
  await sentRow.click();
  await sentRow.hover();
  await expect(page.locator('.user .att-preview-body')).toContainText('west,10');
  expect(await sentRow.evaluate(el => getComputedStyle(el).backgroundColor)).toBe('rgb(22, 22, 22)');

  // 6. Manual Run on Python fence forwards conversation_id to POST /api/sandbox/run.
  await page.getByRole('button', { name: 'Run', exact: true }).click();
  await expect(page.locator('.output-body')).toContainText('west,10');
  expect(sandboxPayloads).toEqual([
    {
      language: 'python',
      code: 'print(open("/attachments/sales.csv").read())',
      conversation_id: conv.id
    }
  ]);

  // 7. Inline Edit carries existing attachments, lets user remove one and send updated text.
  await page.getByRole('button', { name: 'Edit message' }).click();
  await expect(page.locator('.edit-card .att-chip')).toHaveCount(2);
  await page.locator('.edit-card').getByRole('button', { name: 'Remove q1-report.pdf' }).click();
  await expect(page.locator('.edit-card .att-chip')).toHaveCount(1);
  await page.getByRole('textbox', { name: 'Edit message' }).fill('Sum west only');
  await page.locator('.edit-card').getByRole('button', { name: 'Send', exact: true }).click();
  await expect(page.getByText('Updated analysis.')).toBeVisible();
  expect(editPayloads).toEqual([
    {
      content: 'Sum west only',
      expected_last_message_id: 12,
      attachment_ids: ['att-1']
    }
  ]);

  // 8. Narrow 390x844 layout: paperclip + Think + Tools + Prompt stay on ONE row with zero overflow.
  await page.setViewportSize({ width: 390, height: 844 });
  await expect(page.locator('.mobile-bar')).toBeVisible();
  await expect(attachBtn).toBeVisible();
  expect(await page.evaluate(() => document.documentElement.scrollWidth > window.innerWidth)).toBe(false);
  const rowBoxes = await Promise.all([
    attachBtn.boundingBox(),
    page.getByRole('button', { name: 'Think', exact: true }).boundingBox(),
    page.getByRole('button', { name: 'Tools', exact: true }).boundingBox(),
    page.locator('.prompt-trigger').boundingBox()
  ]);
  for (const box of rowBoxes) {
    expect(box, JSON.stringify(rowBoxes)).not.toBeNull();
    expect(box!.x, JSON.stringify(rowBoxes)).toBeGreaterThanOrEqual(0);
    expect(box!.x + box!.width, JSON.stringify(rowBoxes)).toBeLessThanOrEqual(390);
    expect(Math.abs(box!.y - rowBoxes[0]!.y), JSON.stringify(rowBoxes)).toBeLessThanOrEqual(4);
  }
});

test('Settings Local API card follows Variation A across desktop and narrow views without disturbing unsaved Generation edits', async ({ page }) => {
  let settings = {
    active_weight_id: 'qwen3.5-0.8b-gguf-q4_k_m',
    auto_load_last_weights: true,
    idle_unload_minutes: null,
    context_length: 8192,
    max_output_tokens: 4096,
    kv_cache_quant: 'f16',
    active_conversation_id: null,
    enable_thinking: true,
    enable_web_search: true,
    enable_python: true,
    openai_api_enabled: false,
    openai_api_require_key: false,
    openai_api_key: null as string | null,
    openai_api_base_url: 'http://127.0.0.1:8080/v1',
    temperature: 0.7,
    top_p: 0.9,
    system_prompt: 'Keep answers short.',
    storage_path: '/tmp/localchat-e2e/localchat.db',
    conversation_count: 0,
    message_count: 0
  };
  const patches: Record<string, unknown>[] = [];
  let rotateCalls = 0;
  const firstKey = 'lc-8f3a111122223333444455556666777788889999aaaabbbbccccddddeeeec91d';
  const rotatedKey = 'lc-19b0aaaabbbbccccddddeeeeffff00001111222233334444555566667777a42e';

  await page.addInitScript(() => {
    (window as unknown as { __copiedTexts?: string[] }).__copiedTexts = [];
    Object.defineProperty(navigator, 'clipboard', {
      configurable: true,
      value: {
        writeText: async (text: string) => {
          (window as unknown as { __copiedTexts: string[] }).__copiedTexts.push(text);
        }
      }
    });
  });

  await page.route('**/api/**', route => {
    const req = route.request();
    const p = new URL(req.url()).pathname;
    if (p === '/api/health') return route.fulfill({ json: { status: 'ok' } });
    if (p === '/api/weights') return route.fulfill({ json: { weights: [] } });
    if (p === '/api/weights/status') {
      return route.fulfill({
        json: { status: 'ready', weights_name: 'Qwen3.5 0.8B · Q4_K_M', error: null, max_context_length: 32768 }
      });
    }
    if (p === '/api/prompt-presets') return route.fulfill({ json: [] });
    if (p === '/api/settings') {
      if (req.method() === 'PATCH') {
        const patch = req.postDataJSON();
        patches.push(patch);
        settings = { ...settings, ...patch };
        if (settings.openai_api_require_key && !settings.openai_api_key) {
          settings.openai_api_key = firstKey;
        }
      }
      return route.fulfill({ json: settings });
    }
    if (p === '/api/settings/openai-api-key/rotate' && req.method() === 'POST') {
      rotateCalls++;
      settings = { ...settings, openai_api_require_key: true, openai_api_key: rotatedKey };
      return route.fulfill({ json: settings });
    }
    return route.fulfill({ status: 404, body: `Unhandled ${p}` });
  });

  await page.setViewportSize({ width: 1280, height: 860 });
  await page.goto('/settings');

  // 1. Card sits directly between MCP servers and Storage and starts Off with only one toggle row.
  await expect(page.locator('.page > section h2, .page > form h2')).toHaveText([
    'Weights',
    'Context',
    'Generation',
    'Prompt presets',
    'MCP servers',
    'Local API',
    'Storage'
  ]);

  const localApiCard = page.getByRole('region', { name: 'Local API' });
  const enableSwitch = localApiCard.getByRole('switch', { name: 'OpenAI-compatible API' });
  await expect(enableSwitch).toHaveAttribute('aria-checked', 'false');
  await expect(localApiCard.getByText('Base URL')).toHaveCount(0);
  await expect(localApiCard.getByText('Loopback only')).toHaveCount(0);
  await expect(localApiCard.getByRole('switch', { name: 'Require API key' })).toHaveCount(0);

  // Dirty an unsaved Generation edit first so we prove Local API actions never overwrite it.
  const promptInput = page.getByRole('textbox', { name: 'System prompt' });
  await promptInput.fill('Unsaved generation draft');
  await expect(page.getByText('Unsaved', { exact: true })).toBeVisible();

  // 2. Turn Local API On -> reveals Base URL + Copy, Access (Loopback only), and Require API key switch.
  await enableSwitch.click();
  await expect(enableSwitch).toHaveAttribute('aria-checked', 'true');
  expect(patches.at(-1)).toEqual({ openai_api_enabled: true });
  await expect(promptInput).toHaveValue('Unsaved generation draft');
  await expect(localApiCard.getByText('http://127.0.0.1:8080/v1')).toBeVisible();
  await expect(localApiCard.getByText('Loopback only')).toBeVisible();
  const requireKeySwitch = localApiCard.getByRole('switch', { name: 'Require API key' });
  await expect(requireKeySwitch).toHaveAttribute('aria-checked', 'false');
  await expect(localApiCard.getByText('API key', { exact: true })).toHaveCount(0);

  // Copy Base URL copies the exact URL.
  await localApiCard.locator('.row', { hasText: 'Base URL' }).getByRole('button', { name: 'Copy' }).click();
  expect(await page.evaluate(() => (window as unknown as { __copiedTexts: string[] }).__copiedTexts.at(-1))).toBe(
    'http://127.0.0.1:8080/v1'
  );

  // 3. Turn Require API key On -> reveals masked API key, Copy (full secret), and Rotate.
  await requireKeySwitch.click();
  await expect(requireKeySwitch).toHaveAttribute('aria-checked', 'true');
  expect(patches.at(-1)).toEqual({ openai_api_require_key: true });
  await expect(localApiCard.getByText('lc-8f3a••••••••c91d')).toBeVisible();
  await expect(localApiCard).not.toContainText(firstKey);

  const keyRow = localApiCard.locator('.row', { hasText: 'API key' });
  await keyRow.getByRole('button', { name: 'Copy' }).click();
  expect(await page.evaluate(() => (window as unknown as { __copiedTexts: string[] }).__copiedTexts.at(-1))).toBe(
    firstKey
  );

  await keyRow.getByRole('button', { name: 'Rotate' }).click();
  expect(rotateCalls).toBe(1);
  await expect(localApiCard.getByText('lc-19b0••••••••a42e')).toBeVisible();
  await expect(promptInput).toHaveValue('Unsaved generation draft');
  await expect(page.getByText('Unsaved', { exact: true })).toBeVisible();

  // 4. Narrow 390x844 view renders cleanly with zero horizontal overflow.
  await page.setViewportSize({ width: 390, height: 844 });
  await expect(localApiCard.getByText('lc-19b0••••••••a42e')).toBeVisible();
  const overflowX = await page.evaluate(() => document.documentElement.scrollWidth > window.innerWidth);
  expect(overflowX).toBe(false);
});

test('Weights Option 1 supports Include Vision pairing, precision switching, local Vision rows, and optional local projector linking', async ({ page }) => {
  const GB = 1024 ** 3;
  const hostMemory = {
    kind: 'unified',
    total_ram_bytes: 36 * GB,
    gpu_memory_bytes: 27 * GB,
    usable_bytes: 27 * GB
  };
  const hubDownloads: Record<string, unknown>[] = [];
  const visionDownloads: Record<string, unknown>[] = [];
  const localLinks: Record<string, unknown>[] = [];
  let visionTransfer = {
    state: 'downloading' as const,
    downloaded_bytes: Math.round(0.45 * GB),
    total_bytes: Math.round(1.1 * GB),
    bytes_per_sec: 42_000_000
  };

  const makePayload = () => ({
    host_memory: hostMemory,
    weights: [
      {
        id: 'qwen25-vl-7b',
        name: 'Qwen2.5-VL 7B',
        parameters: '7.6B',
        license: 'Apache-2.0',
        variants: [
          {
            id: 'qwen25-vl:q4',
            quantization: 'Q4_K_M',
            size_bytes: Math.round(4.4 * GB),
            repo: 'unsloth/Qwen2.5-VL-7B-Instruct-GGUF',
            files: ['Qwen2.5-VL-7B-Instruct-Q4_K_M.gguf'],
            active: true,
            supports_vision: true,
            vision_size_bytes: Math.round(1.1 * GB),
            vision_quantization: 'F16',
            vision_id: 'hf-mmproj--qwen25-f16--1111aaaa',
            download: { state: 'downloaded', size_bytes: Math.round(4.4 * GB) },
            fit: {
              level: 'fits',
              weights_bytes: Math.round(4.4 * GB),
              vision_bytes: Math.round(1.1 * GB),
              kv_overhead_bytes: Math.round(1.6 * GB),
              estimated_bytes: Math.round(7.1 * GB),
              budget_bytes: hostMemory.usable_bytes
            }
          }
        ]
      }
    ],
    vision_sidecars: [
      {
        id: 'hf-mmproj--qwen25-f16--1111aaaa',
        repo: 'unsloth/Qwen2.5-VL-7B-Instruct-GGUF',
        model_name: 'Qwen2.5-VL 7B',
        quantization: 'F16',
        files: ['mmproj-F16.gguf'],
        size_bytes: Math.round(1.1 * GB),
        download: { state: 'downloaded', size_bytes: Math.round(1.1 * GB) },
        in_use: true
      },
      {
        id: 'hf-mmproj--gemma3-f16--2222bbbb',
        repo: 'unsloth/gemma-3-12b-it-GGUF',
        model_name: 'gemma-3-12b-it',
        quantization: 'F16',
        files: ['mmproj-F16.gguf'],
        size_bytes: Math.round(1.1 * GB),
        download: visionTransfer,
        in_use: false
      }
    ]
  });

  await page.route('**/api/**', route => {
    const req = route.request();
    const p = new URL(req.url()).pathname;
    if (p === '/api/health') return route.fulfill({ json: { status: 'ok' } });
    if (p === '/api/weights') return route.fulfill({ json: makePayload() });
    if (p === '/api/weights/download' && req.method() === 'POST') {
      hubDownloads.push(req.postDataJSON());
      return route.fulfill({ json: makePayload() });
    }
    if (p === '/api/weights/vision/download' && req.method() === 'POST') {
      visionDownloads.push(req.postDataJSON());
      return route.fulfill({ json: makePayload() });
    }
    if (p === '/api/weights/local' && req.method() === 'POST') {
      localLinks.push(req.postDataJSON());
      return route.fulfill({ status: 201, json: makePayload() });
    }
    if (p === '/api/weights/search') {
      return route.fulfill({
        json: {
          query: '',
          results: [
            {
              repo: 'unsloth/Pixtral-12B-GGUF',
              author: 'unsloth',
              name: 'Pixtral-12B',
              base_repo: null,
              downloads: 420_000,
              likes: 180,
              gated: false,
              private: false,
              license: 'Apache-2.0',
              created_at: new Date().toISOString(),
              last_modified: new Date().toISOString(),
              parameters: '12.4B',
              context_length: 131_072,
              architecture: 'mistral'
            }
          ]
        }
      });
    }
    if (p === '/api/weights/search/files') {
      return route.fulfill({
        json: {
          repo: 'unsloth/Pixtral-12B-GGUF',
          card: null,
          variants: [
            {
              weight_id: 'pixtral-q4',
              repo: 'unsloth/Pixtral-12B-GGUF',
              files: ['Pixtral-12B-Q4_K_M.gguf'],
              quantization: 'Q4_K_M',
              size_bytes: Math.round(7.5 * GB),
              download: { state: 'not_downloaded' },
              fit: {
                level: 'fits',
                weights_bytes: Math.round(7.5 * GB),
                vision_bytes: 0,
                kv_overhead_bytes: Math.round(2.0 * GB),
                estimated_bytes: Math.round(9.5 * GB),
                budget_bytes: hostMemory.usable_bytes
              }
            }
          ],
          auxiliary_files: [
            {
              path: 'mmproj-F16.gguf',
              role: 'vision',
              size_bytes: Math.round(1.1 * GB),
              files: ['mmproj-F16.gguf'],
              weight_id: 'hf-mmproj--pixtral-f16--3333cccc',
              quantization: 'F16',
              download: { state: 'not_downloaded' }
            },
            {
              path: 'mmproj-Q8_0.gguf',
              role: 'vision',
              size_bytes: Math.round(0.6 * GB),
              files: ['mmproj-Q8_0.gguf'],
              weight_id: 'hf-mmproj--pixtral-q8--4444dddd',
              quantization: 'Q8_0',
              download: { state: 'not_downloaded' }
            }
          ]
        }
      });
    }
    return route.fulfill({ status: 404, body: `Unhandled ${p}` });
  });

  await page.setViewportSize({ width: 1280, height: 860 });
  await page.goto('/weights');

  // 1. Local box shows paired Vision row with combined disk size and active Vision transfer row,
  //    while hiding the already-paired downloaded Vision sidecar as a duplicate row.
  const pairedRow = page.locator('.local-box .variant').filter({ hasText: 'Qwen2.5-VL 7B' });
  await expect(pairedRow).toContainText('Q4_K_M · unsloth · Vision');
  await expect(pairedRow.locator('.size')).toHaveText('5.5 GB');
  await expect(pairedRow.locator('.size')).toHaveAttribute('title', '4.4 GB weights + 1.1 GB Vision');
  await expect(pairedRow.locator('.fit')).toHaveAttribute(
    'title',
    '4.4 GB weights + 1.1 GB Vision + 1.6 GB KV & runtime = 7.1 GB of 27.0 GB usable'
  );
  const activeVisionRow = page.locator('.local-box .vision-local');
  await expect(activeVisionRow).toHaveCount(1);
  await expect(activeVisionRow).toContainText('gemma-3-12b-it');
  await expect(activeVisionRow).toContainText('Vision · F16 · unsloth');
  await expect(activeVisionRow.getByRole('progressbar', { name: 'Vision download progress' })).toHaveAttribute(
    'aria-valuenow',
    '41'
  );

  // 2. Link local file form includes optional Vision projector path input.
  await page.getByRole('button', { name: '+ Link local file' }).click();
  await page.getByRole('textbox', { name: 'Local GGUF file path' }).fill('/models/qwen-vl.gguf');
  await page.getByRole('textbox', { name: 'Local Vision projector path' }).fill('/models/mmproj-f16.gguf');
  await page.getByRole('button', { name: 'Link', exact: true }).click();
  expect(localLinks).toEqual([
    { path: '/models/qwen-vl.gguf', mmproj_path: '/models/mmproj-f16.gguf' }
  ]);

  // 3. Expanding a Vision-capable repo shows Include Vision checked by default + precision selector,
  //    updates additive fit live, and queues selected Vision behind quantization Download.
  await page.locator('.repo-head', { hasText: 'Pixtral-12B' }).click();
  const visionSelect = page.getByRole('combobox', { name: 'Vision precision' });
  await expect(visionSelect).toHaveValue('hf-mmproj--pixtral-f16--3333cccc');
  const pixtralFit = page.locator('.qgrid .variant .fit');
  await expect(pixtralFit).toHaveAttribute(
    'title',
    /7\.5 GB weights \+ 1\.1 GB Vision \+ 2\.0 GB KV & runtime = 10\.6 GB of 27\.0 GB usable/
  );

  // Switching Vision precision to Q8_0 updates additive fit immediately.
  await visionSelect.selectOption('hf-mmproj--pixtral-q8--4444dddd');
  await expect(pixtralFit).toHaveAttribute(
    'title',
    /7\.5 GB weights \+ 614 MB Vision \+ .* KV & runtime = 10\.1 GB of 27\.0 GB usable/
  );

  // Downloading quantization includes selected Vision sidecar fields.
  await page.locator('.qgrid .variant').getByRole('button', { name: 'Download', exact: true }).click();
  expect(hubDownloads).toEqual([
    {
      repo: 'unsloth/Pixtral-12B-GGUF',
      display_name: 'Pixtral-12B',
      files: ['Pixtral-12B-Q4_K_M.gguf'],
      size_bytes: Math.round(7.5 * GB),
      quantization: 'Q4_K_M',
      license: 'Apache-2.0',
      vision_files: ['mmproj-Q8_0.gguf'],
      vision_size_bytes: Math.round(0.6 * GB),
      vision_quantization: 'Q8_0'
    }
  ]);

  // Standalone Vision Download button calls POST /api/weights/vision/download.
  await page.locator('.vision-bar').getByRole('button', { name: 'Download', exact: true }).click();
  expect(visionDownloads).toEqual([
    {
      repo: 'unsloth/Pixtral-12B-GGUF',
      display_name: 'Pixtral-12B',
      files: ['mmproj-Q8_0.gguf'],
      size_bytes: Math.round(0.6 * GB),
      quantization: 'Q8_0'
    }
  ]);

  // 4. Narrow 390x844 renders Vision bar, paired local row, and local Vision transfer without overflow.
  await page.setViewportSize({ width: 390, height: 844 });
  expect(await page.evaluate(() => document.documentElement.scrollWidth > window.innerWidth)).toBe(false);
});

test('Chat Option 1 stages 56x56 image tiles, opens lightbox with focus restore, shows Vision switcher, and preserves draft on 400 text-only guard', async ({ page }) => {
  // Valid 1x1 PNG pixel for crisp real browser image rendering.
  const TINY_PNG = Buffer.from(
    'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==',
    'base64'
  );
  let supportsVision = true;
  let nextAttId = 0;
  let nextMsgId = 20;
  const uploaded: Record<string, { summary: Record<string, unknown>; bytes: Buffer }> = {};
  const conv = {
    id: 'c-vision',
    title: 'Vision chat',
    updated_at: Date.now(),
    messages: [] as Record<string, unknown>[]
  };

  await page.route('**/api/**', async route => {
    const req = route.request();
    const p = new URL(req.url()).pathname;
    if (p === '/api/health') return route.fulfill({ json: { status: 'ok' } });
    if (p === '/api/settings') {
      return route.fulfill({
        json: {
          active_conversation_id: conv.id,
          enable_thinking: true,
          enable_web_search: true,
          enable_python: true
        }
      });
    }
    if (p === '/api/settings/selection-tickets') return route.fulfill({ json: 1 });
    if (p === '/api/prompt-presets') return route.fulfill({ json: [] });
    if (p === '/api/weights/status') {
      return route.fulfill({
        json: {
          status: 'ready',
          weights_name: supportsVision ? 'Qwen2.5-VL 7B · Q4_K_M' : 'Qwen3 8B · Q4_K_M',
          supports_vision: supportsVision,
          max_context_length: 32768
        }
      });
    }
    if (p === '/api/weights') {
      return route.fulfill({
        json: {
          weights: [
            {
              id: 'qwen25-vl',
              name: 'Qwen2.5-VL 7B',
              parameters: '7.6B',
              license: 'Apache-2.0',
              variants: [
                {
                  id: 'qwen25-vl:q4',
                  quantization: 'Q4_K_M',
                  size_bytes: 4_724_464_025,
                  repo: 'unsloth/Qwen2.5-VL-7B-GGUF',
                  files: ['qwen25-vl.gguf'],
                  active: supportsVision,
                  supports_vision: true,
                  vision_size_bytes: 1_181_116_006,
                  download: { state: 'downloaded', size_bytes: 4_724_464_025 }
                }
              ]
            },
            {
              id: 'qwen3-8b',
              name: 'Qwen3 8B',
              parameters: '8.2B',
              license: 'Apache-2.0',
              variants: [
                {
                  id: 'qwen3-8b:q4',
                  quantization: 'Q4_K_M',
                  size_bytes: 5_368_709_120,
                  repo: 'unsloth/Qwen3-8B-GGUF',
                  files: ['qwen3-8b.gguf'],
                  active: !supportsVision,
                  supports_vision: false,
                  download: { state: 'downloaded', size_bytes: 5_368_709_120 }
                }
              ]
            }
          ]
        }
      });
    }
    if (p === '/api/conversations') {
      return route.fulfill({ json: [{ id: conv.id, title: conv.title, updated_at: conv.updated_at }] });
    }
    if (p === `/api/conversations/${conv.id}`) {
      return route.fulfill({ json: conv });
    }
    if (p === '/api/attachments' && req.method() === 'POST') {
      const id = `img-${++nextAttId}`;
      const raw = req.postDataBuffer()?.toString('latin1') ?? '';
      const nameMatch = raw.match(/filename="([^"]+)"/);
      const filename = nameMatch ? nameMatch[1] : `image-${nextAttId}.png`;
      const isDoc = filename.endsWith('.csv');
      const summary = isDoc
        ? {
            id,
            filename,
            kind: 'csv',
            media_type: 'text/csv',
            size_bytes: 24,
            extracted_chars: 24,
            page_count: null,
            truncated: false,
            created_at: Date.now()
          }
        : {
            id,
            filename,
            kind: 'image',
            media_type: 'image/png',
            size_bytes: TINY_PNG.length,
            extracted_chars: 0,
            image_width: 640,
            image_height: 480,
            truncated: false,
            created_at: Date.now()
          };
      uploaded[id] = { summary, bytes: TINY_PNG };
      return route.fulfill({ status: 201, json: summary });
    }
    const contentMatch = p.match(/^\/api\/attachments\/([^/]+)\/content$/);
    if (contentMatch && req.method() === 'GET') {
      const item = uploaded[contentMatch[1]];
      if (!item) return route.fulfill({ status: 404, body: 'Not found' });
      return route.fulfill({
        status: 200,
        contentType: 'image/png',
        headers: {
          'X-Content-Type-Options': 'nosniff',
          'Content-Security-Policy': "default-src 'none'; sandbox"
        },
        body: item.bytes
      });
    }
    if (p.startsWith('/api/attachments/') && req.method() === 'DELETE') {
      return route.fulfill({ status: 204, body: '' });
    }
    if (p === `/api/conversations/${conv.id}/messages` && req.method() === 'POST') {
      const body = req.postDataJSON();
      const atts = (body.attachment_ids ?? []).map((id: string) => uploaded[id]?.summary).filter(Boolean);
      const hasImages = atts.some((a: Record<string, unknown>) => a.kind === 'image');
      if (hasImages && !supportsVision) {
        return route.fulfill({
          status: 400,
          body: 'Active weights do not support images. Load weights with Vision support on the Weights page.'
        });
      }
      conv.messages.push(
        { id: ++nextMsgId, role: 'user', content: body.content, attachments: atts },
        { id: ++nextMsgId, role: 'assistant', content: 'I see a clean red pixel chart.' }
      );
      const sse = [
        `data: ${JSON.stringify({ type: 'token', data: 'I see a clean red pixel chart.' })}`,
        'data: {"type":"done"}'
      ].join('\n\n') + '\n\n';
      return route.fulfill({ status: 200, contentType: 'text/event-stream', body: sse });
    }
    return route.fulfill({ status: 404, body: `Unhandled ${p}` });
  });

  await page.setViewportSize({ width: 1280, height: 800 });
  await page.goto(`/chat/${conv.id}`);

  // 1. Weights switcher shows · Vision on trigger and inside popover with combined size.
  const switcher = page.locator('.weights-trigger');
  await expect(switcher).toContainText('Qwen2.5-VL 7B · Q4_K_M · Vision');
  await switcher.click();
  const visionMenuItem = page.locator('.weights-popover .pop-item', { hasText: 'Qwen2.5-VL 7B' });
  await expect(visionMenuItem).toContainText('Qwen2.5-VL 7B · Q4_K_M · Vision');
  await expect(visionMenuItem).toContainText('5.5 GB');
  await page.keyboard.press('Escape');

  // 2. Stage an image + document chip side by side; verify 56x56 image preview tile geometry.
  const fileInput = page.locator('input[type="file"]');
  await fileInput.setInputFiles([
    { name: 'chart.png', mimeType: 'image/png', buffer: TINY_PNG },
    { name: 'notes.csv', mimeType: 'text/csv', buffer: Buffer.from('a,b\n1,2\n') }
  ]);
  const tile = page.locator('.attachment-tray .att-image-tile');
  await expect(tile).toHaveCount(1);
  await expect(page.locator('.attachment-tray .att-chip')).toHaveCount(1);
  const tileBox = await tile.boundingBox();
  expect(tileBox?.width).toBeCloseTo(56, 0);
  expect(tileBox?.height).toBeCloseTo(56, 0);

  // Clipboard paste of an extensionless screenshot PNG also stages a 56x56 tile.
  await page.evaluate(bytes => {
    const textarea = document.querySelector('textarea[aria-label="Message"]')!;
    const dt = new DataTransfer();
    dt.items.add(new File([new Uint8Array(bytes)], '', { type: 'image/png' }));
    textarea.dispatchEvent(new ClipboardEvent('paste', { bubbles: true, cancelable: true, clipboardData: dt }));
  }, Array.from(TINY_PNG));
  await expect(tile).toHaveCount(2);

  // Remove the pasted image tile cleanly.
  await page.getByRole('button', { name: 'Remove pasted-image.png' }).click();
  await expect(tile).toHaveCount(1);

  // 3. Send message -> renders inline thumbnail in .user card and opens quiet dark lightbox with Escape focus restore.
  const promptBox = page.getByRole('textbox', { name: 'Message' });
  await promptBox.fill('Explain this chart');
  await page.getByRole('button', { name: 'Send', exact: true }).click();
  await expect(page.getByText('I see a clean red pixel chart.')).toBeVisible();

  const sentThumb = page.locator('.user .user-image-btn');
  await expect(sentThumb).toHaveCount(1);
  await sentThumb.click();
  const dialog = page.getByRole('dialog', { name: 'chart.png' });
  await expect(dialog).toBeVisible();
  await expect(dialog).toContainText('640 × 480');
  await expect(page.getByRole('button', { name: 'Close image preview' })).toBeFocused();
  await page.keyboard.press('Escape');
  await expect(dialog).toHaveCount(0);
  await expect(sentThumb).toBeFocused();

  // 4. Pre-persistence 400 rejection on text-only weights keeps draft and staged image tile intact with zero ghost turn.
  supportsVision = false;
  await fileInput.setInputFiles({ name: 'diagram.png', mimeType: 'image/png', buffer: TINY_PNG });
  await expect(page.locator('.attachment-tray .att-image-tile')).toHaveCount(1);
  await promptBox.fill('Check this diagram too');
  await page.getByRole('button', { name: 'Send', exact: true }).click();

  await expect(page.getByRole('alert')).toContainText('Active weights do not support images');
  await expect(promptBox).toHaveValue('Check this diagram too');
  await expect(page.locator('.attachment-tray .att-image-tile')).toHaveCount(1);
  await expect(page.locator('.user')).toHaveCount(1);

  // 5. Narrow 390x844 layout stays clean with zero horizontal overflow.
  await page.setViewportSize({ width: 390, height: 844 });
  expect(await page.evaluate(() => document.documentElement.scrollWidth > window.innerWidth)).toBe(false);
});

test('Settings MCP servers card, Chat Tools menu, and inline MCP call disclosures follow Option A across desktop and narrow views', async ({ page }) => {
  type MockMcpServer = {
    id: string;
    name: string;
    command: string;
    args: string[];
    cwd: string | null;
    env_keys: string[];
    timeout_secs: number;
    enabled: boolean;
    status: string;
    tools: { name: string; exposed_name: string; description: string; parameters_json: string }[];
    truncated_tools: number;
    last_error: string | null;
    created_at: number;
    updated_at: number;
  };

  let servers: MockMcpServer[] = [
    {
      id: 'mcp--fs',
      name: 'Filesystem',
      command: 'npx',
      args: ['-y', '@modelcontextprotocol/server-filesystem', '/tmp'],
      cwd: '/tmp',
      env_keys: ['FS_TOKEN'],
      timeout_secs: 30,
      enabled: true,
      status: 'running',
      tools: [
        {
          name: 'read_file',
          exposed_name: 'mcp__filesystem__read_file',
          description: 'Read UTF-8 text from a local file.',
          parameters_json: '{"type":"object","properties":{"path":{"type":"string"}}}'
        },
        {
          name: 'list_directory',
          exposed_name: 'mcp__filesystem__list_directory',
          description: 'List files inside a folder.',
          parameters_json: '{"type":"object","properties":{"path":{"type":"string"}}}'
        }
      ],
      truncated_tools: 0,
      last_error: null,
      created_at: 1,
      updated_at: 1
    }
  ];
  const patchLog: { id: string; body: Record<string, unknown> }[] = [];
  let refreshCount = 0;

  const mcpCallOk = {
    server_name: 'Filesystem',
    tool_name: 'read_file',
    arguments_json: '{"path":"notes.md"}',
    status: 'completed',
    output: 'Project roadmap Q1\nShipped local MCP support.',
    duration_ms: 19,
    truncated: false
  };
  const mcpCallErr = {
    server_name: 'Filesystem',
    tool_name: 'read_file',
    arguments_json: '{"path":"missing.md"}',
    status: 'failed',
    output: 'ENOENT: no such file missing.md',
    duration_ms: 8,
    truncated: false
  };
  const chat = {
    id: 'mcp-chat',
    title: 'Check roadmap notes',
    updated_at: Date.now(),
    messages: [
      { id: 1, role: 'user', content: 'Summarize notes.md' },
      {
        id: 2,
        role: 'assistant',
        content: [
          `<mcp_call>${JSON.stringify(mcpCallOk)}</mcp_call>`,
          `<mcp_call>${JSON.stringify(mcpCallErr)}</mcp_call>`,
          'The roadmap confirms local MCP support shipped.'
        ].join('\n')
      }
    ]
  };
  let settings = {
    active_conversation_id: chat.id,
    active_weight_id: null,
    auto_load_last_weights: true,
    idle_unload_minutes: null,
    context_length: 8192,
    max_output_tokens: 4096,
    kv_cache_quant: 'f16',
    enable_thinking: true,
    enable_web_search: true,
    enable_python: true,
    openai_api_enabled: false,
    openai_api_require_key: false,
    temperature: 0.7,
    top_p: 0.9,
    system_prompt: null,
    storage_path: '/tmp/localchat.db'
  };

  await page.route('**/api/**', async route => {
    const req = route.request();
    const path = new URL(req.url()).pathname;
    if (path === '/api/settings') {
      if (req.method() === 'PATCH') settings = { ...settings, ...req.postDataJSON() };
      return route.fulfill({ json: settings });
    }
    if (path === '/api/settings/selection-tickets') return route.fulfill({ json: 1 });
    if (path === '/api/prompt-presets') return route.fulfill({ json: [] });
    if (path === '/api/weights') return route.fulfill({ json: { weights: [] } });
    if (path === '/api/weights/status') {
      return route.fulfill({ json: { status: 'ready', weights_name: 'Qwen3 8B · Q4_K_M' } });
    }
    if (path === '/api/conversations') return route.fulfill({ json: [chat] });
    if (path === `/api/conversations/${chat.id}`) return route.fulfill({ json: chat });
    if (path === '/api/mcp-servers' && req.method() === 'GET') {
      return route.fulfill({ json: servers });
    }
    if (path === '/api/mcp-servers' && req.method() === 'POST') {
      const body = req.postDataJSON();
      const created: MockMcpServer = {
        id: 'mcp--created',
        name: body.name,
        command: body.command,
        args: body.args ?? [],
        cwd: body.cwd ?? null,
        env_keys: (body.env ?? []).map((e: { key: string }) => e.key),
        timeout_secs: body.timeout_secs ?? 30,
        enabled: body.enabled ?? true,
        status: 'running',
        tools: [
          {
            name: 'query',
            exposed_name: 'mcp__sqlite__query',
            description: 'Run a read-only SQL query.',
            parameters_json: '{"type":"object"}'
          }
        ],
        truncated_tools: 0,
        last_error: null,
        created_at: 2,
        updated_at: 2
      };
      servers = [...servers, created];
      return route.fulfill({ status: 201, json: created });
    }
    const refreshMatch = path.match(/^\/api\/mcp-servers\/([^/]+)\/refresh$/);
    if (refreshMatch && req.method() === 'POST') {
      refreshCount += 1;
      const target = servers.find(s => s.id === refreshMatch[1])!;
      return route.fulfill({ json: target });
    }
    const idMatch = path.match(/^\/api\/mcp-servers\/([^/]+)$/);
    if (idMatch && req.method() === 'PATCH') {
      const id = idMatch[1];
      const body = req.postDataJSON();
      patchLog.push({ id, body });
      servers = servers.map(s => {
        if (s.id !== id) return s;
        const nextEnabled = typeof body.enabled === 'boolean' ? body.enabled : s.enabled;
        const nextEnvKeys = Array.isArray(body.env)
          ? body.env.map((e: { key: string }) => e.key)
          : s.env_keys;
        return {
          ...s,
          name: body.name ?? s.name,
          command: body.command ?? s.command,
          args: body.args ?? s.args,
          cwd: body.cwd === undefined ? s.cwd : body.cwd,
          env_keys: nextEnvKeys,
          timeout_secs: body.timeout_secs ?? s.timeout_secs,
          enabled: nextEnabled,
          status: nextEnabled ? 'running' : 'disabled'
        };
      });
      return route.fulfill({ json: servers.find(s => s.id === id) });
    }
    if (idMatch && req.method() === 'DELETE') {
      servers = servers.filter(s => s.id !== idMatch[1]);
      return route.fulfill({ status: 204, body: '' });
    }
    return route.fulfill({ json: {} });
  });

  // 1. Settings desktop: MCP servers card sits between Prompt presets and Local API.
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.goto('/settings');
  await expect(page.locator('.page > section h2, .page > form h2')).toHaveText([
    'Weights',
    'Context',
    'Generation',
    'Prompt presets',
    'MCP servers',
    'Local API',
    'Storage'
  ]);

  const mcpCard = page.getByRole('region', { name: 'MCP servers' });
  await expect(mcpCard).toContainText('Filesystem');
  await expect(mcpCard).toContainText('npx · 2 tools');

  // Toggle enabled switch immediately without disturbing an unsaved Generation edit.
  await page.getByRole('button', { name: 'Increase Temperature' }).click();
  await expect(page.getByRole('status', { name: 'Temperature' })).toHaveText('0.80');
  const fsSwitch = mcpCard.getByRole('switch', { name: 'Enable Filesystem' });
  await expect(fsSwitch).toHaveAttribute('aria-checked', 'true');
  await fsSwitch.click();
  await expect(fsSwitch).toHaveAttribute('aria-checked', 'false');
  await fsSwitch.click();
  await expect(fsSwitch).toHaveAttribute('aria-checked', 'true');
  await expect(page.getByRole('status', { name: 'Temperature' })).toHaveText('0.80');

  // Expand existing server: verify masked secret preserved on save and Discovered tools count matches rows.
  await mcpCard.getByRole('button', { name: /Filesystem/ }).first().click();
  await expect(mcpCard.getByRole('list', { name: 'Discovered tools' }).getByRole('listitem')).toHaveCount(2);
  await mcpCard.getByRole('button', { name: 'Refresh', exact: true }).click();
  await expect.poll(() => refreshCount).toBe(1);
  await mcpCard.getByRole('group', { name: 'Timeout' }).getByRole('button', { name: '60s', exact: true }).click();
  await mcpCard.getByRole('button', { name: 'Save', exact: true }).click();
  expect(patchLog.at(-1)).toEqual({
    id: 'mcp--fs',
    body: {
      name: 'Filesystem',
      command: 'npx',
      args: ['-y', '@modelcontextprotocol/server-filesystem', '/tmp'],
      cwd: '/tmp',
      env: [{ key: 'FS_TOKEN' }],
      timeout_secs: 60
    }
  });

  // Add server by pasting standard mcpServers JSON snippet into Command -> auto-fills all fields.
  await mcpCard.getByRole('button', { name: '+ Add server' }).click();
  const cmdInput = mcpCard.getByRole('textbox', { name: 'Command' });
  const snippet = JSON.stringify({
    mcpServers: {
      SQLite: {
        command: 'uvx',
        args: ['mcp-server-sqlite', '--db-path', '/tmp/data.db'],
        env: { DB_KEY: 'secret-val' }
      }
    }
  });
  await cmdInput.evaluate((el, text) => {
    const dt = new DataTransfer();
    dt.setData('text/plain', text);
    el.dispatchEvent(new ClipboardEvent('paste', { bubbles: true, cancelable: true, clipboardData: dt }));
  }, snippet);
  await expect(mcpCard.getByRole('textbox', { name: 'Name', exact: true })).toHaveValue('SQLite');
  await expect(cmdInput).toHaveValue('uvx');
  await expect(mcpCard.getByRole('textbox', { name: 'Arguments' })).toHaveValue('mcp-server-sqlite --db-path /tmp/data.db');
  await mcpCard.getByRole('button', { name: 'Save', exact: true }).click();
  await expect(mcpCard).toContainText('SQLite');

  // Narrow Settings (390px): expanded editor has zero horizontal overflow.
  await page.setViewportSize({ width: 390, height: 844 });
  await mcpCard.getByRole('button', { name: /Filesystem/ }).first().click();
  expect(await page.evaluate(() => document.documentElement.scrollWidth > window.innerWidth)).toBe(false);

  // 2. Chat desktop: unified Tools menu lists built-ins + MCP servers + Manage link, and replies
  // render collapsed/expandable <mcp_call> disclosures.
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.goto(`/chat/${chat.id}`);

  const toolsTrigger = page.getByRole('button', { name: 'Tools', exact: true });
  await toolsTrigger.click();
  const toolsMenu = page.getByRole('menu', { name: 'Tools' });
  await expect(toolsMenu).toBeVisible();
  await expect(toolsMenu.getByRole('menuitemcheckbox', { name: 'Web search' })).toHaveAttribute('aria-checked', 'true');
  await expect(toolsMenu.getByRole('menuitemcheckbox', { name: 'Python' })).toHaveAttribute('aria-checked', 'true');
  const fsItem = toolsMenu.getByRole('menuitemcheckbox', { name: /Filesystem/ });
  await expect(fsItem).toContainText('2 tools');
  await expect(fsItem).toHaveAttribute('aria-checked', 'true');
  await fsItem.click();
  await expect(fsItem).toHaveAttribute('aria-checked', 'false');
  await expect(toolsMenu.getByRole('link', { name: 'Manage MCP servers' })).toHaveAttribute('href', '/settings#mcp');

  // Opening Prompt closes Tools; Escape closes Prompt and returns focus to composer.
  await page.locator('.prompt-trigger').click();
  await expect(toolsMenu).toHaveCount(0);
  await expect(page.getByRole('menu', { name: 'Conversation prompt' })).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(page.getByRole('textbox', { name: 'Message' })).toBeFocused();

  // Collapsed <mcp_call> disclosures expand to pretty Arguments + Output (plain & [role="alert"]).
  const okDisclosure = page.getByRole('button', { name: /Filesystem · read_file\s+Project roadmap Q1/ });
  await expect(okDisclosure).toHaveAttribute('aria-expanded', 'false');
  await okDisclosure.click();
  await expect(okDisclosure).toHaveAttribute('aria-expanded', 'true');
  await expect(page.locator('.auto-body pre code')).toContainText('"path": "notes.md"');
  await expect(page.locator('.auto-body .mcp-output-plain').first()).toContainText('Shipped local MCP support.');

  const errDisclosure = page.getByRole('button', { name: /Filesystem · read_file\s+ENOENT/ });
  await errDisclosure.click();
  await expect(page.locator('.auto-body [role="alert"]')).toContainText('ENOENT: no such file missing.md');

  // Narrow Chat (390px): zero horizontal overflow.
  await page.setViewportSize({ width: 390, height: 844 });
  expect(await page.evaluate(() => document.documentElement.scrollWidth > window.innerWidth)).toBe(false);
});

test('Option A full-text sidebar search renders snippets, preserves hover height, retries errors, and scrolls to matched message on desktop and narrow', async ({ page }) => {
  const now = Date.now();
  const longMessages = Array.from({ length: 16 }, (_, idx) => ({
    id: idx + 1,
    role: idx % 2 === 0 ? 'user' : 'assistant',
    content:
      idx === 3
        ? 'Use WAL mode with PASSIVE checkpoints and busy_timeout 5000 for steady local writes without blocking readers.'
        : `Background discussion turn ${idx + 1} covering local SQLite cache sizing and checkpoint intervals.`
  }));
  const conversations = [
    { id: 'c-other', title: 'Compare Q4_K_M and Q6_K memory', updated_at: now, message_count: 2 },
    { id: 'c-wal', title: 'SQLite WAL checkpoint tuning', updated_at: now - 86_400_000, message_count: longMessages.length }
  ];
  let failOnce = false;

  await page.route('**/api/**', async route => {
    const req = route.request();
    const url = new URL(req.url());
    const path = url.pathname;
    if (path === '/api/conversations') return route.fulfill({ json: conversations });
    if (path === '/api/conversations/search') {
      const q = (url.searchParams.get('q') ?? '').trim();
      if (q === 'boom' && failOnce) {
        failOnce = false;
        return route.fulfill({ status: 500, body: 'Search index temporarily unavailable' });
      }
      if (q.toLowerCase() === 'passive' || q === 'boom') {
        return route.fulfill({
          json: {
            query: q,
            results: [
              {
                conversation: conversations[1],
                match_kind: 'message',
                matched_message_id: 4,
                title_spans: [{ text: conversations[1].title }],
                snippet: [
                  { text: 'Use WAL mode with ' },
                  { text: 'PASSIVE', matched: true },
                  { text: ' checkpoints and busy_timeout 5000 for steady local writes' }
                ]
              },
              {
                conversation: conversations[0],
                match_kind: 'title',
                matched_message_id: null,
                title_spans: [
                  { text: 'Compare ' },
                  { text: 'Q4_K_M', matched: true },
                  { text: ' and Q6_K memory' }
                ],
                snippet: []
              }
            ],
            truncated: false
          }
        });
      }
      return route.fulfill({ json: { query: q, results: [], truncated: false } });
    }
    if (path === '/api/conversations/c-other') {
      return route.fulfill({
        json: {
          ...conversations[0],
          messages: [
            { id: 101, role: 'user', content: 'Compare memory footprints.' },
            { id: 102, role: 'assistant', content: 'Q4_K_M uses less RAM than Q6_K.' }
          ]
        }
      });
    }
    if (path === '/api/conversations/c-wal') {
      return route.fulfill({ json: { ...conversations[1], messages: longMessages } });
    }
    if (path === '/api/settings/selection-tickets') return route.fulfill({ json: 1 });
    if (path === '/api/settings') {
      return route.fulfill({
        json: {
          active_conversation_id: 'c-other',
          enable_thinking: true,
          enable_web_search: true,
          enable_python: true
        }
      });
    }
    if (path === '/api/weights/status') {
      return route.fulfill({ json: { status: 'ready', weights_name: 'Qwen3 8B · Q4_K_M' } });
    }
    if (path === '/api/weights') return route.fulfill({ json: { weights: [] } });
    if (path === '/api/prompt-presets' || path === '/api/mcp-servers') {
      return route.fulfill({ json: [] });
    }
    return route.fulfill({ json: {} });
  });

  // 1. Desktop (1280x800): flat ranked hits (no date headers), compact title row + 2-line snippet row.
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.goto('/chat/c-other');
  await expect(page.locator('.conversations h2')).toHaveCount(2);

  const filter = page.getByRole('textbox', { name: 'Filter conversations' });
  await filter.fill('PASSIVE');
  await expect(page.locator('.conversations h2')).toHaveCount(0);
  await expect(page.getByRole('button', { name: 'Clear search' })).toBeVisible();

  const msgRow = page.locator('.row.hit-message');
  const titleRow = page.locator('.row.hit-row:not(.hit-message)');
  await expect(msgRow).toHaveCount(1);
  await expect(titleRow).toHaveCount(1);
  await expect(msgRow.locator('.snippet-mark')).toHaveText('PASSIVE');
  await expect(titleRow.locator('.hit-mark')).toHaveText('Q4_K_M');

  // Verify zero hover layout shift on message-matched row and compact 36px height on title-only row.
  const restHeight = await msgRow.evaluate(el => el.getBoundingClientRect().height);
  const titleHeight = await titleRow.evaluate(el => el.getBoundingClientRect().height);
  expect(Math.round(titleHeight)).toBe(36);
  expect(restHeight).toBeGreaterThanOrEqual(72);
  await msgRow.hover();
  await expect(msgRow.getByRole('button', { name: 'Rename conversation' })).toBeVisible();
  const hoverHeight = await msgRow.evaluate(el => el.getBoundingClientRect().height);
  expect(Math.abs(hoverHeight - restHeight)).toBeLessThanOrEqual(1);

  // Clicking the message-matched hit navigates to c-wal and scrolls [data-message-id="4"] into view.
  await msgRow.locator('.hit-title').click();
  await expect(page).toHaveURL(/\/chat\/c-wal$/);
  await expect(page.locator('[data-message-id="4"]')).toBeVisible();
  await expect
    .poll(async () =>
      page.evaluate(() => {
        const thread = document.querySelector('.thread')!.getBoundingClientRect();
        const target = document.querySelector('[data-message-id="4"]')!.getBoundingClientRect();
        return target.top >= thread.top - 10 && target.bottom <= thread.bottom + 10;
      })
    )
    .toBe(true);

  // Zero-hit state shows quiet "No matching chats" only after settling.
  await filter.fill('zzznomatch');
  await expect(page.locator('.search-empty')).toHaveText('No matching chats');

  // Error state renders inline [role="alert"] + Retry, and Retry recovers cleanly.
  failOnce = true;
  await filter.fill('boom');
  const searchAlert = page.locator('.conversations [role="alert"]');
  await expect(searchAlert).toContainText('Search index temporarily unavailable');
  await searchAlert.getByRole('button', { name: 'Retry' }).click();
  await expect(msgRow).toHaveCount(1);

  // Clear button restores date-grouped list and keeps focus on the filter input.
  await page.getByRole('button', { name: 'Clear search' }).click();
  await expect(filter).toHaveValue('');
  await expect(filter).toBeFocused();
  await expect(page.locator('.conversations h2')).toHaveCount(2);

  // 2. Narrow (390x844): open drawer, search, click message hit -> closes drawer and scrolls to match.
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto('/chat/c-other');
  await page.getByRole('button', { name: 'Toggle sidebar' }).click();
  const narrowFilter = page.getByRole('textbox', { name: 'Filter conversations' });
  await narrowFilter.fill('PASSIVE');
  await expect(page.locator('.row.hit-message .snippet-mark')).toHaveText('PASSIVE');
  expect(await page.evaluate(() => document.documentElement.scrollWidth > window.innerWidth)).toBe(false);
  await page.locator('.row.hit-message .hit-title').click();
  await expect(page).toHaveURL(/\/chat\/c-wal$/);
  await expect(page.locator('aside.rail')).toHaveCount(0);
  await expect
    .poll(async () =>
      page.evaluate(() => {
        const thread = document.querySelector('.thread')!.getBoundingClientRect();
        const target = document.querySelector('[data-message-id="4"]')!.getBoundingClientRect();
        return target.top >= thread.top - 10 && target.bottom <= thread.bottom + 10;
      })
    )
    .toBe(true);
});

test('Chat renders syntax-highlighted code, KaTeX math, neutralized XSS payloads, and safe streaming math across viewports', async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  await mockApp(page);

  const autoRecord = {
    code: 'def series_sum(n):\n    # verify partial sum\n    return round(sum(1 / (i * i) for i in range(1, n + 1)), 6)\n\nprint(series_sum(100))',
    status: 'completed',
    stdout: '1.634984\n',
    stderr: '',
    result: null,
    duration_ms: 3,
    truncated: false
  };
  const replyContent = [
    `<python_run>${JSON.stringify(autoRecord)}</python_run>`,
    'Inline energy $E = mc^2$ and product $a_i * b_j$ keep currency $5 and $10 or $5-$10 literal.',
    '',
    '$$',
    '\\sum_{i=1}^{\\infty} \\frac{1}{i^2} = \\frac{\\pi^2}{6} \\quad \\text{and} \\quad \\int_{-\\infty}^{\\infty} e^{-x^2}\\,dx = \\sqrt{\\pi}',
    '$$',
    '',
    'XSS link test: $\\href{javascript:alert(1)}{click}$',
    '',
    '```rust',
    '// neutralize HTML in code',
    'fn render(tag: &str) -> String {',
    '    let payload = "<img src=x onerror=window.__xss=1>";',
    '    format!("{tag}:{payload}")',
    '}',
    '```'
  ].join('\n');

  await page.route('**/api/conversations/c1', route =>
    route.fulfill({
      json: {
        id: 'c1',
        title: 'Syntax and math verification',
        updated_at: Date.now(),
        messages: [
          { id: 1, role: 'user', content: 'Show Basel sum math and Rust code.' },
          { id: 2, role: 'assistant', content: replyContent }
        ]
      }
    })
  );

  // Intercept live chat streaming with a controllable ReadableStream to test partial math mid-stream.
  await page.addInitScript(() => {
    const origFetch = window.fetch.bind(window);
    const enc = new TextEncoder();
    let ctrl: ReadableStreamDefaultController<Uint8Array> | null = null;
    const w = window as unknown as {
      __pushToken: (text: string) => void;
      __finishStream: () => void;
      __xss?: number;
    };
    w.__pushToken = text => {
      ctrl?.enqueue(enc.encode(`data: ${JSON.stringify({ type: 'token', data: text })}\n\n`));
    };
    w.__finishStream = () => {
      ctrl?.enqueue(enc.encode('data: {"type":"done"}\n\n'));
      ctrl?.close();
      ctrl = null;
    };
    window.fetch = (input: RequestInfo | URL, init?: RequestInit) => {
      const url = typeof input === 'string' ? input : input instanceof URL ? input.href : input.url;
      if (url.endsWith('/api/conversations/c1/messages') && init?.method === 'POST') {
        const stream = new ReadableStream<Uint8Array>({
          start(controller) { ctrl = controller; }
        });
        return Promise.resolve(new Response(stream, {
          status: 200,
          headers: { 'Content-Type': 'text/event-stream' }
        }));
      }
      return origFetch(input, init);
    };
  });

  await page.goto('/chat/c1');

  // 1. Fenced Rust code renders highlighted spans with exact text and zero injected DOM nodes.
  const rustCode = page.locator('.answer .code-block pre code');
  await expect(rustCode).toHaveText([
    '// neutralize HTML in code',
    'fn render(tag: &str) -> String {',
    '    let payload = "<img src=x onerror=window.__xss=1>";',
    '    format!("{tag}:{payload}")',
    '}'
  ].join('\n'));
  await expect(rustCode.locator('.tok-comment')).toContainText('// neutralize HTML in code');
  await expect(rustCode.locator('.tok-keyword').first()).toHaveText('fn');
  await expect(rustCode.locator('.tok-fn').first()).toHaveText('render');
  await expect(rustCode.locator('.tok-string').first()).toHaveText('"<img src=x onerror=window.__xss=1>"');

  // 2. Expanded <python_run> code card renders Python syntax tokens.
  await page.getByRole('button', { name: /Python\s+1\.634984/ }).click();
  const autoCode = page.locator('.auto-body .code-block pre code');
  await expect(autoCode.locator('.tok-keyword').first()).toHaveText('def');
  await expect(autoCode.locator('.tok-fn').first()).toHaveText('series_sum');
  await expect(autoCode.locator('.tok-comment')).toContainText('# verify partial sum');
  await expect(autoCode.locator('.tok-literal').first()).toHaveText('round');
  await expect(autoCode.locator('.tok-literal').last()).toHaveText('100');

  // 3. Inline and borderless display KaTeX math render while currency text stays plain.
  await expect(page.locator('.answer .math-inline .katex')).toHaveCount(3);
  await expect(page.locator('.answer .math-block .katex-display')).toHaveCount(1);
  await expect(page.locator('.answer p').first()).toContainText('keep currency $5 and $10 or $5-$10 literal.');

  // 4. XSS payloads inside both KaTeX (\href{javascript:...}) and code fences stay neutralized.
  const xssAudit = await page.evaluate(() => {
    const mathBlock = document.querySelector('.answer .math-block')!;
    const blockStyle = getComputedStyle(mathBlock);
    return {
      xssFlag: (window as unknown as { __xss?: number }).__xss ?? null,
      injectedImgs: document.querySelectorAll('.answer img').length,
      jsLinks: document.querySelectorAll('.answer a[href^="javascript:"]').length,
      mathBlockBorder: blockStyle.borderTopWidth,
      mathBlockBg: blockStyle.backgroundColor,
      overflowX: document.documentElement.scrollWidth > window.innerWidth
    };
  });
  expect(xssAudit).toEqual({
    xssFlag: null,
    injectedImgs: 0,
    jsLinks: 0,
    mathBlockBorder: '0px',
    mathBlockBg: 'rgba(0, 0, 0, 0)',
    overflowX: false
  });

  // 5. Narrow 390px viewport keeps zero page overflow even with a wide display formula.
  await page.setViewportSize({ width: 390, height: 844 });
  const narrowAudit = await page.evaluate(() => {
    const mathBlock = document.querySelector('.answer .math-block')!;
    return {
      overflowX: document.documentElement.scrollWidth > window.innerWidth,
      mathScrollable: mathBlock.scrollWidth >= mathBlock.clientWidth
    };
  });
  expect(narrowAudit).toEqual({ overflowX: false, mathScrollable: true });

  // 6. Live streaming keeps unclosed `$` and `$$` as plain text until closing delimiters arrive.
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.getByRole('textbox', { name: 'Message' }).fill('Stream a formula');
  await page.getByRole('button', { name: 'Send', exact: true }).click();
  await expect(page.getByRole('button', { name: /Stop/ })).toBeVisible();

  const liveReply = page.locator('.reply').last();
  await page.evaluate(() => (window as unknown as { __pushToken: (t: string) => void }).__pushToken('Step 1: $x + '));
  await expect(liveReply).toContainText('Step 1: $x +');
  await expect(liveReply.locator('.katex')).toHaveCount(0);

  await page.evaluate(() =>
    (window as unknown as { __pushToken: (t: string) => void }).__pushToken('y = 1$\n\n$$\n\\frac{a}{b')
  );
  await expect(liveReply.locator('.math-inline .katex')).toHaveCount(1);
  await expect(liveReply.locator('.math-block')).toHaveCount(0);
  await expect(liveReply).toContainText('\\frac{a}{b');

  await page.evaluate(() => {
    const w = window as unknown as { __pushToken: (t: string) => void; __finishStream: () => void };
    w.__pushToken('}\n$$');
    w.__finishStream();
  });
  await expect(liveReply.locator('.math-block .katex-display')).toHaveCount(1);
  await expect(page.getByRole('button', { name: 'Send', exact: true })).toBeVisible();
});
