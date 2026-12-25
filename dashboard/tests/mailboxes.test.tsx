import { describe, expect, it } from 'vitest';
import { fireEvent, screen, waitFor, within } from '@testing-library/dom';
import Mailboxes from '../src/pages/Mailboxes';
import { json, mockFetch, openForm, problem, renderWithApp } from './helpers';
import type { RecordedCall } from './helpers';
import { GIB, domains, mailbox, people } from './mailboxFixtures';

const PATH = '/api/v1/mailboxes';
const page = (items: unknown[], next_cursor: string | null = null) => ({ items, next_cursor });
const type = (label: string, value: string) => fireEvent.input(screen.getByLabelText(label), { target: { value } });
const choose = (label: string, value: string) => fireEvent.change(screen.getByLabelText(label), { target: { value } });
const optionsOf = (label: string) => [...(screen.getByLabelText(label) as HTMLSelectElement).options].map((option) => option.textContent);

function routes(extra: Record<string, unknown> = {}) {
  return { 'GET /api/v1/domains': domains, [`GET ${PATH}`]: page([mailbox]), 'GET /api/v1/people': { items: people, next_cursor: null }, ...extra };
}

describe('Mailboxes page', () => {
  it('lists mailboxes with a link to each one, its status and its limit', async () => {
    mockFetch(routes({ [`GET ${PATH}`]: page([mailbox, { ...mailbox, id: 'mb2', address: 'jobs@example.com', status: 'suspended', quotaBytes: 5 * GIB }]) }));
    renderWithApp(() => <Mailboxes />);
    const table = await screen.findByRole('table', { name: 'Mailboxes' });
    expect(within(table).getByRole('link', { name: 'hello@example.com' }).getAttribute('href')).toBe('/mailboxes/mb1');
    expect(within(table).getByRole('row', { name: /hello/ }).textContent).toContain('Default');
    const jobs = within(table).getByRole('row', { name: /jobs/ });
    expect(jobs.textContent).toContain('suspended');
    expect(jobs.textContent).toContain('5.0 GiB');
  });

  it('filters by domain and status, and loads more', async () => {
    const m = mockFetch(
      routes({
        [`GET ${PATH}`]: ({ query }: RecordedCall) => (query.get('cursor') ? page([{ ...mailbox, id: 'mb9', address: 'zoe@example.com' }]) : page([mailbox], 'next')),
      }),
    );
    renderWithApp(() => <Mailboxes />);
    fireEvent.click(await screen.findByRole('button', { name: 'Load more' }));
    expect(await screen.findByRole('link', { name: 'zoe@example.com' })).toBeTruthy();
    expect(screen.getByRole('link', { name: 'hello@example.com' })).toBeTruthy();

    choose('Domain shown', 'd2');
    fireEvent.click(screen.getByRole('button', { name: 'Deleted' }));
    await waitFor(() => {
      const last = m.callsTo('GET', PATH).at(-1)!;
      expect([last.query.get('domainId'), last.query.get('status'), last.query.get('cursor')]).toEqual(['d2', 'deleted', null]);
    });
    expect(m.callsTo('GET', PATH)[0].query.get('status')).toBeNull();
  });

  it('tells an empty list from a filter that matches nothing', async () => {
    mockFetch(routes({ [`GET ${PATH}`]: page([]) }));
    renderWithApp(() => <Mailboxes />);
    expect(await screen.findByText('No mailboxes yet')).toBeTruthy();
    fireEvent.click(screen.getByRole('button', { name: 'Suspended' }));
    expect(await screen.findByText('No mailbox matches')).toBeTruthy();
  });

  it('asks for a domain first', async () => {
    mockFetch(routes({ 'GET /api/v1/domains': [], [`GET ${PATH}`]: page([]) }));
    renderWithApp(() => <Mailboxes />);
    await screen.findByText('No mailboxes yet');
    await openForm('New mailbox');
    expect(screen.getByText('Add a domain first')).toBeTruthy();
    expect(screen.queryByRole('button', { name: 'Create mailbox' })).toBeNull();
  });

  it('checks the form before sending it', async () => {
    const m = mockFetch(routes());
    renderWithApp(() => <Mailboxes />);
    await openForm('New mailbox');
    const create = await screen.findByRole('button', { name: 'Create mailbox' });
    fireEvent.click(create);
    expect(await screen.findByText('Enter the part before the @.')).toBeTruthy();
    type('Name before the @', 'anna+x');
    type('Storage limit in GiB (optional)', 'lots');
    fireEvent.click(create);
    expect(await screen.findByText(/Use letters a to z/)).toBeTruthy();
    expect(screen.getByText(/Enter a number of GiB/)).toBeTruthy();
    expect(m.callsTo('POST', PATH)).toHaveLength(0);
  });

  it('lets an administrator create a mailbox for a person and opens it', async () => {
    const m = mockFetch(routes({ [`POST ${PATH}`]: () => json({ ...mailbox, id: 'mb7' }, 201) }));
    renderWithApp(() => <Mailboxes />, { role: 'admin' });
    await openForm('New mailbox');
    await screen.findByRole('option', { name: 'lan' });
    expect(optionsOf('Person who uses it')).toEqual(['Nobody yet', 'mai', 'lan']);
    expect(screen.queryByLabelText('What they may do')).toBeNull();
    type('Name before the @', 'anna');
    choose('Domain', 'example.org');
    type('Display name (optional)', ' Anna Lee ');
    type('Storage limit in GiB (optional)', '2,5');
    choose('Person who uses it', 'u_lan');
    choose('What they may do', 'read');
    fireEvent.click(screen.getByRole('button', { name: 'Create mailbox' }));
    await waitFor(() => expect(window.location.pathname).toBe('/mailboxes/mb7'));
    expect(m.callsTo('GET', '/api/v1/people')).toHaveLength(1);
    expect(m.callsTo('POST', PATH)[0].body).toEqual({
      address: 'anna@example.org',
      displayName: 'Anna Lee',
      quotaBytes: 2.5 * GIB,
      members: [{ userId: 'u_lan', permission: 'read' }],
    });
  });

  it('offers only themself to somebody without the right to see people', async () => {
    const m = mockFetch(routes());
    renderWithApp(() => <Mailboxes />, { me: { user: 'tenant', userId: 'u_tenant', role: 'tenant', tenantId: 't_1', csrfToken: 'c', scopes: ['mailboxes'] } });
    await openForm('New mailbox');
    await screen.findByRole('option', { name: 'Me (tenant)' });
    expect(optionsOf('Person who uses it')).toEqual(['Nobody yet', 'Me (tenant)']);
    expect(m.callsTo('GET', '/api/v1/people')).toHaveLength(0);
  });

  it('shows who has an address already and field errors next to their fields', async () => {
    let answer = () => problem(409, 'conflict', { detail: 'info@example.com already belongs to a mailbox.', reason: 'address_taken', id: 'mb1' });
    mockFetch(routes({ [`POST ${PATH}`]: () => answer() }));
    renderWithApp(() => <Mailboxes />);
    await openForm('New mailbox');
    const create = await screen.findByRole('button', { name: 'Create mailbox' });
    type('Name before the @', 'info');
    fireEvent.click(create);
    expect(await screen.findByText(/info@example\.com already belongs to a mailbox/)).toBeTruthy();

    answer = () => problem(400, 'validation_failed', { errors: [{ field: 'quotaBytes', message: 'Only an administrator of the server can set more than 10737418240.' }] });
    fireEvent.click(create);
    expect(await screen.findByText(/Only an administrator of the server/)).toBeTruthy();
    expect(screen.getByLabelText('Storage limit in GiB (optional)').getAttribute('aria-invalid')).toBe('true');
    expect(screen.queryByText(/Some of the values are not valid/)).toBeNull();
  });
});
