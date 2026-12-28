#!/usr/bin/env node
// Capture six deterministic desktop README screenshots from in-memory API fixtures.
// Starts an isolated Vite dev server and intercepts all /api/** traffic so localchat.db
// and external networks are never touched.

import { spawn } from 'node:child_process';
import { mkdir } from 'node:fs/promises';
import net from 'node:net';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { chromium } from '@playwright/test';
import { createScreenshotFixtures } from './screenshot-fixtures.mjs';

const scriptDir = path.dirname(fileURLToPath(import.meta.url));
const webDir = path.resolve(scriptDir, '..');
const repoRoot = path.resolve(webDir, '..');
const docsDir = path.join(repoRoot, 'docs');

/** Reserve an ephemeral local TCP port for the isolated Vite server. */
function findFreePort() {
  return new Promise((resolve, reject) => {
    const server = net.createServer();
    server.unref();
    server.on('error', reject);
    server.listen(0, '127.0.0.1', () => {
      const address = server.address();
      if (!address || typeof address === 'string') {
        server.close(() => reject(new Error('Could not resolve an ephemeral port.')));
        return;
      }
      const { port } = address;
      server.close(err => (err ? reject(err) : resolve(port)));
    });
  });
}

/** Poll the local Vite server until it responds with HTTP 200 or fails. */
async function waitForServer(url, child, timeoutMs = 20_000) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    if (child.exitCode !== null) {
      throw new Error(`Vite dev server exited early with status ${child.exitCode}.`);
    }
    try {
      const response = await fetch(url);
      if (response.ok) return;
    } catch {
      // Retry until Vite finishes starting.
    }
    await new Promise(resolve => setTimeout(resolve, 150));
  }
  throw new Error(`Timed out waiting for Vite dev server at ${url}.`);
}

/** Stop the spawned Vite process cleanly with a SIGKILL fallback. */
async function stopProcess(child) {
  if (!child || child.exitCode !== null) return;
  child.kill('SIGTERM');
  const exited = await new Promise(resolve => {
    const timer = setTimeout(() => resolve(false), 3_000);
    child.once('exit', () => {
      clearTimeout(timer);
      resolve(true);
    });
  });
  if (!exited && child.exitCode === null) {
    child.kill('SIGKILL');
  }
}

/** Launch Chromium via Playwright, falling back to installed Chrome when Chromium is absent. */
async function launchBrowser() {
  const configuredChannel = process.env.LOCALCHAT_TEST_BROWSER?.trim();
  if (configuredChannel) {
    return chromium.launch({ channel: configuredChannel });
  }
  try {
    return await chromium.launch();
  } catch (err) {
    console.warn(`Default Playwright Chromium unavailable (${err.message.split('\n')[0]}); trying Chrome channel.`);
    return chromium.launch({ channel: 'chrome' });
  }
}

/** Route all /api/** calls to deterministic in-memory fixtures and block external requests. */
async function installSeededRoutes(page, baseUrl, fixtures) {
  const settings = { ...fixtures.settings };
  const unhandledApi = [];
  let nextTicket = 1;

  await page.route('**/*', async route => {
    const request = route.request();
    const url = new URL(request.url());

    if (url.origin !== baseUrl) {
      return route.abort('blockedbyclient');
    }

    if (!url.pathname.startsWith('/api/')) {
      return route.continue();
    }

    const { pathname, searchParams } = url;
    const method = request.method();

    if (pathname === '/api/conversations' && method === 'GET') {
      return route.fulfill({ json: fixtures.conversations });
    }
    if (pathname.startsWith('/api/conversations/') && method === 'GET') {
      const convId = decodeURIComponent(pathname.slice('/api/conversations/'.length));
      const detail = fixtures.conversationDetails[convId];
      if (detail) return route.fulfill({ json: detail });
      return route.fulfill({ status: 404, body: 'Conversation not found.' });
    }
    if (pathname === '/api/prompt-presets' && method === 'GET') {
      return route.fulfill({ json: fixtures.promptPresets });
    }
    if (pathname === '/api/mcp-servers' && method === 'GET') {
      return route.fulfill({ json: fixtures.mcpServers ?? [] });
    }
    if (pathname === '/api/settings/selection-tickets' && method === 'POST') {
      return route.fulfill({ json: nextTicket++ });
    }
    if (pathname === '/api/settings') {
      if (method === 'PATCH') {
        const patch = request.postDataJSON();
        Object.assign(settings, patch);
      }
      return route.fulfill({ json: settings });
    }
    if (pathname === '/api/weights/status' && method === 'GET') {
      return route.fulfill({ json: fixtures.weightsStatus });
    }
    if (pathname === '/api/weights' && method === 'GET') {
      return route.fulfill({ json: { weights: fixtures.weights, host_memory: fixtures.hostMemory } });
    }
    if (pathname === '/api/weights/search' && method === 'GET') {
      return route.fulfill({ json: { query: searchParams.get('q') ?? '', results: fixtures.hubRepos } });
    }
    if (pathname === '/api/weights/search/files' && method === 'GET') {
      const repo = searchParams.get('repos') ?? '';
      const detail = fixtures.hubDetails[repo];
      if (detail) return route.fulfill({ json: detail });
      return route.fulfill({ status: 404, body: 'Repository details not seeded.' });
    }

    unhandledApi.push(`${method} ${pathname}`);
    return route.fulfill({ status: 404, body: `Unhandled seeded API route: ${method} ${pathname}` });
  });

  return { unhandledApi };
}

