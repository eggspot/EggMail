import { createRecipientDomain, createVerifiedDomain, expect, openForm, rowAction, sendViaApi, test, unique } from './support/fixtures.mjs';


const row = (page, text) => page.getByRole('row').filter({ hasText: text });

async function waitForMessageStatus(admin, tenant, subject, status) {
  await expect
    .poll(
      async () => {
        const list = await admin.ok('GET', `/api/v1/messages?subject=${encodeURIComponent(subject)}`, undefined, { tenantId: tenant.id });
        return list.items[0]?.status;
      },
      { timeout: 60_000, intervals: [250, 500, 1000] },
    )
    .toBe(status);
}

test.describe('relay routes', () => {
  test('a route for one sending domain is saved with it and shows it', async ({ adminPage: page, admin }) => {
    const name = unique('campaigns-');
    const sendingDomain = `${unique('news')}.mail.test`;
    await page.goto('/admin/relay-routes');
    await openForm(page, 'New relay route');
    await page.getByLabel('Name', { exact: true }).fill(name);
    await page.getByLabel('Host', { exact: true }).fill('smtp.relay.test');
    await page.getByLabel('Recipient domains').fill('*');
    await page.getByLabel('Only for mail of these sending domains').fill(`*.${sendingDomain}`);
    await page.getByRole('button', { name: 'Add relay route' }).click();
    await expect(page.getByText('Entry 1: Use the name of a domain that sends mail.')).toBeVisible();
    await page.getByLabel('Only for mail of these sending domains').fill(sendingDomain);
    await page.getByRole('button', { name: 'Add relay route' }).click();
    await expect(row(page, name)).toContainText(`Only mail of ${sendingDomain}`);

    const stored = (await admin.ok('GET', '/api/v1/admin/relay-routes')).find((route) => route.name === name);
    expect(stored.sendingDomains).toEqual([sendingDomain]);
    await admin.ok('DELETE', `/api/v1/admin/relay-routes/${stored.id}`);
  });

  test('an administrator adds, edits, disables and deletes a relay route; the password is never shown again', async ({ adminPage: page, admin }) => {
    const name = unique('relay-');
    const domain = `${unique('via')}.partners.test`;
    await page.goto('/admin/relay-routes');
    await expect(page.getByRole('heading', { name: 'Relay routes', exact: true })).toBeVisible();

    await openForm(page, 'New relay route');
    await page.getByLabel('Name', { exact: true }).fill(name);
    await page.getByLabel('Host', { exact: true }).fill('smtp.relay.test');
    await page.getByLabel('User name').fill('relay-user');
    await page.getByLabel('Password', { exact: true }).fill('correct-horse-relay-secret');
    await page.getByLabel('Recipient domains').fill(`${domain}\n*.${domain}`);
    await page.getByRole('button', { name: 'Add relay route' }).click();
    await expect(page.getByText(`Relay route ${name} added.`)).toBeVisible();

    const created = row(page, name);
    await expect(created).toContainText('smtp.relay.test:587');
    await expect(created).toContainText('verify');
    await expect(created).toContainText('relay-user (password set)');
    await expect(created).toContainText(domain);
    await expect(page.getByRole('dialog')).toBeHidden();

    const listed = await admin.request('GET', '/api/v1/admin/relay-routes');
    expect(listed.status).toBe(200);
    const stored = listed.body.find((r) => r.name === name);
    expect(stored).toMatchObject({ host: 'smtp.relay.test', port: 587, tlsMode: 'verify', userName: 'relay-user', hasPassword: true, enabled: true });
    expect(JSON.stringify(listed.body)).not.toContain('correct-horse-relay-secret');
    expect(JSON.stringify(stored)).not.toMatch(/password"\s*:\s*"/i);
    await expect(page.locator('body')).not.toContainText('correct-horse-relay-secret');

    await rowAction(created, `Edit ${name}`);
    const dialog = page.getByRole('dialog');
    await expect(dialog.getByLabel('Password', { exact: true })).toHaveAttribute('placeholder', 'unchanged');
    await dialog.getByLabel('Priority').fill('7');
    await dialog.getByRole('button', { name: 'Save' }).click();
    await expect(page.getByText(`Relay route ${name} saved.`)).toBeVisible();
    await expect(row(page, name)).toContainText('7');
    await expect(page.getByRole('dialog')).toBeHidden();
    expect((await admin.ok('GET', `/api/v1/admin/relay-routes/${stored.id}`)).hasPassword).toBe(true);

    await rowAction(row(page, name), `Edit ${name}`);
    await page.getByRole('dialog').getByLabel('Port').fill('2525');
    await page.getByRole('dialog').getByRole('button', { name: 'Save' }).click();
    await expect(page.getByRole('dialog').getByText(/Type the password again/)).toBeVisible();
    const refused = await admin.request('PATCH', `/api/v1/admin/relay-routes/${stored.id}`, { port: 2525 });
    expect(refused.status).toBe(400);
    expect(refused.body.errors.map((e) => e.field)).toEqual(['password']);
    await page.getByRole('dialog').getByLabel('Password', { exact: true }).fill('correct-horse-relay-secret-2');
    await page.getByRole('dialog').getByRole('button', { name: 'Save' }).click();
    await expect(page.getByText(`Relay route ${name} saved.`)).toBeVisible();
    await expect(row(page, name)).toContainText(':2525');

    await rowAction(row(page, name), `Disable ${name}`);
    await expect(page.getByText(`${name} is now disabled.`)).toBeVisible();
    await expect(row(page, name)).toContainText('Disabled');
    await rowAction(row(page, name), `Edit ${name}`);
    await page.getByRole('dialog').getByLabel('Remove the stored user name and password').check();
    await page.getByRole('dialog').getByRole('button', { name: 'Save' }).click();
    await expect(page.getByText(`Relay route ${name} saved.`)).toBeVisible();
    expect(await admin.ok('GET', `/api/v1/admin/relay-routes/${stored.id}`)).toMatchObject({ userName: null, hasPassword: false, enabled: false });

    await rowAction(row(page, name), `Delete ${name}`);
    await page.getByRole('dialog').getByRole('button', { name: 'Cancel' }).click();
    await expect(row(page, name)).toHaveCount(1);
    await rowAction(row(page, name), `Delete ${name}`);
    await page.getByRole('dialog').getByRole('button', { name: 'Delete route' }).click();
    await expect(page.getByText(`Relay route ${name} deleted.`)).toBeVisible();
    await expect(row(page, name)).toHaveCount(0);
    expect((await admin.request('GET', `/api/v1/admin/relay-routes/${stored.id}`)).status).toBe(404);
  });

  test('the form shows what the server refuses next to the field, and nothing is created', async ({ adminPage: page, admin }) => {
    const before = (await admin.ok('GET', '/api/v1/admin/relay-routes')).length;
    await page.goto('/admin/relay-routes');
    await openForm(page, 'New relay route');
    await page.getByLabel('Name', { exact: true }).fill('direct');
    await page.getByLabel('Host', { exact: true }).fill('192.0.2.25');
    await page.getByLabel('Port').fill('70000');
    await page.getByLabel('Recipient domains').fill('ok.example\na*b.example');
    await page.getByRole('button', { name: 'Add relay route' }).click();
    await expect(page.getByText('Enter a whole number from 1 to 65535.')).toBeVisible();
    await page.getByLabel('Port').fill('2525');
    await page.getByRole('button', { name: 'Add relay route' }).click();
    await expect(page.getByText('"direct" is the name of direct delivery.')).toBeVisible();
    await expect(page.getByText(/not an IP address: the address is looked up in DNS/).first()).toBeVisible();
    await expect(page.getByText(/Entry 2: Use a domain name/)).toBeVisible();
    const refused = await admin.request('POST', '/api/v1/admin/relay-routes', { name: unique('port-'), host: 'smtp.relay.test', port: 70000, domains: ['x.partners.test'] });
    expect(refused.status).toBe(400);
    expect(refused.body.errors.map((e) => e.field)).toEqual(['port']);
    expect((await admin.ok('GET', '/api/v1/admin/relay-routes')).length).toBe(before);

    await page.reload();
    await openForm(page, 'New relay route');
    await page.getByLabel('Name', { exact: true }).fill(unique('plain-'));
    await page.getByLabel('Host', { exact: true }).fill('smtp.relay.test');
    await page.getByLabel('TLS', { exact: true }).selectOption('none');
    await page.getByLabel('User name').fill('u');
    await page.getByLabel('Password', { exact: true }).fill('p');
    await page.getByLabel('Recipient domains').fill('x.partners.test');
    await page.getByRole('button', { name: 'Add relay route' }).click();
    await expect(page.getByText(/Not with a login/)).toBeVisible();
    expect((await admin.ok('GET', '/api/v1/admin/relay-routes')).length).toBe(before);
    const server = await admin.request('POST', '/api/v1/admin/relay-routes', { name: unique('plain-'), host: 'smtp.relay.test', tlsMode: 'none', userName: 'u', password: 'p', domains: ['x.partners.test'] });
    expect(server.status).toBe(400);
    expect(server.body.errors.map((e) => e.field)).toEqual(['tlsMode']);
  });

  test('the endpoints refuse callers without a session and tenant API keys', async ({ stack, admin, tenant }) => {
    const { ApiClient } = await import('../../web-shared/e2e/apiClient.mjs');
    const anonymous = new ApiClient(stack.baseURL);
    const key = (await admin.ok('POST', '/api/v1/api-keys', { name: 'k', scopes: ['send', 'read', 'keys'] }, { tenantId: tenant.id })).key;
    for (const path of ['/api/v1/admin/relay-routes', '/api/v1/admin/tls-policies']) {
      expect((await anonymous.request('GET', path)).status).toBe(401);
      expect((await anonymous.request('POST', path, {})).status).toBe(401);
      expect((await anonymous.request('GET', path, undefined, { bearer: key })).status).toBe(403);
      expect((await anonymous.request('POST', path, {}, { bearer: key })).status).toBe(403);
    }
  });
});

