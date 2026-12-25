import { createHmac } from 'node:crypto';
import { PASSWORD, expect, test } from './support/fixtures.mjs';

const ALPHABET = 'ABCDEFGHIJKLMNOPQRSTUVWXYZ234567';
const STEP_MS = 30_000;

function codeOf(secret, stepsAhead = 0) {
  const bits = [...secret.replace(/\s/g, '')].map((letter) => ALPHABET.indexOf(letter).toString(2).padStart(5, '0')).join('');
  const key = Buffer.from(bits.match(/.{8}/g).map((byte) => Number.parseInt(byte, 2)));
  const counter = Buffer.alloc(8);
  counter.writeBigUInt64BE(BigInt(Math.floor(Date.now() / STEP_MS) + stepsAhead));
  const digest = createHmac('sha1', key).update(counter).digest();
  const offset = digest[19] & 0x0f;
  return String((digest.readUInt32BE(offset) & 0x7fffffff) % 1_000_000).padStart(6, '0');
}

test('an authenticator app is asked for at the next sign-in', async ({ page, texts, mail, person, mailbox, baseURL }) => {
  await mail.open();
  await page.goto('/mail/settings/security');
  const { security, secondStep, signIn } = texts;
  await page.getByRole('button', { name: security.addApp, exact: true }).click();
  const setup = page.getByRole('dialog');
  const secret = await setup.locator('.secret code').textContent();
  await setup.getByLabel(security.codeShown).fill(codeOf(secret));
  await setup.getByLabel(security.yourPassword, { exact: true }).fill(PASSWORD);
  await setup.getByRole('button', { name: security.turnOn, exact: true }).click();
  await expect(page.getByText(security.recoveryText)).toBeVisible();
  const [recoveryCode] = (await page.locator('.recovery-codes').textContent()).split('\n');
  await page.getByRole('button', { name: security.savedCodes }).click();

  const signInAgain = async () => {
    await page.goto('/mail/settings/general');
    await page.getByRole('button', { name: signIn.signOut, exact: true }).filter({ visible: true }).last().click();
    await page.getByLabel(signIn.user).fill(person.userName);
    await page.getByLabel(signIn.password, { exact: true }).fill(PASSWORD);
    await page.getByRole('button', { name: signIn.submit, exact: true }).click();
    await expect(page.getByRole('heading', { name: secondStep.title, exact: true })).toBeVisible();
    expect((await page.request.get('/api/v1/me')).status()).toBe(401);
  };
  await signInAgain();
  await page.getByLabel(secondStep.code).fill(codeOf(secret, 1));
  await page.getByRole('button', { name: signIn.submit, exact: true }).click();
  await expect(page).toHaveURL(`${baseURL}/mail/${mailbox.id}/inbox`);

  await signInAgain();
  await page.getByRole('button', { name: secondStep.useRecovery }).click();
  await page.getByLabel(secondStep.recoveryCode, { exact: true }).fill(recoveryCode);
  await page.getByRole('button', { name: signIn.submit, exact: true }).click();
  await expect(page).toHaveURL(`${baseURL}/mail/${mailbox.id}/inbox`);
});

test('a rule flags new mail, and a snoozed conversation leaves the inbox', async ({ page, texts, office, mailbox, mail }) => {
  await mail.open();
  await page.goto('/mail/settings/rules');
  const { rules, later } = texts;
  await page.getByRole('button', { name: rules.create, exact: true }).click();
  const form = page.getByRole('dialog');
  await form.getByLabel(rules.name, { exact: true }).fill('Invoices');
  await form.getByRole('combobox', { name: rules.look, exact: true }).selectOption('subject');
  await form.getByLabel(rules.text, { exact: true }).fill('invoice');
  await form.getByRole('combobox', { name: rules.deed, exact: true }).selectOption('flag');
  await form.getByRole('button', { name: texts.save, exact: true }).click();
  await expect(page.getByText('Invoices', { exact: true })).toBeVisible();

  await office.receive(mailbox, { subject: 'Your invoice of March' });
  await mail.open('flagged');
  await expect(mail.row('Your invoice of March')).toBeVisible();
  await mail.read('Your invoice of March');
  await mail.action(later.snooze).click();
  await page.getByRole('menuitem', { name: later.choices.tomorrow }).click();
  await expect(page.getByRole('button', { name: texts.undo, exact: true })).toBeVisible();
  await mail.open();
  await expect(page.getByText(texts.list.empty.inbox.title)).toBeVisible();
  await mail.open('snoozed');
  await expect(mail.row('Your invoice of March')).toBeVisible();
});

test('an event is made and the people in it are invited', async ({ page, texts, office, mail }) => {
  await mail.open();
  await page.goto('/mail/calendar?show=day&date=2027-03-01');
  const { calendar, composer } = texts;
  await page.getByRole('button', { name: calendar.newEvent, exact: true }).filter({ visible: true }).first().click();
  const form = page.getByRole('dialog');
  await form.getByLabel(calendar.summary, { exact: true }).fill('Kiln visit');
  await form.getByLabel(calendar.startTime, { exact: true }).selectOption('09:00');
  await form.getByLabel(calendar.endTime, { exact: true }).selectOption('10:00');
  const people = form.getByRole('combobox', { name: `${calendar.people}: ${composer.addRecipient}` });
  await people.fill(`anna@${office.recipientDomain}`);
  await people.press('Enter');
  await form.getByRole('button', { name: calendar.saveAndInvite }).click();
  await expect(form).toBeHidden();
  await expect(page.getByRole('button', { name: /Kiln visit/ })).toBeVisible();
  const isInvitation = ({ data }) => data.includes('text/calendar') && data.includes('method=REQUEST');
  await expect.poll(() => office.stack.sink.received.some(isInvitation), { timeout: 60_000 }).toBe(true);
});

test('a contact is saved and suggested while writing', async ({ page, texts, mail }) => {
  await mail.open();
  await page.goto('/mail/contacts');
  const { contacts, composer, compose } = texts;
  await page.getByRole('button', { name: contacts.create, exact: true }).filter({ visible: true }).first().click();
  const form = page.getByRole('dialog');
  await form.getByLabel(contacts.name, { exact: true }).fill('Zoë Kiln');
  await form.getByLabel(contacts.emails, { exact: true }).fill('zoe@example.com');
  await form.getByRole('button', { name: texts.save, exact: true }).click();
  await expect(page.getByRole('heading', { name: 'Zoë Kiln' })).toBeVisible();
  await mail.open();
  await page.getByRole('button', { name: compose, exact: true }).filter({ visible: true }).first().click();
  await mail.composer.getByRole('combobox', { name: `${composer.to}: ${composer.addRecipient}` }).fill('zoë');
  await expect(page.getByRole('option', { name: /zoe@example\.com/ })).toBeVisible();
});
