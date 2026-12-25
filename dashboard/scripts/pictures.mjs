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
const PAGES = [
  'people', 'groups', 'mailboxes', 'domains', 'sign-in', 'protection', 'mail-rules', 'quarantine', 'compliance', 'audit', 'messages',
  'statistics', 'suppressions', 'send', 'credentials', 'webhooks', 'usage', 'settings', 'account',
];
const SERVER_PAGES = ['status', 'certificates', 'storage', 'tenants', 'users', 'usage', 'sending-addresses', 'relay-routes', 'tls-policies', 'api-keys', 'audit'];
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
  const open = async (path) => {
    await page.goto(path);
    await page.waitForLoadState('networkidle', { timeout: 2_000 }).catch(() => undefined);
  };
  const signIn = async (user) => {
    await page.getByLabel('User').fill(user);
    await page.getByLabel('Password').fill('eggmail');
    await page.getByRole('button', { name: 'Sign in' }).click();
    await page.getByLabel('Password').waitFor({ state: 'detached' });
  };
  await open('/');
  await take('login');
  await signIn('tenant');
  await open('/');
  await take('overview');
  for (const name of PAGES) {
    await open(`/${name}`);
    await take(name);
  }
  await open('/people');
  await page.getByRole('button', { name: /^Actions for / }).nth(1).click();
  await take('people-actions');
  await page.keyboard.press('Escape');
  await page.getByRole('button', { name: 'Add people' }).first().click();
  await take('add-person');
  await page.getByRole('tab', { name: 'Several from a list or a file' }).click();
  await page.getByLabel('One person in each line').fill(PEOPLE);
  await page.getByRole('button', { name: 'Add 3 people' }).click();
  await page.getByRole('table', { name: 'First passwords' }).waitFor();
  await take('several-people');
  await open('/domains');
  await page.getByRole('main').getByRole('row').getByRole('link').first().click();
  await page.getByRole('table', { name: 'DNS records to publish' }).waitFor();
  await take('domain');
  if (device === 'phone') {
    await page.getByRole('button', { name: 'Menu' }).click();
    await take('drawer');
  }
  await context.clearCookies();
  await open('/');
  await signIn('admin');
  await open('/');
  await take('operator-overview');
  for (const name of SERVER_PAGES) {
    await open(`/admin/${name}`);
    await take(`server-${name}`);
  }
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
