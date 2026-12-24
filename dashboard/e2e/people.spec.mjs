import { ApiClient } from '../../web-shared/e2e/apiClient.mjs';
import { createVerifiedDomain, expect, test } from './support/fixtures.mjs';

test('a person is added with a mailbox and signs in with the password shown once', async ({ adminPage: page, admin, tenant, stack }) => {
  const domain = await createVerifiedDomain(admin, stack, tenant);
  await page.goto('/people');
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
