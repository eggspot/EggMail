import { createVerifiedDomain, expect, openForm, signInThroughForm, test, unique } from './support/fixtures.mjs';

const PASSWORD = 'mailbox-long-password-1';

async function addPerson(admin, tenant, role) {
  const userName = unique(role);
  const { id } = await admin.ok('POST', '/api/v1/admin/users', { userName, role, tenantId: tenant.id, password: PASSWORD });
  return { id, userName };
}

async function signedInPage(browser, stack, { userName }) {
  const context = await browser.newContext();
  const page = await context.newPage();
  await signInThroughForm(page, stack.baseURL, userName, PASSWORD);
  return page;
}

const button = (page, name) => page.getByRole('button', { name, exact: true });

test.describe('mailboxes', () => {
  test('an administrator creates a mailbox for a person, who then reads it in the webmail', async ({ adminPage: page, admin, browser, stack, tenant }) => {
    const domain = await createVerifiedDomain(admin, stack, tenant);
    const mai = await addPerson(admin, tenant, 'member');
    const address = `mai@${domain.name}`;

    await page.goto('/mailboxes');
    await expect(page.getByText('No mailboxes yet')).toBeVisible();
    await openForm(page, 'New mailbox');
    await page.getByLabel('Name before the @').fill('mai');
    await page.getByLabel('Display name (optional)').fill('Mai Tran');
    await page.getByLabel('Storage limit in GiB').fill('20');
    await page.getByLabel('Person who uses it').selectOption({ label: mai.userName });
    await page.getByLabel('What they may do').selectOption('manage');
    await button(page, 'Create mailbox').click();
    await expect(page).toHaveURL(/\/mailboxes\/[0-9a-f]{32}$/);
    await expect(page.getByRole('heading', { name: address, exact: true })).toBeVisible();
    await expect(page.getByLabel('Storage limit in GiB')).toHaveValue('20');
    await expect(page.getByRole('link', { name: 'Open the mail' })).toHaveCount(0);

    const hers = await signedInPage(browser, stack, mai);
    await expect(hers.getByRole('heading', { name: 'Your mail is one page further' })).toBeVisible();
    await expect(hers.getByRole('navigation', { name: 'Main' })).toHaveCount(0);
    await hers.getByRole('link', { name: 'Open your mail' }).click();
    await expect(hers).toHaveURL(/\/mail\/[0-9a-f]{32}\/inbox$/);
    await hers.context().close();
  });

  test('addresses, people and limits change on the page of the mailbox', async ({ adminPage: page, admin, stack, tenant }) => {
    const domain = await createVerifiedDomain(admin, stack, tenant);
    const lan = await addPerson(admin, tenant, 'tenant');
    const inTenant = { tenantId: tenant.id };
    const { id } = await admin.ok('POST', '/api/v1/mailboxes', { address: `hello@${domain.name}` }, inTenant);
    await admin.ok('POST', '/api/v1/mailboxes', { address: `orders@${domain.name}` }, inTenant);
    const read = () => admin.ok('GET', `/api/v1/mailboxes/${id}`, undefined, inTenant);
    await page.goto(`/mailboxes/${id}`);
    await expect(page.getByText('Nobody can read this mailbox')).toBeVisible();

    await page.getByLabel('Person', { exact: true }).selectOption({ label: lan.userName });
    await button(page, 'Add person').click();
    await expect(page.getByText(`${lan.userName} can use this mailbox now.`)).toBeVisible();
    await page.getByLabel(`What ${lan.userName} may do`).selectOption('read');
    await expect(page.getByText(`The access of ${lan.userName} was changed.`)).toBeVisible();

    await page.getByLabel('Address', { exact: true }).fill(`Info@${domain.name}`);
    await button(page, 'Add address').click();
    await expect(page.getByText(`Mail to info@${domain.name} arrives here now.`)).toBeVisible();
    await page.getByLabel('Address', { exact: true }).fill(`orders@${domain.name}`);
    await button(page, 'Add address').click();
    await expect(page.getByRole('main').getByRole('alert')).toContainText('already belongs to a mailbox');

    await page.getByLabel('Messages it may send a day').fill('25');
    await button(page, 'Save').click();
    await expect(page.getByText('The settings were saved.')).toBeVisible();
    expect(await read()).toMatchObject({ dailySendLimit: 25, aliases: [`info@${domain.name}`], members: [{ userId: lan.id, permission: 'read' }] });

    await button(page, `Remove ${lan.userName}`).click();
    await expect(page.getByText('Nobody can read this mailbox')).toBeVisible();
    await button(page, `Remove info@${domain.name}`).click();
    await expect(page.getByText(`info@${domain.name} was removed.`)).toBeVisible();
    expect(await read()).toMatchObject({ aliases: [], members: [] });
  });

  test('a mailbox is suspended, deleted, found among the deleted ones and restored', async ({ adminPage: page, admin, stack, tenant }) => {
    const domain = await createVerifiedDomain(admin, stack, tenant);
    const address = `jobs@${domain.name}`;
    const { id } = await admin.ok('POST', '/api/v1/mailboxes', { address }, { tenantId: tenant.id });
    await page.goto(`/mailboxes/${id}`);
    await button(page, 'Suspend mailbox').click();
    await expect(page.getByText('The mailbox is suspended.')).toBeVisible();
    await button(page, 'Activate mailbox').click();
    await expect(page.getByText('The mailbox is active again.')).toBeVisible();

    await button(page, 'Delete mailbox').click();
    await button(page.getByRole('dialog'), 'Delete mailbox').click();
    await expect(page.getByText('This mailbox is deleted')).toBeVisible();

    await page.goto('/mailboxes');
    await expect(page.getByText('No mailboxes yet')).toBeVisible();
    await openForm(page, 'New mailbox');
    await page.getByLabel('Name before the @').fill('jobs');
    await button(page, 'Create mailbox').click();
    await expect(page.getByRole('main').getByRole('alert')).toContainText('belongs to a deleted mailbox');
    await button(page.getByRole('dialog'), 'Cancel').click();
    await page.getByRole('button', { name: 'Deleted', exact: true }).click();
    await page.getByRole('link', { name: address }).click();
    await button(page, 'Restore mailbox').click();
    await expect(page.getByText('The mailbox was restored.')).toBeVisible();
    await expect(button(page, 'Suspend mailbox')).toBeVisible();
  });

  test('a tenant user manages mailboxes, can take one, and cannot go over the default limit', async ({ admin, browser, stack, tenant }) => {
    const domain = await createVerifiedDomain(admin, stack, tenant);
    const lan = await addPerson(admin, tenant, 'tenant');
    const page = await signedInPage(browser, stack, lan);
    await page.getByRole('link', { name: 'Mailboxes' }).first().click();
    await openForm(page, 'New mailbox');
    await page.getByLabel('Name before the @').fill('lan');
    await page.getByLabel('Storage limit in GiB').fill('5000');
    await page.getByLabel('Person who uses it').selectOption({ label: lan.userName });
    await button(page, 'Create mailbox').click();
    await expect(page.getByText(/Only an administrator of the server can set more/)).toBeVisible();
    await page.getByLabel('Storage limit in GiB').fill('');
    await button(page, 'Create mailbox').click();
    await expect(page.getByRole('heading', { name: `lan@${domain.name}`, exact: true })).toBeVisible();
    await page.getByRole('link', { name: 'Open the mail' }).click();
    await expect(page).toHaveURL(/\/mail\/[0-9a-f]{32}\/inbox$/);
    await page.context().close();
  });
});

test.describe('keys of a platform', () => {
  test('an admin key made in the dashboard sets up a tenant, and stops working when it is revoked', async ({ adminPage: page, admin }) => {
    const name = unique('platform ');
    await page.goto('/admin/api-keys');
    await openForm(page, 'New Admin key');
    await page.getByLabel('Key name').fill(name);
    await button(page, 'Create Admin key').click();
    const key = (await page.getByTestId('secret-value').textContent()).trim();
    await button(page, 'I have saved it').click();
    await expect(page.getByTestId('secret-value')).toHaveCount(0);

    const customer = unique('customer-');
    const setUp = () => admin.request('PUT', `/api/v1/admin/tenants/by-external-id/${customer}`, { name: customer }, { bearer: key });
    expect((await setUp()).status).toBe(201);
    expect((await setUp()).status).toBe(200);
    expect((await admin.request('GET', '/api/v1/admin/usage', undefined, { bearer: key })).status).toBe(403);

    await button(page, `Revoke Admin key ${name}`).click();
    await button(page.getByRole('dialog'), 'Revoke key').click();
    await expect(page.getByRole('row').filter({ hasText: name })).toHaveCount(0);
    expect((await setUp()).status).toBe(401);
  });
});
