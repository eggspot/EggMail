import { describe, expect, it } from 'vitest';
import { fireEvent, screen, waitFor, within } from '@testing-library/dom';
import PlatformAudit from '../src/pages/admin/PlatformAudit';
import SendingAddresses from '../src/pages/admin/SendingAddresses';
import AuditLog from '../src/pages/company/AuditLog';
import Compliance from '../src/pages/company/Compliance';
import DmarcReports from '../src/pages/company/DmarcReports';
import SignIn from '../src/pages/company/SignIn';
import { endOfDay, startOfDay } from '../src/lib/times';
import type { RecordedCall } from './helpers';
import { json, mockFetch, openForm, renderWithApp } from './helpers';
import { mailbox } from './mailboxFixtures';
import { listed, policy } from './companyFixtures';

const type = (label: string, value: string) => fireEvent.input(screen.getByLabelText(label), { target: { value } });
const click = (name: string) => fireEvent.click(screen.getByRole('button', { name }));

const entry = {
  id: 'a1',
  at: '2026-10-12T07:00:00.000Z',
  tenantId: 't_1',
  actorKind: 'api_key',
  actorId: null,
  actor: 'directory',
  address: '192.0.2.1',
  action: 'people.add',
  objectKind: 'person',
  objectId: 'u1',
  object: 'anna@example.com',
  detail: { role: 'member', scopes: ['people', 'domains'], note: null },
};

describe('days in a search', () => {
  it('cover the whole last day', () => {
    expect(startOfDay('')).toBeUndefined();
    expect(endOfDay('')).toBeUndefined();
    const hours = (Date.parse(endOfDay('2026-10-12') ?? '') - Date.parse(startOfDay('2026-10-12') ?? '')) / 3_600_000;
    expect(hours).toBe(24);
  });
});

describe('Audit log page', () => {
  it('shows who did what, and searches', async () => {
    const m = mockFetch({ 'GET /api/v1/audit': ({ query }: RecordedCall) => listed(query.get('actor') === 'nobody' ? [] : [entry]) });
    renderWithApp(() => <AuditLog />);
    const table = await screen.findByRole('table', { name: 'Audit log' });
    expect(table.textContent).toContain('API key, 192.0.2.1');
    expect(table.textContent).toContain('Mail only; Scopes: people, domains');
    type('Who', 'nobody');
    click('Search');
    expect(await screen.findByText('Nothing matches')).toBeTruthy();
    expect(m.callsTo('GET', '/api/v1/audit').at(-1)?.query.get('actor')).toBe('nobody');
  });

  it('shows the operator every tenant, or one', async () => {
    const m = mockFetch({ 'GET /api/v1/admin/audit': listed([entry]) });
    renderWithApp(() => <PlatformAudit />, { role: 'admin', tenants: [{ id: 't_1', name: 'Acme Corp', status: 'active' }] });
    await screen.findByRole('table', { name: 'Audit log' });
    fireEvent.change(screen.getByLabelText('Tenant'), { target: { value: 't_1' } });
    await waitFor(() => expect(m.callsTo('GET', '/api/v1/admin/audit').at(-1)?.query.get('tenantId')).toBe('t_1'));
  });
});

