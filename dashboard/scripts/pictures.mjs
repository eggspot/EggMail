#!/usr/bin/env node
import { mkdir } from 'node:fs/promises';
import { join, resolve } from 'node:path';
import { chromium, devices } from '@playwright/test';
import { createMockServer } from '../mock/app.mjs';

const LOOKS = [
  { device: 'desktop', theme: 'light' },
  { device: 'desktop', theme: 'dark' },
  { device: 'phone', theme: 'light' },
];
const SCREENS = {
  desktop: { ...devices['Desktop Chrome'], viewport: { width: 1440, height: 900 } },
  phone: devices['Pixel 7'],
};
const PAGES = ['people', 'groups', 'mail-rules', 'protection', 'quarantine', 'sign-in', 'compliance', 'audit', 'domains', 'account'];
const PEOPLE = 'Bao Tran, bao@example.com\nLan Pham, lan@example.com\nHoa Le, hoa@nowhere.test';

const directory = resolve(process.argv[2] ?? 'pictures');
await mkdir(directory, { recursive: true });
const mock = await createMockServer({ quiet: true });
const baseURL = `http://127.0.0.1:${await mock.listen(0)}`;
const browser = await chromium.launch();

async function picturesOf({ device, theme }) {
  const context = await browser.newContext({ ...SCREENS[device], baseURL, colorScheme: theme });
  const page = await context.newPage();
  const take = async (name) => {
    await page.evaluate(() => document.fonts.ready);
    await page.waitForTimeout(400);
    await page.screenshot({ path: join(directory, `${name}.${device}.${theme}.png`), animations: 'disabled', fullPage: true });
  };
  await page.goto('/');
  await page.getByLabel('User').fill('tenant');
  await page.getByLabel('Password').fill('eggmail');
  await page.getByRole('button', { name: 'Sign in' }).click();
  await page.getByLabel('Password').waitFor({ state: 'detached' });
  for (const name of PAGES) {
    await page.goto(`/${name}`);
    await page.waitForLoadState('networkidle', { timeout: 2_000 }).catch(() => undefined);
    await take(name);
  }
  await page.goto('/people');
  await page.getByLabel('One person in each line').fill(PEOPLE);
  await page.getByRole('button', { name: 'Add 3 people' }).click();
  await page.getByRole('table', { name: 'First passwords' }).waitFor();
  await take('several-people');
  await context.close();
}

try {
  for (const look of LOOKS) {
    mock.state.reset();
    await picturesOf(look);
  }
} finally {
  await browser.close();
  await mock.close();
}
