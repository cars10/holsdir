import { defineConfig, devices } from '@playwright/test'

const LONG = /(setup|restart)\.spec\.ts/

export default defineConfig({
  testDir: 'tests',
  // Below the mounted folder, which Playwright can't empty by deleting it.
  outputDir: 'results/traces',
  // Every test has its own server, so all of them can run at once.
  // They mostly wait, so they don't need a core each.
  fullyParallel: true,
  workers: '75%',
  forbidOnly: true,
  timeout: 60_000,
  expect: { timeout: 10_000 },
  reporter: 'list',
  // The longest ones first, or they run on alone at the end.
  projects: [
    { name: 'long', testMatch: LONG },
    { name: 'rest', testIgnore: LONG },
  ],
  use: {
    ...devices['Desktop Chrome'],
    screenshot: 'only-on-failure',
    trace: 'retain-on-failure',
  },
})