test.describe('TLS policies', () => {
  test('a policy for a destination takes effect for the very next delivery', async ({ adminPage: page, admin, tenant, stack }) => {
    const sender = await createVerifiedDomain(admin, stack, tenant);
    const destination = createRecipientDomain(stack);
    const key = (await admin.ok('POST', '/api/v1/api-keys', { name: 'sender', scopes: ['send', 'read'] }, { tenantId: tenant.id })).key;
    const send = (subject) => sendViaApi(stack, key, { from: `news@${sender.name}`, to: [`user@${destination}`], subject, text: 'hello' });
    const accepted = () => stack.sink.received.filter((m) => m.to.some((t) => t.endsWith('@' + destination))).length;

    const plain = unique('plain ');
    expect((await send(plain)).status).toBe(202);
    await waitForMessageStatus(admin, tenant, plain, 'delivered');
    expect(accepted()).toBe(1);

    await page.goto('/admin/tls-policies');
    await openForm(page, 'New policy');
    await page.getByLabel('Recipient domain').fill(destination);
    await page.getByLabel('TLS level').selectOption('encrypt');
    await page.getByRole('button', { name: 'Add policy' }).click();
    await expect(page.getByText(`Policy for ${destination} added.`)).toBeVisible();
    await expect(row(page, destination)).toContainText('encrypt');
    const strict = unique('strict ');
    expect((await send(strict)).status).toBe(202);
    await waitForMessageStatus(admin, tenant, strict, 'deferred');
    expect(accepted()).toBe(1);

    await openForm(page, 'New policy');
    await page.getByLabel('Recipient domain').fill(destination.toUpperCase());
    await page.getByRole('button', { name: 'Add policy' }).click();
    await expect(page.getByText('A policy for this pattern already exists.')).toBeVisible();
    await page.getByRole('dialog').getByRole('button', { name: 'Cancel' }).click();

    await rowAction(row(page, destination), `Edit ${destination}`);
    await page.getByRole('dialog').getByLabel('TLS level').selectOption('may');
    await page.getByRole('dialog').getByRole('button', { name: 'Save' }).click();
    await expect(page.getByText(`Policy for ${destination} saved.`)).toBeVisible();
    const relaxed = unique('relaxed ');
    expect((await send(relaxed)).status).toBe(202);
    await waitForMessageStatus(admin, tenant, relaxed, 'delivered');
    expect(accepted()).toBe(2);

    await rowAction(row(page, destination), `Delete ${destination}`);
    await page.getByRole('dialog').getByRole('button', { name: 'Delete policy' }).click();
    await expect(page.getByText(`Policy for ${destination} deleted.`)).toBeVisible();
    await expect(row(page, destination)).toHaveCount(0);
  });

  test('level none and a catch-all strict policy are flagged before and after saving', async ({ adminPage: page, admin }) => {
    const pattern = `${unique('legacy')}.example`;
    await page.goto('/admin/tls-policies');
    await openForm(page, 'New policy');
    await page.getByLabel('Recipient domain').fill(pattern);
    await page.getByLabel('TLS level').selectOption('none');
    await expect(page.getByText(/turns TLS off for these destinations/).first()).toBeVisible();
    await page.getByRole('button', { name: 'Add policy' }).click();
    await expect(page.getByText(`Policy for ${pattern} added.`)).toBeVisible();
    await expect(row(page, pattern)).toContainText('MTA-STS and DANE are not consulted');

    await openForm(page, 'New policy');
    await page.getByLabel('Recipient domain').fill('*');
    await page.getByLabel('TLS level').selectOption('verify');
    await expect(page.getByText(/applies to every destination/i)).toBeVisible();

    await page.getByLabel('TLS level').selectOption('none');
    await expect(page.getByText('This turns TLS off for every destination')).toBeVisible();
    await expect(page.getByRole('button', { name: 'Add policy' })).toBeDisabled();
    await page.getByLabel(/I understand that all mail will be sent without TLS/).check();
    await expect(page.getByRole('button', { name: 'Add policy' })).toBeEnabled();
    const refused = await admin.request('POST', '/api/v1/admin/tls-policies', { domainPattern: '*', level: 'none' });
    expect(refused.status).toBe(400);
    expect(refused.body.errors.map((e) => e.field)).toEqual(['acknowledgeInsecure']);
    expect((await admin.ok('GET', '/api/v1/admin/tls-policies')).some((p) => p.domainPattern === '*')).toBe(false);

    const id = (await admin.ok('GET', '/api/v1/admin/tls-policies')).find((p) => p.domainPattern === pattern).id;
    await admin.ok('DELETE', `/api/v1/admin/tls-policies/${id}`);
  });
});
