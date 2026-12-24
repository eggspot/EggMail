#!/usr/bin/env node
import { mkdir } from 'node:fs/promises';
import { join, resolve } from 'node:path';
import { chromium, devices } from '@playwright/test';
import { MockApp } from '../mock/app.mjs';
import { en } from '../src/i18n/en.ts';
import { vi } from '../src/i18n/vi.ts';

const CONVERSATION = 'Photos for the Lyon pop-up';
const AI_DRAFT = 'Question about shipping to Osaka';
const LOOKS = [
  { device: 'desktop', theme: 'light', texts: en, locale: 'en-GB' },
  { device: 'desktop', theme: 'dark', texts: vi, locale: 'vi-VN' },
  { device: 'tablet', theme: 'light', texts: vi, locale: 'vi-VN' },
  { device: 'phone', theme: 'light', texts: en, locale: 'en-GB' },
  { device: 'phone', theme: 'dark', texts: vi, locale: 'vi-VN' },
];
const SETTINGS = ['general', 'security', 'signature', 'templates', 'labels', 'rules', 'away', 'senders', 'apps', 'import', 'ai', 'servers'];
const SCREENS = {
  desktop: { ...devices['Desktop Chrome'], viewport: { width: 1440, height: 900 } },
  tablet: { ...devices['Desktop Chrome'], viewport: { width: 1024, height: 768 } },
  phone: devices['Pixel 7'],
};

const directory = resolve(process.argv[2] ?? 'pictures');
await mkdir(directory, { recursive: true });
const mock = new MockApp();
const baseURL = `http://127.0.0.1:${await mock.listen(0, '127.0.0.1')}`;
const mailbox = mock.state.mailboxes.find(({ address }) => address.startsWith('lan@'));
const browser = await chromium.launch();

async function picturesOf({ device, theme, texts, locale }) {
  const context = await browser.newContext({ ...SCREENS[device], baseURL, locale, colorScheme: theme });
  const page = await context.newPage();
  const take = async (name) => {
    await page.evaluate(() => document.fonts.ready);
    await page.waitForTimeout(400);
    await page.screenshot({ path: join(directory, `${name}.${device}.${theme}.png`), animations: 'disabled' });
  };
  const goTo = async (path) => {
    await page.goto(`/mail/${path}`);
    await page.waitForLoadState('networkidle', { timeout: 2_000 }).catch(() => undefined);
  };
  const visibleButton = (name) => page.getByRole('button', { name, exact: true }).filter({ visible: true }).first();
  const composer = page.getByRole('textbox', { name: texts.composer.message });

  await goTo('');
  await page.getByLabel(texts.signIn.user).waitFor();
  await take('sign-in');
  await page.getByLabel(texts.signIn.user).fill('lan');
  await page.getByLabel(texts.signIn.password, { exact: true }).fill('eggmail-demo');
  await visibleButton(texts.signIn.submit).click();
  await page.getByLabel(texts.signIn.user).waitFor({ state: 'detached' });

  await goTo(`${mailbox.id}/inbox`);
  await take('inbox');
  await page.getByRole('link', { name: CONVERSATION }).first().click();
  await page.getByRole('heading', { level: 1, name: CONVERSATION }).waitFor();
  await take('conversation');
  await visibleButton(texts.reader.reply).click();
  await composer.waitFor();
  await take('answer');

  await goTo(`${mailbox.id}/approvals`);
  await page.getByRole('link', { name: AI_DRAFT }).first().click();
  await page.getByRole('heading', { level: 1, name: AI_DRAFT }).waitFor();
  await take('approval');

  await goTo(`${mailbox.id}/inbox`);
  if (device === 'phone') {
    await visibleButton(texts.menu.open).click();
    await take('drawer');
    await goTo(`${mailbox.id}/inbox`);
  } else {
    await page.getByRole('checkbox', { name: texts.list.select }).nth(1).check({ force: true });
    await page.getByRole('checkbox', { name: texts.list.select }).nth(3).check({ force: true });
    await take('selecting');
    await goTo(`${mailbox.id}/inbox`);
    await visibleButton(texts.menu.shortcuts).click();
    await take('shortcuts');
    await goTo(`${mailbox.id}/inbox`);
  }

  await visibleButton(texts.compose).click();
  await composer.click();
  await page.keyboard.press('Control+Home');
  await page.keyboard.type('Bonjour Camille,');
  await take('new-message');

  const pages = {
    search: `${mailbox.id}/search?q=${encodeURIComponent('gốm')}`,
    'nothing-found': `${mailbox.id}/search?q=zzzz`,
    drafts: `${mailbox.id}/drafts`,
    approvals: `${mailbox.id}/approvals`,
    spam: `${mailbox.id}/spam`,
    held: `${mailbox.id}/held`,
    contacts: 'contacts',
    'calendar-week': 'calendar?show=week',
    'calendar-month': 'calendar?show=month',
    'calendar-day': 'calendar?show=day',
    choose: 'choose',
    'connect-ai': 'connect-ai?client_id=known',
    'connect-server': 'connect-server?code=BCDF-GHJK',
    ...Object.fromEntries(SETTINGS.map((tab) => [`settings-${tab}`, `settings/${tab}`])),
  };
  for (const [name, path] of Object.entries(pages)) {
    await goTo(path);
    await take(name);
  }

  await goTo('settings/rules');
  await visibleButton(texts.rules.create).click();
  await take('new-rule');
  await goTo('calendar?show=week');
  await visibleButton(texts.calendar.newEvent).click();
  await take('new-event');
  await goTo('contacts');
  await page.getByRole('link', { name: /Nguyễn Hoàng Minh/ }).click();
  await take('contact');
  await visibleButton(texts.contacts.change('Nguyễn Hoàng Minh')).click();
  await take('change-contact');
  await goTo(`calendar?q=${encodeURIComponent('họp')}`);
  await take('calendar-search');
  await goTo('calendar?show=week');
  if (device === 'phone') {
    await visibleButton(texts.menu.open).click();
    await take('calendar-drawer');
  }
  await visibleButton(texts.calendar.editCalendar(mock.state.calendars[0].name)).click();
  await take('own-calendar');
  await visibleButton(texts.sharing.share).click();
  await take('sharing');
  await context.close();
}

try {
  await Promise.all(LOOKS.map(picturesOf));
} finally {
  await browser.close();
  await mock.close();
}
