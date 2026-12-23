import { defineConfig, devices } from '@playwright/test';

const desktop = { ...devices['Desktop Chrome'], viewport: { width: 1440, height: 900 } };
const phone = devices['Pixel 7'];

export default defineConfig({
  testDir: './e2e',
  testMatch: '**/*.spec.mjs',
  fullyParallel: false,
  workers: 1,
  retries: 0,
  maxFailures: process.env.CI ? 15 : 0,
  globalSetup: './e2e/global-setup.mjs',
  forbidOnly: !!process.env.CI,
  timeout: 90_000,
  expect: { timeout: 15_000 },
  reporter: [['list']],
  outputDir: 'e2e-results',
  use: {
    trace: 'retain-on-failure',
    screenshot: 'only-on-failure',
    actionTimeout: 15_000,
    navigationTimeout: 30_000,
  },
  projects: [
    { name: 'desktop-light-en', use: { ...desktop, locale: 'en-GB', colorScheme: 'light' } },
    { name: 'phone-dark-vi', use: { ...phone, locale: 'vi-VN', colorScheme: 'dark' } },
    { name: 'desktop-dark-vi', use: { ...desktop, locale: 'vi-VN', colorScheme: 'dark' }, testMatch: '**/pages.spec.mjs' },
    { name: 'phone-light-en', use: { ...phone, locale: 'en-GB', colorScheme: 'light' }, testMatch: '**/pages.spec.mjs' },
  ],
});