/** Wait for webfonts, clear focus rings, assert zero alert banners, and save the PNG. */
async function captureCleanPng(page, outputPath) {
  await page.evaluate(async () => {
    await document.fonts.ready;
    if (document.activeElement instanceof HTMLElement) {
      document.activeElement.blur();
    }
  });
  await page.waitForTimeout(120);

  const alertTexts = await page.locator('[role="alert"]').allInnerTexts();
  const visibleAlerts = alertTexts.map(text => text.trim()).filter(Boolean);
  if (visibleAlerts.length > 0) {
    throw new Error(`Unexpected alert banner on ${outputPath}: ${visibleAlerts.join('; ')}`);
  }

  await page.screenshot({ path: outputPath, animations: 'disabled' });
  console.log(`Saved ${path.relative(repoRoot, outputPath)}`);
}

async function main() {
  await mkdir(docsDir, { recursive: true });
  const port = await findFreePort();
  const baseUrl = `http://127.0.0.1:${port}`;
  const viteBin = path.join(webDir, 'node_modules', 'vite', 'bin', 'vite.js');
  const vite = spawn(
    process.execPath,
    [viteBin, '--host', '127.0.0.1', '--port', String(port), '--strictPort'],
    { cwd: webDir, stdio: ['ignore', 'pipe', 'pipe'] }
  );

  let viteStderr = '';
  vite.stderr.on('data', chunk => { viteStderr += chunk.toString(); });

  let browser;
  const cleanup = async () => {
    if (browser) await browser.close().catch(() => {});
    await stopProcess(vite);
  };

  process.once('SIGINT', () => { void cleanup().finally(() => process.exit(130)); });
  process.once('SIGTERM', () => { void cleanup().finally(() => process.exit(143)); });

  try {
    await waitForServer(baseUrl, vite);
    browser = await launchBrowser();
    const context = await browser.newContext({
      viewport: { width: 1440, height: 900 },
      deviceScaleFactor: 2,
      colorScheme: 'dark'
    });
    const page = await context.newPage();
    const fixtures = createScreenshotFixtures();
    const { unhandledApi } = await installSeededRoutes(page, baseUrl, fixtures);

    // 1. Everyday chat overview with collapsible thinking, Markdown table, and full composer.
    await page.goto(`${baseUrl}/chat/lisbon-trip`, { waitUntil: 'networkidle' });
    await page.locator('.reply .answer table').waitFor({ state: 'visible' });
    await page.locator('.weights-trigger', { hasText: 'Qwen4 35B A3B' }).waitFor({ state: 'visible' });
    await captureCleanPng(page, path.join(docsDir, 'localchat-chat.png'));

    // 2. Web search with cited Sources links.
    await page.goto(`${baseUrl}/chat/kyoto-blossoms`, { waitUntil: 'networkidle' });
    await page.locator('.sources-list a').first().waitFor({ state: 'visible' });
    await captureCleanPng(page, path.join(docsDir, 'localchat-web-search.png'));

    // 3. Embedded Python sandbox with automatic run disclosure expanded.
    await page.goto(`${baseUrl}/chat/monthly-savings`, { waitUntil: 'networkidle' });
    const pythonToggle = page.locator('button.auto-heading').first();
    await pythonToggle.waitFor({ state: 'visible' });
    await pythonToggle.click();
    await page.locator('.auto-body .output-body').waitFor({ state: 'visible' });
    await captureCleanPng(page, path.join(docsDir, 'localchat-python-sandbox.png'));

    // 4. Per-conversation system prompt presets popover open in composer.
    await page.goto(`${baseUrl}/chat/neighbor-note`, { waitUntil: 'networkidle' });
    const promptTrigger = page.locator('button.prompt-trigger');
    await promptTrigger.waitFor({ state: 'visible' });
    await promptTrigger.click();
    await page.locator('.prompt-popover').waitFor({ state: 'visible' });
    await captureCleanPng(page, path.join(docsDir, 'localchat-prompts.png'));

    // 5. Weights manager with local strip and expanded Hugging Face GGUF repository row.
    await page.goto(`${baseUrl}/weights`, { waitUntil: 'networkidle' });
    await page.locator('.local-box .active').waitFor({ state: 'visible' });
    const hubRow = page.locator('button.repo-head', { hasText: 'Qwen4-35B-A3B' });
    await hubRow.waitFor({ state: 'visible' });
    await hubRow.click();
    await page.locator('.qgrid .variant.hub').first().waitFor({ state: 'visible' });
    await captureCleanPng(page, path.join(docsDir, 'localchat-weights.png'));

    // 6. Settings screen covering Weights, Generation, Prompt presets, and Storage.
    await page.goto(`${baseUrl}/settings`, { waitUntil: 'networkidle' });
    await page.locator('.storage-path', { hasText: 'localchat.db' }).waitFor({ state: 'visible' });
    await page.locator('.preset-row-btn').first().waitFor({ state: 'visible' });
    const settingsHeight = await page.evaluate(() => {
      const pageEl = document.querySelector('.page');
      return pageEl ? Math.ceil(pageEl.scrollHeight) : 900;
    });
    await page.setViewportSize({ width: 1440, height: Math.max(900, settingsHeight) });
    await captureCleanPng(page, path.join(docsDir, 'localchat-settings.png'));

    if (unhandledApi.length > 0) {
      throw new Error(`Unhandled seeded API requests: ${unhandledApi.join(', ')}`);
    }
  } catch (err) {
    if (viteStderr.trim()) {
      console.error('Vite stderr:\n' + viteStderr.trim());
    }
    throw err;
  } finally {
    await cleanup();
  }
}

await main();
