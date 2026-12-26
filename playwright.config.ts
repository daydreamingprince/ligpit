import os from 'node:os';
import path from 'node:path';
import { defineConfig, devices } from '@playwright/test';

// WebKit is not available natively on Windows, so CI runs Chromium there.
const projects = [
  { name: 'chromium', use: { ...devices['Desktop Chrome'], viewport: { width: 1200, height: 780 } } },
  ...(process.platform === 'win32'
    ? []
    : [{ name: 'webkit', use: { ...devices['Desktop Safari'], viewport: { width: 1200, height: 780 } } }]),
];

export default defineConfig({
  testDir: './e2e',
  testMatch: /.*\.e2e\.ts/,
  outputDir: path.join(os.tmpdir(), 'ligpit-e2e-results'),
  fullyParallel: true,
  forbidOnly: !!process.env.CI,
  retries: 0,
  // GitHub's Mac has three cores and would run one test at a time, in two browsers.
  ...(process.env.CI && process.platform === 'darwin' ? { workers: 2 } : {}),
  reporter: [['list']],
  use: {
    baseURL: 'http://127.0.0.1:1420',
    headless: true,
    trace: 'off',
    video: 'off',
    screenshot: 'only-on-failure',
  },
  projects,
  webServer: {
    command: 'npm run dev -- --host 127.0.0.1',
    url: 'http://127.0.0.1:1420/e2e/app.html',
    reuseExistingServer: false,
    timeout: 60_000,
  },
});
