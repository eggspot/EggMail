import { expect, test } from './support/fixtures.mjs';

test('mail arrives by itself, is read, archived and brought back', async ({ page, texts, office, mailbox, mail }) => {
  await mail.open();
  await expect(page.getByText(texts.list.empty.inbox.title)).toBeVisible();
  await office.receive(mailbox, { subject: 'Wholesale order for March', text: 'We would like 200 cups.' });
  const row = mail.row('Wholesale order for March');
  await expect(row).toBeVisible();
  await expect(page).toHaveTitle(/1/);

  await mail.read('Wholesale order for March');
  await expect(page.getByText('We would like 200 cups.', { exact: true }).last()).toBeVisible();
  await expect(page).not.toHaveTitle(/\(1\)/);

  await mail.action(texts.actions.archive).click();
  await expect(page.getByText(texts.list.empty.inbox.title)).toBeVisible();
  await page.getByRole('button', { name: texts.undo }).click();
  await expect(row).toBeVisible();
});

test('a conversation stays unread, is flagged and found again', async ({ page, texts, office, mailbox, mail }) => {
  await office.receive(mailbox, { subject: 'Báo giá men gốm', text: 'Kính gửi chị Lan' });
  await mail.open();
  await mail.read('Báo giá men gốm');
  await mail.action(texts.actions.flag).click();
  await mail.action(texts.actions.unread).click();
  await expect(page.getByRole('link', { name: new RegExp(`${texts.list.unread}.*Báo giá`) })).toBeVisible();
  await mail.open('flagged');
  await expect(mail.row('Báo giá men gốm')).toBeVisible();

  await page.goto(`/mail/${mailbox.id}/search?q=${encodeURIComponent('bao gia')}`);
  await expect(mail.row('Báo giá men gốm')).toBeVisible();
  await page.goto(`/mail/${mailbox.id}/search?q=zeppelin`);
  await expect(page.getByText(texts.search.none).first()).toBeVisible();
});

test('an attachment is downloaded with its own name', async ({ page, texts, office, mailbox, mail }) => {
  const bytes = Buffer.from('%PDF-1.4 prices');
  await office.receive(mailbox, { subject: 'Prices', files: [{ name: 'prices.pdf', contentType: 'application/pdf', bytes }] });
  await mail.open();
  await mail.read('Prices');
  const [download] = await Promise.all([
    page.waitForEvent('download'),
    page.getByLabel(texts.reader.downloadFile('prices.pdf')).click(),
  ]);
  expect(download.suggestedFilename()).toBe('prices.pdf');
  const chunks = await (await download.createReadStream()).toArray();
  expect(Buffer.concat(chunks)).toEqual(bytes);
});

test('mail thrown away stays in Trash until it is deleted for good', async ({ page, texts, office, mailbox, mail }) => {
  await office.receive(mailbox, { subject: 'Old newsletter' });
  await mail.open();
  await mail.read('Old newsletter');
  await mail.action(texts.actions.delete).click();
  await expect(page.getByText(texts.list.empty.inbox.title)).toBeVisible();
  await mail.open('trash');
  await mail.read('Old newsletter');
  await mail.action(texts.actions.deleteForever).click();
  await page.getByRole('alertdialog').getByRole('button', { name: texts.actions.deleteForever }).click();
  await expect(page.getByText(texts.list.empty.trash.title)).toBeVisible();
});

test('a mailbox shared for reading offers no change', async ({ page, texts, office, signIn }) => {
  const reader = await office.addPerson();
  const orders = await office.addMailbox('orders', 'Orders', [[reader, 'read']]);
  await office.receive(orders, { subject: 'Order 2290', text: 'Two bowls' });
  await signIn(reader);
  await page.goto('/mail/');
  await expect(page.getByText(texts.list.onlyReading)).toBeVisible();
  await page.getByRole('link', { name: 'Order 2290' }).click();
  await expect(page.getByText('Two bowls', { exact: true }).last()).toBeVisible();
  await expect(page.getByRole('button', { name: texts.actions.archive })).toHaveCount(0);
  await expect(page.getByRole('button', { name: texts.reader.reply, exact: true })).toHaveCount(0);
});
