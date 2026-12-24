import { expect, test } from './support/fixtures.mjs';

test('the pages and the message frames carry their policies', async ({ stack }) => {
  const shell = await fetch(`${stack.baseURL}/mail/`);
  const policy = shell.headers.get('content-security-policy');
  expect(policy).toContain("script-src 'self'");
  expect(policy).toContain("frame-ancestors 'none'");
  expect(policy).not.toMatch(/unsafe-inline|unsafe-eval/);
  const deep = await fetch(`${stack.baseURL}/mail/settings/apps`);
  expect(deep.headers.get('content-security-policy')).toBe(policy);
  expect(await deep.text()).toBe(await shell.text());

  const frame = await fetch(`${stack.baseURL}/mail/frames/message.html`);
  expect(frame.headers.get('content-security-policy')).toContain("default-src 'none'");
  expect(frame.headers.get('content-security-policy')).not.toContain('https:');
  expect(frame.headers.get('x-frame-options')).toBe('SAMEORIGIN');
  const missing = await fetch(`${stack.baseURL}/mail/assets/missing.js`);
  expect(missing.status).toBe(404);
});

test('every page renders without an error, and nothing is wider than the screen', async ({ page, texts, office, mailbox, mail }) => {
  await office.receive(mailbox, { subject: 'A message to look at', html: '<p>Hello <b>Lan</b></p>' });
  await mail.open();
  await mail.read('A message to look at');
  const { settings, choose } = texts;
  const pages = [
    ...['sent', 'drafts', 'archive', 'spam', 'trash', 'flagged', 'approvals'].map((view) => [`${mailbox.id}/${view}`, null]),
    [`${mailbox.id}/search?q=message`, null],
    ...['general', 'security', 'signature', 'templates', 'labels', 'rules', 'away', 'senders', 'apps', 'import', 'ai'].map((tab) => [
      `settings/${tab}`,
      settings.tabs[tab],
    ]),
    [`${mailbox.id}/held`, texts.held.title],
    ['contacts', texts.contacts.tabs.own],
    ['calendar?show=week&date=2027-01-04', '2027'],
    ['calendar?show=month&date=2027-01-04', '2027'],
    ['calendar?show=day&date=2027-01-04', '2027'],
    ['choose', choose.title],
    ['connect-ai?client_id=unknown', texts.ai.consent.problemTitle],
  ];
  for (const [path, heading] of pages) {
    await page.goto(`/mail/${path}`);
    const isExact = heading !== '2027';
    const shown = heading ? page.getByRole('heading', { name: heading, exact: isExact }).first() : page.getByRole('region', { name: texts.list.label });
    await expect(shown, path).toBeVisible();
    const overflow = await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth);
    expect(overflow, path).toBeLessThanOrEqual(0);
    const isSqueezed = await page.evaluate(() => [...document.querySelectorAll('main')].some((main) => window.innerWidth <= 760 && main.offsetWidth > 0 && main.offsetWidth < window.innerWidth / 3));
    expect(isSqueezed, `${path} is squeezed`).toBe(false);
    const { height } = await shown.boundingBox();
    expect(height, path).toBeGreaterThan(0);
  }
});

test('the theme and the language follow the device until the person chooses', async ({ page, texts, locale, colorScheme, mail }) => {
  await mail.open();
  const schemeOf = () => page.evaluate(() => getComputedStyle(document.documentElement).colorScheme);
  expect(await schemeOf()).toBe(colorScheme);
  expect(await page.evaluate(() => document.documentElement.lang)).toBe(locale.slice(0, 2));
  await page.goto('/mail/settings/general');
  const other = colorScheme === 'dark' ? 'light' : 'dark';
  await page.getByLabel(texts.general.theme).selectOption(other);
  expect(await schemeOf()).toBe(other);
  const language = locale.startsWith('vi') ? 'en' : 'vi';
  await page.getByLabel(texts.general.language).selectOption(language);
  await page.reload();
  await expect(page.locator('html')).toHaveAttribute('lang', language);
  expect(await schemeOf()).toBe(other);
});
