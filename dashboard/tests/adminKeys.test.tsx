import { describe, expect, it } from 'vitest';
import { fireEvent, screen, waitFor, within } from '@testing-library/dom';
import AdminKeys from '../src/pages/admin/AdminKeys';
import LinkedServers from '../src/pages/admin/LinkedServers';
import type { LinkedServer } from '../src/api/types';
import { json, mockFetch, openForm, problem, renderWithApp } from './helpers';

const KEYS = '/api/v1/admin/api-keys';
const SERVERS = '/api/v1/admin/linked-servers';
const portal = { id: 'k1', name: 'Customer portal', prefix: 'egma_7f3k', scopes: ['tenants', 'mailboxes'], createdAt: '2026-09-01T00:00:00.000Z', lastUsedAt: null };

describe('Admin keys page', () => {
  it('lists keys and says where they are accepted', async () => {
    mockFetch({ [`GET ${KEYS}`]: [portal] });
    renderWithApp(() => <AdminKeys />, { role: 'admin' });
    const table = await screen.findByRole('table', { name: 'Admin keys' });
    expect(table.textContent).toContain('egma_7f3k');
    expect(screen.getByText('Api:AdminKeyAllowedNetworks')).toBeTruthy();
  });

  it('creates a key with the chosen scopes and shows it once', async () => {
    const m = mockFetch({ [`GET ${KEYS}`]: [], [`POST ${KEYS}`]: () => json({ ...portal, key: 'egma_7f3k_SECRET' }, 201) });
    renderWithApp(() => <AdminKeys />, { role: 'admin' });
    await screen.findByText('No Admin keys');
    await openForm('New Admin key');
    fireEvent.input(screen.getByLabelText('Key name'), { target: { value: 'Customer portal' } });
    fireEvent.click(screen.getByRole('checkbox', { name: /^usage / }));
    fireEvent.click(screen.getByRole('button', { name: 'Create Admin key' }));
    expect((await screen.findByTestId('secret-value')).textContent).toBe('egma_7f3k_SECRET');
    const { name, scopes } = m.callsTo('POST', KEYS)[0].body as { name: string; scopes: string[] };
    expect(name).toBe('Customer portal');
    expect([...scopes].sort()).toEqual(['domains', 'mailboxes', 'tenants', 'usage', 'users']);
    fireEvent.click(screen.getByRole('button', { name: 'I have saved it' }));
    expect(document.body.textContent).not.toContain('SECRET');
  });

  it('revokes a key after a confirmation', async () => {
    const m = mockFetch({ [`GET ${KEYS}`]: [portal], [`DELETE ${KEYS}/:id`]: () => undefined });
    renderWithApp(() => <AdminKeys />, { role: 'admin' });
    fireEvent.click(await screen.findByRole('button', { name: 'Revoke Admin key Customer portal' }));
    fireEvent.click(within(await screen.findByRole('dialog')).getByRole('button', { name: 'Revoke key' }));
    await waitFor(() => expect(m.callsTo('DELETE', `${KEYS}/k1`)).toHaveLength(1));
  });
});

const study: LinkedServer = {
  id: 's1',
  name: 'study',
  domain: 'home.example.net',
  addresses: ['anna@home.example.net'],
  waitingMessages: 12,
  waitingBytes: 2 * 1024 ** 2,
  sentToday: 4,
  createdAt: '2026-10-01T09:00:00.000Z',
  lastConnectedAt: null,
};

describe('Linked servers page', () => {
  it('shows the addresses, the mail that waits and a server that never connected', async () => {
    mockFetch({ [`GET ${SERVERS}`]: { items: [study], next_cursor: null } });
    renderWithApp(() => <LinkedServers />, { role: 'admin' });
    const row = await screen.findByRole('row', { name: /study/ });
    expect(row.textContent).toContain('home.example.net');
    expect(row.textContent).toContain('anna@home.example.net');
    expect(row.textContent).toContain('12 (2.0 MiB)');
    expect(row.textContent).toContain('Never');
  });

  it('explains how to link one when there is none', async () => {
    mockFetch({ [`GET ${SERVERS}`]: { items: [], next_cursor: null } });
    renderWithApp(() => <LinkedServers />, { role: 'admin' });
    expect(await screen.findByText('mta connect')).toBeTruthy();
  });

  it('removes a server after a confirmation and keeps the dialog open when that fails', async () => {
    let servers = [study];
    let isBroken = true;
    const m = mockFetch({
      [`GET ${SERVERS}`]: () => ({ items: servers, next_cursor: null }),
      [`DELETE ${SERVERS}/:id`]: () => {
        if (isBroken) return problem(500, 'server_error');
        servers = [];
        return undefined;
      },
    });
    renderWithApp(() => <LinkedServers />, { role: 'admin' });
    fireEvent.click(await screen.findByRole('button', { name: 'Remove study' }));
    const remove = within(await screen.findByRole('dialog')).getByRole('button', { name: 'Remove server' });
    fireEvent.click(remove);
    expect(await within(screen.getByRole('dialog')).findByText(/unexpected error/)).toBeTruthy();
    isBroken = false;
    fireEvent.click(remove);
    expect(await screen.findByText('study was removed.')).toBeTruthy();
    expect(await screen.findByText('No linked servers')).toBeTruthy();
    expect(m.callsTo('DELETE', `${SERVERS}/s1`)).toHaveLength(2);
  });
});
