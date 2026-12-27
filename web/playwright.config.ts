// Run route tests against the local app or an explicitly supplied embedded build.
import { defineConfig } from '@playwright/test';

const baseURL = process.env.LOCALCHAT_TEST_URL ?? 'http://127.0.0.1:4179';
export default defineConfig({
  testDir: './e2e',
  outputDir: '../target/playwright-results',
  use: { baseURL, channel: process.env.LOCALCHAT_TEST_BROWSER },
  webServer: process.env.LOCALCHAT_TEST_URL ? undefined : {
    command: 'vite --host 127.0.0.1 --port 4179 --strictPort',
    url: baseURL
  }
});
