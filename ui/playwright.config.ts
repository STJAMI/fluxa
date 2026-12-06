import { defineConfig, devices } from '@playwright/test';

const isPreview = process.env.VITE_PREVIEW === 'true';
const port = isPreview ? 4173 : 5173;

export default defineConfig({
  testDir: './e2e',
  fullyParallel: true,
  forbidOnly: !!process.env.CI,
  retries: 0,
  workers: 1,
  reporter: 'list',
  use: {
    baseURL: `http://localhost:${port}`,
    trace: 'retain-on-failure',
  },
  projects: [
    {
      name: 'chromium',
      use: { ...devices['Desktop Chrome'], trace: 'retain-on-failure' },
      testIgnore: '**/benchmark.spec.ts',
    },
    {
      name: 'benchmark',
      use: { ...devices['Desktop Chrome'], trace: 'off' },
      testMatch: '**/benchmark.spec.ts',
    },
  ],
  webServer: {
    command: isPreview ? 'npm run preview -- --port 4173' : 'npm run dev',
    url: `http://localhost:${port}`,
    reuseExistingServer: !process.env.CI,
    timeout: 30000,
  },
});
