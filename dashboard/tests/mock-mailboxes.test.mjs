// @vitest-environment node
import { afterEach, describe, expect, it } from 'vitest';
import { startMock } from './mockClient.mjs';

let mock;
afterEach(async () => {
  await mock?.close();
});

async function signedIn(user = 'tenant', options = {}) {
  mock = await startMock(options);
  await mock.login(user);
}

const named = async (address, query = '') => (await mock.get(`/api/v1/mailboxes${query}`)).data.items.find((one) => one.address === address);

describe('mock mailboxes', () => {
  it('lists mailboxes by address and deleted ones only when asked', async () => {
    await signedIn();
    const list = (await mock.get('/api/v1/mailboxes')).data.items;
    expect(list.map((one) => one.address)).toEqual(['hello@example.com', 'jobs@example.com', 'mai@example.com']);
    expect(list[0].members).toBeUndefined();
    expect(list[0].usedBytes).toBeUndefined();
    const deleted = (await mock.get('/api/v1/mailboxes?status=deleted')).data.items;
    expect(deleted.map((one) => one.address)).toEqual(['old-team@example.com']);
    expect((await mock.get('/api/v1/mailboxes?status=lost')).status).toBe(400);
  });

  it('creates a mailbox with a member and refuses addresses in use or outside the tenant', async () => {
    await signedIn();
    const created = await mock.post('/api/v1/mailboxes', { address: 'New.Person@example.com', members: [{ userId: 'u_mai', permission: 'send' }] });
    expect(created.status).toBe(201);
    expect(created.data.address).toBe('new.person@example.com');
    expect(created.data.members).toEqual([{ userId: 'u_mai', userName: 'mai', externalId: null, permission: 'send' }]);

    const field = async (body) => (await mock.post('/api/v1/mailboxes', body)).data.errors[0].field;
    expect(await field({ address: 'not an address' })).toBe('address');
    expect(await field({ address: 'anna@elsewhere.example' })).toBe('address');
    expect(await field({ address: 'x@example.com', members: [{ userId: 'u_admin', permission: 'send' }] })).toBe('members[0].userId');
    expect(await field({ address: 'x@example.com', quotaBytes: 5 })).toBe('quotaBytes');

    const taken = await mock.post('/api/v1/mailboxes', { address: 'info@example.com' });
    expect([taken.status, taken.data.reason]).toEqual([409, 'address_taken']);
    const reserved = await mock.post('/api/v1/mailboxes', { address: 'old-team@example.com' });
    expect([reserved.status, reserved.data.reason]).toEqual([409, 'address_reserved']);
  });

  it('lets only an administrator set more than the default quota', async () => {
    await signedIn();
    const { id } = await named('mai@example.com');
    const large = { quotaBytes: 20 * 1024 ** 3 };
    expect((await mock.patch(`/api/v1/mailboxes/${id}`, large)).data.errors[0].field).toBe('quotaBytes');
    expect((await mock.patch(`/api/v1/mailboxes/${id}`, { quotaBytes: 1024 ** 3, dailySendLimit: 0 })).data).toMatchObject({ quotaBytes: 1024 ** 3, dailySendLimit: 0 });
    expect((await mock.patch(`/api/v1/mailboxes/${id}`, { dailySendLimit: -1 })).status).toBe(400);
    await mock.login('admin');
    expect((await mock.patch(`/api/v1/mailboxes/${id}`, large)).status).toBe(200);
  });

  it('changes aliases and members', async () => {
    await signedIn();
    const { id } = await named('mai@example.com');
    const path = `/api/v1/mailboxes/${id}`;
    expect((await mock.post(`${path}/aliases`, { address: 'tran@example.com' })).data.aliases).toEqual(['tran@example.com']);
    expect((await mock.post(`${path}/aliases`, { address: 'hello@example.com' })).status).toBe(409);
    expect((await mock.del(`${path}/aliases/tran%40example.com`)).status).toBe(204);
    expect((await mock.del(`${path}/aliases/tran%40example.com`)).status).toBe(404);

    expect((await mock.put(`${path}/members/u_tenant`, { permission: 'read' })).data).toMatchObject({ userName: 'tenant', permission: 'read' });
    expect((await mock.put(`${path}/members/u_tenant`, { permission: 'own' })).status).toBe(400);
    expect((await mock.put(`${path}/members/u_admin`, { permission: 'read' })).status).toBe(404);
    expect((await mock.del(`${path}/members/u_tenant`)).status).toBe(204);
    expect((await mock.get(path)).data.members.map((one) => one.userName)).toEqual(['mai']);
  });

  it('deletes and restores, and refuses changes in between', async () => {
    await signedIn();
    const { id } = await named('mai@example.com');
    expect((await mock.del(`/api/v1/mailboxes/${id}`)).status).toBe(204);
    const refused = await mock.patch(`/api/v1/mailboxes/${id}`, { status: 'suspended' });
    expect([refused.status, refused.data.reason]).toEqual([409, 'mailbox_deleted']);
    expect((await mock.post(`/api/v1/mailboxes/${id}/restore`)).data.status).toBe('active');
  });
});