describe('Retention and holds page', () => {
  const routes = (extra: Record<string, unknown> = {}) => ({
    'GET /api/v1/policy': policy,
    'GET /api/v1/holds': listed([]),
    'GET /api/v1/mailboxes': listed([mailbox]),
    ...extra,
  });

  it('keeps mail for ever when the field is empty', async () => {
    const m = mockFetch(routes({ 'PATCH /api/v1/policy': policy }));
    renderWithApp(() => <Compliance />);
    await screen.findByLabelText('Delete all mail after days');
    type('Empty Spam and Trash after days', '14');
    click('Save');
    expect(await screen.findByText(/Saved\. Old mail/)).toBeTruthy();
    expect(m.callsTo('PATCH', '/api/v1/policy')[0].body).toEqual({ keepsMailDays: null, keepsDiscardedDays: 14, keepsAuditDays: 400 });
  });

  it('holds chosen mailboxes and releases after a question', async () => {
    const stored: { id: string; name: string; releasedAt: string | null }[] = [];
    const m = mockFetch(
      routes({
        'GET /api/v1/holds': () => listed(stored),
        'POST /api/v1/holds': ({ body }: RecordedCall) => {
          stored.push({ id: 'h1', createdBy: 'tenant', createdAt: '2026-10-12T07:00:00.000Z', releasedAt: null, ...(body as { name: string }) } as never);
          return json(stored[0], 201);
        },
        'DELETE /api/v1/holds/:id': () => {
          stored[0].releasedAt = '2026-10-13T07:00:00.000Z';
          return undefined;
        },
      }),
    );
    renderWithApp(() => <Compliance />);
    await openForm('New hold');
    fireEvent.click(await screen.findByLabelText('Every mailbox, also new ones'));
    fireEvent.click(await screen.findByLabelText('hello@example.com'));
    type('Name of the hold', 'Case 1');
    click('Hold this mail');
    expect(await screen.findByText('"Case 1" holds mail from now on.')).toBeTruthy();
    expect(m.callsTo('POST', '/api/v1/holds')[0].body).toEqual({ name: 'Case 1', mailboxIds: ['mb1'] });
    expect((await screen.findByRole('table', { name: 'Legal holds' })).textContent).toContain('hello@example.com');
    click('Release Case 1');
    fireEvent.click(within(await screen.findByRole('dialog')).getByRole('button', { name: 'Release hold' }));
    expect(await screen.findByText('"Case 1" was released.')).toBeTruthy();
    await waitFor(() => expect(screen.queryByRole('button', { name: 'Release Case 1' })).toBeNull());
  });

  it('finds mail its owner deleted', async () => {
    const found = { mailboxId: 'mb1', mailbox: 'hello@example.com', id: 'm1', receivedAt: '2026-10-12T07:00:00.000Z', from: 'lan@example.net', subject: 'Contract', snippet: 'Here it is', size: 900, attachmentCount: 0, wasDeleted: true };
    const m = mockFetch(routes({ 'GET /api/v1/compliance/messages': listed([found]) }));
    renderWithApp(() => <Compliance />);
    await screen.findByLabelText('Words');
    type('Words', 'contract');
    click('Search');
    expect((await screen.findByRole('table', { name: 'Messages found' })).textContent).toContain('deleted by its owner');
    expect(m.callsTo('GET', '/api/v1/compliance/messages')[0].query.toString()).toBe('text=contract');
  });
});

describe('DMARC reports page', () => {
  const summary = { reportAddress: 'dmarc@example.com', messageCount: 0, passed: 0, refused: 0, sources: [], reports: [] };
  const routes = (known: object, extra: Record<string, unknown> = {}) => ({
    'GET /api/v1/domains/:id': { id: 'd1', name: 'example.com', status: 'verified', records: [] },
    'GET /api/v1/domains/:id/dmarc-reports': { ...summary, ...known },
    ...extra,
  });

  it('says where reports have to go when there are none', async () => {
    mockFetch(routes({}));
    renderWithApp(() => <DmarcReports id="d1" />);
    expect(await screen.findByText('dmarc@example.com')).toBeTruthy();
  });

  it('lists who sends with the name of the domain, and opens a report', async () => {
    const report = { id: 'r1', reporter: 'google.com', name: 'n', beginsAt: '2026-10-11T00:00:00Z', endsAt: '2026-10-12T00:00:00Z', receivedAt: '2026-10-12T05:00:00Z' };
    const source = { source: '203.0.113.77', messageCount: 12, passed: 0, refused: 12 };
    const row = { source: '203.0.113.77', messageCount: 12, disposition: 'reject', dkim: 'fail', spf: 'fail', headerFrom: 'example.com' };
    mockFetch(routes({ messageCount: 12, refused: 12, sources: [source], reports: [report] }, { 'GET /api/v1/domains/:id/dmarc-reports/:report': listed([row]) }));
    renderWithApp(() => <DmarcReports id="d1" />);
    expect((await screen.findByRole('table', { name: 'Senders' })).textContent).toContain('203.0.113.77');
    fireEvent.click(await screen.findByRole('button', { name: 'Open the report of google.com' }));
    expect((await screen.findByRole('table', { name: 'Rows of the report' })).textContent).toContain('refused');
  });
});

