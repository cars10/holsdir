import { defineConfig, devices } from '@playwright/test'

export default defineConfig({
  testDir: 'live',
  outputDir: 'results/live',
  // One account, and its traffic is measured.
  workers: 1,
  forbidOnly: true,
  // Never by itself: every try costs traffic.
  retries: 0,
  maxFailures: 1,
  timeout: 30 * 60_000,
  expect: { timeout: 15_000 },
  reporter: 'list',
  // No traces or screenshots: they would hold the account.
  use: { ...devices['Desktop Chrome'], screenshot: 'off', trace: 'off', actionTimeout: 15_000 },
})
