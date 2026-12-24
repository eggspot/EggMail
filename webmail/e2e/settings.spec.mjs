import tls from 'node:tls';
import { expect, test } from './support/fixtures.mjs';

function imapSignIn(port, address, password) {
  return new Promise((resolve, reject) => {
    const socket = tls.connect({ host: '127.0.0.1', port, rejectUnauthorized: false });
    let received = '';
    socket.setEncoding('utf8');
    socket.on('error', reject);
    socket.on('data', (chunk) => {
      const isGreeting = !received.includes('\r\n');
      received += chunk;
      if (isGreeting) socket.write(`a1 LOGIN "${address}" "${password}"\r\n`);
      const answer = /^a1 (\w+)/m.exec(received);
      if (!answer) return;
      socket.destroy();
      resolve(answer[1]);
    });
  });
}

test('an app password opens the mailbox in a mail app until it is revoked', async ({ page, texts, stack, mailbox, mail }) => {
  await mail.open();
  await page.goto('/mail/settings/apps');
  const { apps } = texts;
  await page.getByRole('button', { name: apps.create, exact: true }).click();
  await page.getByLabel(apps.name).fill('Thunderbird');
  await page.getByRole('dialog').getByRole('button', { name: apps.make, exact: true }).click();
  await expect(page.getByText(apps.ready('Thunderbird'))).toBeVisible();
  const password = await page.getByText(/^\w{4}(?:-\w{4}){4}$/).textContent();
  expect(await imapSignIn(stack.ports.imap, mailbox.address, password)).toBe('OK');

  await page.getByRole('button', { name: apps.revoke, exact: true }).click();
  await page.getByRole('alertdialog').getByRole('button', { name: apps.revoke, exact: true }).click();
  await expect(page.getByText(apps.none)).toBeVisible();
  expect(await imapSignIn(stack.ports.imap, mailbox.address, password)).toBe('NO');
});

test('a signature is added to new messages', async ({ page, texts, mail }) => {
  await mail.open();
  await page.goto('/mail/settings/signature');
  await page.getByRole('textbox', { name: texts.signature.label }).click();
  await page.keyboard.type('Lan Phạm, Gốm Mộc');
  await page.getByRole('button', { name: texts.signature.save }).click();
  await expect(page.getByText(texts.saved, { exact: true })).toBeVisible();
  await mail.open();
  const composer = await mail.compose({ to: 'anna@example.com', subject: 'Hello', text: 'Dear Anna' });
  await expect(composer.locator('.eggmail-signature')).toHaveText('Lan Phạm, Gốm Mộc');
});

test('an mbox file is imported', async ({ page, texts, mail }) => {
  const message = (subject) =>
    `From anna@example.com Thu Oct  1 08:00:00 2026\r\nFrom: Anna <anna@example.com>\r\nTo: lan@example.com\r\nSubject: ${subject}\r\n` +
    `Date: Thu, 1 Oct 2026 08:00:00 +0000\r\nMessage-ID: <${subject}@example.com>\r\nX-Gmail-Labels: Inbox\r\n\r\nOld mail\r\n\r\n`;
  await mail.open();
  await page.goto('/mail/settings/import');
  await page.getByRole('button', { name: new RegExp(texts.imports.sources.files.title) }).first().click();
  const file = { name: 'Takeout.mbox', mimeType: 'application/mbox', buffer: Buffer.from(message('kiln-one') + message('kiln-two')) };
  await page.getByRole('dialog').locator('input[type=file]').setInputFiles(file);
  await expect(page.getByText(texts.imports.states.completed).first()).toBeVisible({ timeout: 60_000 });
  await mail.open();
  await expect(mail.row('kiln-one')).toBeVisible();
  await expect(mail.row('kiln-two')).toBeVisible();
});

test('a message of an AI waits until the person sends it', async ({ page, texts, office, stack, mailbox, mail }) => {
  test.slow();
  await mail.open();
  await page.goto('/mail/settings/ai');
  const { ai, approval } = texts;
  await page.getByRole('button', { name: ai.createKey, exact: true }).click();
  const dialog = page.getByRole('dialog');
  await dialog.getByLabel(ai.grant.name, { exact: true }).fill('Assistant');
  await dialog.getByLabel(ai.grant.withApproval).check();
  await dialog.getByLabel(ai.grant.anyone).check();
  await dialog.getByRole('button', { name: ai.createKey, exact: true }).click();
  await expect(page.getByText(ai.keyReady('Assistant'))).toBeVisible();
  const key = await page.getByText(/^egmk_/).textContent();

  const written = stack.runAsAnyone(
    ['mail', 'send', '--to', `anna@${office.recipientDomain}`, '--subject', 'Shipping to Osaka', '--text', 'It leaves on Monday.', '--json'],
    { EGGMAIL_AGENT_KEY: key, EGGMAIL_SERVER: stack.baseURL },
  );
  expect(written.status, written.output).toBe(0);
  expect(office.received('Shipping to Osaka')).toBeUndefined();

  await page.goto(`/mail/${mailbox.id}/approvals`);
  await mail.row('Shipping to Osaka').click();
  const card = page.getByRole('region', { name: approval.label });
  await expect(card.getByText(approval.by('Assistant'))).toBeVisible();
  await card.getByRole('button', { name: approval.send }).click();
  await expect(page.getByText(approval.sent)).toBeVisible();
  await expect.poll(() => office.received('Shipping to Osaka'), { timeout: 60_000 }).toBeTruthy();
});