describe('mock usage', () => {
  it('adds up to the same figures by domain, by mailbox and for the tenant', async () => {
    await signedIn();
    const usage = (await mock.get('/api/v1/usage')).data;
    const sum = (rows, name) => rows.reduce((total, row) => total + row[name], 0);
    expect(sum(usage.domains, 'totalBytes')).toBe(usage.totalBytes);
    expect(usage.mailboxBytes + usage.inboundBytes + usage.historyBytes).toBe(usage.totalBytes);
    const mailboxes = (await mock.get('/api/v1/usage/mailboxes')).data.items;
    expect(sum(mailboxes, 'usedBytes')).toBe(usage.mailboxBytes);
    expect(mailboxes).toHaveLength(usage.mailboxCount);
  });

  it('has thirty days, oldest first, ending yesterday', async () => {
    await signedIn();
    const days = (await mock.get('/api/v1/usage/daily?by=tenant')).data.items.map((row) => row.day);
    expect(days).toHaveLength(30);
    expect([...days].sort()).toEqual(days);
    expect(days.at(-1)).toBe(new Date(Date.now() - 86_400_000).toISOString().slice(0, 10));
  });

  it('shows every tenant to administrators only', async () => {
    await signedIn();
    expect((await mock.get('/api/v1/admin/usage')).status).toBe(403);
    await mock.login('admin');
    const rows = (await mock.get('/api/v1/admin/usage')).data.items;
    expect(rows.map((row) => row.name)).toEqual(['Acme Corp', 'Globex', 'Initech']);
    expect(rows[1].totalBytes).toBe(0);
  });
});

describe('mock admin keys and linked servers', () => {
  it('shows an admin key once and revokes it', async () => {
    await signedIn('admin');
    const created = await mock.post('/api/v1/admin/api-keys', { name: 'Shop', scopes: ['tenants', 'mailboxes'] });
    expect(created.status).toBe(201);
    expect(created.data.key).toMatch(/^egma_/);
    expect(JSON.stringify((await mock.get('/api/v1/admin/api-keys')).data)).not.toContain(created.data.key);
    expect((await mock.post('/api/v1/admin/api-keys', { name: 'Shop', scopes: ['root'] })).data.errors[0].field).toBe('scopes');
    expect((await mock.del(`/api/v1/admin/api-keys/${created.data.id}`)).status).toBe(204);
    expect((await mock.del(`/api/v1/admin/api-keys/${created.data.id}`)).status).toBe(404);
  });

  it('refuses admin scopes for the key of a tenant', async () => {
    await signedIn();
    expect((await mock.post('/api/v1/api-keys', { name: 'k', scopes: ['mailboxes'] })).status).toBe(201);
    expect((await mock.post('/api/v1/api-keys', { name: 'k', scopes: ['tenants'] })).status).toBe(400);
  });

  it('removes a linked server and says whether a gateway is set up', async () => {
    await signedIn('admin');
    expect((await mock.get('/api/v1/capabilities')).data.linkedServers).toEqual({ sharedDomain: 'home.example.net' });
    const [first] = (await mock.get('/api/v1/admin/linked-servers')).data.items;
    expect((await mock.del(`/api/v1/admin/linked-servers/${first.id}`)).status).toBe(204);
    expect((await mock.get('/api/v1/admin/linked-servers')).data.items).toHaveLength(1);
    await mock.post('/__mock/config', { gateway: false });
    expect((await mock.get('/api/v1/capabilities')).data.linkedServers).toBeNull();
  });
});

describe('mock tenant limits, people and sign-in service', () => {
  it('stores the storage limit of a tenant', async () => {
    await signedIn('admin');
    const created = (await mock.post('/api/v1/admin/tenants', { name: 'Umbrella', quotaBytes: 1024 ** 3 })).data;
    expect(created.quotaBytes).toBe(1024 ** 3);
    expect((await mock.patch(`/api/v1/admin/tenants/${created.id}`, { quotaBytes: null })).data.quotaBytes).toBeNull();
    expect((await mock.patch(`/api/v1/admin/tenants/${created.id}`, { quotaBytes: 12 })).data.errors[0].field).toBe('quotaBytes');
  });

  it('lists the people of one tenant and links an account of a sign-in service to one of them', async () => {
    await signedIn('admin', { signInService: 'Acme Accounts' });
    expect((await mock.get('/api/v1/admin/users?tenantId=t_acme')).data.map((user) => user.userName)).toEqual(['mai', 'tenant']);
    const link = '/external-logins/oidc';
    expect((await mock.put(`/api/v1/admin/users/u_mai${link}`, { subject: '248289761001' })).data).toEqual({ provider: 'oidc', subject: '248289761001' });
    expect((await mock.get('/api/v1/admin/users/u_mai')).data.externalLogins).toEqual([{ provider: 'oidc', subject: '248289761001' }]);
    expect((await mock.put(`/api/v1/admin/users/u_tenant${link}`, { subject: '248289761001' })).data.reason).toBe('external_login_exists');
    expect((await mock.del(`/api/v1/admin/users/u_mai${link}`)).status).toBe(204);
    expect((await mock.del(`/api/v1/admin/users/u_mai${link}`)).status).toBe(404);
  });

  it('comes back from the sign-in service with a problem to show', async () => {
    mock = await startMock({ signInService: 'Acme Accounts' });
    const answer = await fetch(`${mock.base}/api/v1/session/oidc?returnTo=%2Fdomains`, { redirect: 'manual' });
    expect([answer.status, answer.headers.get('location')]).toEqual([302, '/domains?signInError=not_linked']);
    await mock.post('/__mock/config', { signInService: '' });
    expect((await mock.get('/api/v1/session/oidc?returnTo=%2F')).status).toBe(404);
  });

  it('keeps the sending domains of a relay route', async () => {
    await signedIn('admin');
    const route = { name: 'campaigns', host: 'smtp.relay.example', domains: ['*'], sendingDomains: ['News.Example.com'] };
    const created = await mock.post('/api/v1/admin/relay-routes', route);
    expect(created.data.sendingDomains).toEqual(['news.example.com']);
    expect(created.data.warnings).toEqual([]);
    const wrong = await mock.patch(`/api/v1/admin/relay-routes/${created.data.id}`, { sendingDomains: ['example.com', '*.example.com'] });
    expect(wrong.data.errors[0].field).toBe('sendingDomains[1]');
  });
});
