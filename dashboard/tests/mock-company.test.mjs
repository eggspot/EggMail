// @vitest-environment node
import { afterEach, describe, expect, it } from 'vitest';
import { startMock } from './mockClient.mjs';

let mock;
afterEach(async () => {
  await mock?.close();
});

async function signedIn(user = 'tenant') {
  mock = await startMock();
  await mock.login(user);
}

describe('mock company features', () => {
  it('adds a person with a mailbox, and writes it down', async () => {
    await signedIn();
    const added = await mock.post('/api/v1/people', { name: 'Bao', mailbox: { address: 'bao@example.com' } });
    expect(added.status).toBe(201);
    expect(added.data.password.length).toBeGreaterThanOrEqual(10);
    expect(added.data.mailboxes.map(({ address }) => address)).toEqual(['bao@example.com']);
    expect((await mock.get('/api/v1/people')).data.items.map(({ userName }) => userName)).toContain('bao@example.com');
    expect((await mock.get('/api/v1/audit?action=people.add')).data.items[0].object).toBe('bao@example.com');
  });

  it('refuses a person on a domain the company does not have', async () => {
    await signedIn();
    const refused = await mock.post('/api/v1/people', { mailbox: { address: 'bao@elsewhere.example' } });
    expect(refused.data.errors[0].field).toBe('address');
  });

  it('asks for the second step once there is one', async () => {
    await signedIn();
    const added = await mock.post('/api/v1/me/second-factors/authenticator-app', { secret: 'x', code: '123456', password: 'eggmail' });
    expect(added.data.recoveryCodes).toHaveLength(10);
    const post = (path, body, cookie = '') =>
      fetch(`${mock.base}${path}`, { method: 'POST', headers: { 'Content-Type': 'application/json', Cookie: cookie }, body: JSON.stringify(body) });
    const first = await post('/api/v1/session', { user: 'tenant', password: 'eggmail' });
    const cookie = first.headers.get('set-cookie').split(';')[0];
    expect((await first.json()).secondStep.kinds).toEqual(['authenticator_app']);
    expect((await fetch(`${mock.base}/api/v1/me`, { headers: { Cookie: cookie } })).status).toBe(401);
    expect((await post('/api/v1/session/second-step', { code: '000000' }, cookie)).status).toBe(401);
    expect((await post('/api/v1/session/second-step', { code: '123456' }, cookie)).status).toBe(200);
  });

  it('keeps rules, groups and holds for each tenant', async () => {
    await signedIn('admin');
    expect((await mock.get('/api/v1/groups')).data.items).toHaveLength(1);
    mock.setTenant('t_globex');
    expect((await mock.get('/api/v1/groups')).data.items).toHaveLength(0);
    expect((await mock.post('/api/v1/holds', { name: 'Case 1' })).status).toBe(201);
    mock.setTenant('t_acme');
    expect((await mock.get('/api/v1/holds')).data.items).toHaveLength(0);
  });
});
