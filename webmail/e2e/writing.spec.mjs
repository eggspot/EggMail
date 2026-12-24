import { expect, test } from './support/fixtures.mjs';

const textOf = ({ data }) =>
  data.replace(/=\r\n/g, '').replace(/^[A-Za-z0-9+/=\r\n]{40,}$/gm, (block) => Buffer.from(block, 'base64').toString('utf8'));

test('a new message goes out with its file, and Sent shows that it was delivered', async ({ page, texts, office, mail }) => {
  test.slow();
  await mail.open();
  const to = `anna@${office.recipientDomain}`;
  const composer = await mail.compose({ to, subject: 'Catalogue 2027', text: 'Dear Anna' });
  await composer.locator('input[type=file]:not([accept])').setInputFiles({ name: 'catalogue.txt', mimeType: 'text/plain', buffer: Buffer.from('cups, bowls') });
  await expect(composer.getByText('catalogue.txt')).toBeVisible();
  await mail.send();
  await expect(page.getByText(texts.outgoing.sent)).toBeVisible();

  await expect.poll(() => office.received('Catalogue 2027'), { timeout: 60_000 }).toBeTruthy();
  const sent = office.received('Catalogue 2027');
  expect(sent.to).toEqual([to]);
  expect(textOf(sent)).toContain('Dear Anna');
  expect(sent.data).toContain('catalogue.txt');
  expect(sent.data).toMatch(new RegExp(`^DKIM-Signature:[^]*?\\bd=${office.domain.name.replaceAll('.', '\\.')};`, 'm'));

  await mail.open('sent');
  await mail.read('Catalogue 2027');
  await page.getByRole('button', { name: texts.reader.to(to) }).click();
  await expect(page.getByText(to).last()).toBeVisible();
});

test('sending can be taken back for a moment', async ({ page, texts, office, mail }) => {
  await mail.open();
  await mail.compose({ to: `anna@${office.recipientDomain}`, subject: 'Too early', text: 'Wait' });
  await mail.send();
  await page.getByRole('button', { name: texts.undo }).click();
  await expect(mail.composer.getByLabel(texts.composer.subject, { exact: true })).toHaveValue('Too early');
  await page.waitForTimeout(7_000);
  expect(office.received('Too early')).toBeUndefined();
});

test('an answer quotes the message and stays in its conversation', async ({ page, texts, office, mailbox, mail }) => {
  test.slow();
  await office.receive(mailbox, {
    from: `Anna <anna@${office.recipientDomain}>`,
    subject: 'Is the shop open?',
    html: '<p>Is it <b>open</b> on Sunday?</p>',
  });
  await mail.open();
  await mail.read('Is the shop open?');
  await page.getByRole('button', { name: texts.reader.reply, exact: true }).filter({ visible: true }).first().click();
  await mail.composer.getByRole('textbox', { name: texts.composer.message }).click();
  await page.keyboard.type('Yes, from ten.');
  await mail.send();
  await expect.poll(() => office.received('Re: Is the shop open?'), { timeout: 60_000 }).toBeTruthy();
  const answer = office.received('Re: Is the shop open?');
  expect(answer.data).toMatch(/^In-Reply-To: </m);
  expect(textOf(answer)).toContain('Yes, from ten.');
  expect(textOf(answer)).toContain('on Sunday?');
  await expect(mail.frameOf('Lan Phạm').getByText('Yes, from ten.')).toBeVisible();
});

test('a draft is kept and goes on after the page was closed', async ({ page, texts, mail }) => {
  await mail.open();
  const composer = await mail.compose({ to: 'someone@example.com', subject: 'Later', text: 'First half' });
  await expect(composer.getByRole('status')).toBeVisible();
  await composer.getByRole('button', { name: texts.composer.closeAndKeep }).filter({ visible: true }).click();
  await mail.open('drafts');
  await mail.row('Later').click();
  await expect(mail.composer.getByText('First half')).toBeVisible();
  await mail.composer.getByRole('textbox', { name: texts.composer.message }).press('Control+End');
  await page.keyboard.type(', second half');
  await expect(mail.composer.getByText('First half, second half')).toBeVisible();
});

test('a refused address is reported in the conversation', async ({ page, texts, office, mail }) => {
  test.slow();
  await mail.open();
  await mail.compose({ to: `reject@${office.recipientDomain}`, subject: 'Nobody there', text: 'Hello?' });
  const isSent = page.waitForResponse((response) => response.request().method() === 'POST' && response.url().endsWith('/send'));
  await mail.send();
  expect((await isSent).status()).toBeLessThan(300);
  await mail.open('sent');
  await mail.read('Nobody there');
  await expect(page.getByText(texts.reader.failedText).first()).toBeVisible({ timeout: 60_000 });
});

test('a mail link opens the composer', async ({ page, texts, mail }) => {
  await page.goto(`/mail/?compose=${encodeURIComponent('mailto:anna@example.com?subject=From%20a%20link&body=Hello')}`);
  await expect(mail.composer.getByLabel(texts.composer.subject, { exact: true })).toHaveValue('From a link');
  await expect(mail.composer.getByText('Hello')).toBeVisible();
});