describe('Sign-in page', () => {
  const info = { provider: null, callbackUrl: 'https://mail.example.com/api/v1/session/oidc/callback', loginProvider: 'company-1', scimUrl: 'https://mail.example.com/scim/v2' };

  it('connects the service of the company', async () => {
    const m = mockFetch({ 'GET /api/v1/policy': policy, 'GET /api/v1/identity-provider': info, 'PUT /api/v1/identity-provider': info });
    renderWithApp(() => <SignIn />);
    await screen.findByText('https://mail.example.com/scim/v2');
    type('Name people see', 'Example Ltd');
    type('Issuer', 'https://login.example.net');
    type('Client id', 'eggmail');
    type('Client secret', 'from the service');
    click('Connect');
    expect(await screen.findByText('The service is connected.')).toBeTruthy();
    expect(m.callsTo('PUT', '/api/v1/identity-provider')[0].body).toEqual({
      name: 'Example Ltd',
      issuer: 'https://login.example.net',
      clientId: 'eggmail',
      clientSecret: 'from the service',
      linksByAddress: true,
      enabled: true,
    });
  });

  it('asks everybody for a second step', async () => {
    const m = mockFetch({ 'GET /api/v1/policy': policy, 'GET /api/v1/identity-provider': info, 'PATCH /api/v1/policy': policy });
    renderWithApp(() => <SignIn />);
    await screen.findByText('https://mail.example.com/scim/v2');
    fireEvent.click(screen.getByLabelText('Everybody needs a second step'));
    click('Save');
    expect(await screen.findByText('Saved.')).toBeTruthy();
    expect(m.callsTo('PATCH', '/api/v1/policy')[0].body).toMatchObject({ requiresSecondFactor: true, shortestPassword: 10 });
  });
});

describe('Sending addresses page', () => {
  it('adds an address and gives it to a tenant', async () => {
    const address = { id: 's1', name: 'Second', address: '192.0.2.25', hostName: 'out2.example.com', enabled: true, isOnThisServer: false, tenants: [], createdAt: '2026-10-12T07:00:00.000Z' };
    const stored: unknown[] = [];
    const m = mockFetch({
      'GET /api/v1/admin/sending-addresses': () => listed(stored),
      'POST /api/v1/admin/sending-addresses': () => {
        stored.push(address);
        return json(address, 201);
      },
      'PUT /api/v1/admin/tenants/:id/sending-address': { sendingAddressId: 's1' },
    });
    renderWithApp(() => <SendingAddresses />, { role: 'admin', tenants: [{ id: 't_1', name: 'Acme Corp', status: 'active' }] });
    await screen.findByText('Only the usual address');
    type('Name', 'Second');
    type('IP address', '192.0.2.25');
    type('Name in DNS', 'out2.example.com');
    click('Add address');
    expect((await screen.findByRole('table', { name: 'Sending addresses' })).textContent).toContain('not on this machine');
    await screen.findByRole('option', { name: 'Second (192.0.2.25)' });
    fireEvent.change(screen.getByLabelText('Acme Corp'), { target: { value: 's1' } });
    expect(await screen.findByText(/Acme Corp sends from 192\.0\.2\.25/)).toBeTruthy();
    expect(m.callsTo('PUT', '/api/v1/admin/tenants/t_1/sending-address')[0].body).toEqual({ sendingAddressId: 's1' });
  });
});
