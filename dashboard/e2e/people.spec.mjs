import { ApiClient } from '../../web-shared/e2e/apiClient.mjs';
import { createVerifiedDomain, expect, openForm, test } from './support/fixtures.mjs';

test('a person is added with a mailbox and signs in with the password shown once', async ({ adminPage: page, admin, tenant, stack }) => {
  const domain = await createVerifiedDomain(admin, stack, tenant);
  await page.goto('/people');
  await openForm(page, 'Add people');
  await expect(page.getByRole('option', { name: domain.name })).toBeAttached();
  await page.getByLabel('Name', { exact: true }).fill('Anna Nguyen');
  await page.getByLabel('Address before the @').fill('anna');
  await page.getByRole('button', { name: 'Add person' }).click();
  await expect(page.getByText('Anna Nguyen was added.')).toBeVisible();
  const password = (await page.getByTestId('secret-value').textContent()).trim();

  const anna = await new ApiClient(stack.baseURL).signIn(`anna@${domain.name}`, password);
  expect((await anna.request('GET', '/api/v1/mail/mailboxes')).status).toBe(403);
  await anna.ok('POST', '/api/v1/me/password', { currentPassword: password, newPassword: 'a-password-of-her-own' });
  const mailboxes = await anna.ok('GET', '/api/v1/mail/mailboxes');
  expect(mailboxes.items.map(({ address }) => address)).toEqual([`anna@${domain.name}`]);
  expect((await anna.request('GET', '/api/v1/people')).status).toBe(403);

  await page.goto('/audit');
  await expect(page.getByRole('table', { name: 'Audit log' })).toContainText(`anna@${domain.name}`);
});

test('several people are added from a file, and each signs in with their own password', async ({ adminPage: page, admin, tenant, stack }) => {
  const domain = await createVerifiedDomain(admin, stack, tenant);
  await page.goto('/people');
  await openForm(page, 'Add people');
  await page.getByRole('tab', { name: 'Several from a list or a file' }).click();
  const people = ['bao', 'lan'].map((name) => `${name}@${domain.name}`);
  await page.getByLabel('Or read a file').setInputFiles({
    name: 'people.csv',
    mimeType: 'text/csv',
    buffer: Buffer.from(`Name;Mail\r\nBao Tran;${people[0]}\r\nLan;${people[1]}\r\n`),
  });
  await page.getByRole('button', { name: 'Add 2 people' }).click();
  await expect(page.getByText('2 people were added.')).toBeVisible();
  const passwords = page.getByRole('table', { name: 'First passwords' });
  for (const address of people) {
    const password = (await passwords.getByRole('row', { name: address }).locator('code').textContent()).trim();
    await new ApiClient(stack.baseURL).signIn(address, password);
  }
});
