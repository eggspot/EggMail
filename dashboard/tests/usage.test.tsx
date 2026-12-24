import { describe, expect, it } from 'vitest';
import { fireEvent, screen, within } from '@testing-library/dom';
import Usage from '../src/pages/Usage';
import UsageByTenant from '../src/pages/admin/UsageByTenant';
import type { UsageAmounts } from '../src/api/types';
import { mockFetch, problem, renderWithApp } from './helpers';
import type { RecordedCall } from './helpers';
import { GIB } from './mailboxFixtures';

const amounts: UsageAmounts = { mailboxCount: 3, messageCount: 1200, mailboxBytes: 6 * GIB, inboundBytes: GIB, historyBytes: 2 * GIB, totalBytes: 9 * GIB };
const nothing: UsageAmounts = { mailboxCount: 0, messageCount: 0, mailboxBytes: 0, inboundBytes: 0, historyBytes: 0, totalBytes: 0 };
const usage = {
  ...amounts,
  quotaBytes: 8 * GIB,
  domains: [
    { domainId: 'd1', domain: 'example.com', ...amounts },
    { domainId: null, domain: null, ...nothing },
  ],
};
const mailboxRow = { mailboxId: 'mb1', domainId: 'd1', address: 'hello@example.com', status: 'active', quotaBytes: 10 * GIB, usedBytes: 9.5 * GIB, messageCount: 1200 };
const day = (name: string, totalBytes: number) => ({ day: name, tenantId: 't_1', ...amounts, totalBytes });

function routes(extra: Record<string, unknown> = {}) {
  return {
    'GET /api/v1/usage': usage,
    'GET /api/v1/usage/daily': { items: [day('2026-10-01', 4 * GIB), day('2026-10-02', 9 * GIB)], next_cursor: null },
    'GET /api/v1/usage/mailboxes': { items: [mailboxRow], next_cursor: null },
    ...extra,
  };
}

describe('Storage use page', () => {
  it('shows the totals and how much of the limit is taken', async () => {
    mockFetch(routes());
    renderWithApp(() => <Usage />);
    const summary = await screen.findByRole('region', { name: 'Summary' });
    expect(summary.textContent).toContain('9.0 GiB');
    const meter = screen.getByLabelText('Storage used by all mailboxes');
    expect(meter.getAttribute('value')).toBe(String(6 * GIB));
    expect(screen.getAllByText('6.0 GiB of 8.0 GiB (75%)').length).toBeGreaterThan(0);
  });

  it('says so when a tenant has no limit', async () => {
    mockFetch(routes({ 'GET /api/v1/usage': { ...usage, quotaBytes: null } }));
    renderWithApp(() => <Usage />);
    expect(await screen.findByText('6.0 GiB, no limit')).toBeTruthy();
    expect(screen.queryByLabelText('Storage used by all mailboxes')).toBeNull();
  });

  it('draws one bar a day on a scale of round sizes, with the same figures in a table', async () => {
    const m = mockFetch(routes());
    renderWithApp(() => <Usage />);
    const chart = await screen.findByRole('img', { name: /9\.0 GiB on 2026-10-02, 4\.0 GiB on 2026-10-01/ });
    expect(chart.querySelectorAll('[data-period]')).toHaveLength(2);
    expect(chart.textContent).toContain('10.0 GiB');
    const table = screen.getByRole('table', { name: 'Storage used at the end of each day' });
    expect(within(table).getAllByRole('row')).toHaveLength(3);
    expect(m.callsTo('GET', '/api/v1/usage/daily')[0].query.get('by')).toBe('tenant');
  });

  it('explains an empty first day', async () => {
    mockFetch(routes({ 'GET /api/v1/usage/daily': { items: [], next_cursor: null } }));
    renderWithApp(() => <Usage />);
    expect(await screen.findByText(/after the first full day/)).toBeTruthy();
  });

  it('lists domains, with the content of deleted ones, and mailboxes with their own limit', async () => {
    mockFetch(routes());
    renderWithApp(() => <Usage />);
    const byDomain = await screen.findByRole('table', { name: 'Storage used by domain' });
    expect(within(byDomain).getByRole('row', { name: /example\.com/ }).textContent).toContain('2.0 GiB');
    expect(within(byDomain).getByRole('row', { name: /Deleted domains/ })).toBeTruthy();
    const byMailbox = await screen.findByRole('table', { name: 'Storage used by mailbox' });
    expect(within(byMailbox).getByRole('link', { name: 'hello@example.com' }).getAttribute('href')).toBe('/mailboxes/mb1');
    expect(byMailbox.textContent).toContain('9.5 GiB of 10.0 GiB (95%)');
  });

  it('keeps the other parts when one cannot be loaded', async () => {
    mockFetch(routes({ 'GET /api/v1/usage/daily': () => problem(500, 'server_error') }));
    renderWithApp(() => <Usage />);
    expect(await screen.findByRole('table', { name: 'Storage used by mailbox' })).toBeTruthy();
    expect(await screen.findByText(/unexpected error/)).toBeTruthy();
    expect(screen.getByRole('region', { name: 'Summary' })).toBeTruthy();
  });
});

describe('Storage by tenant page', () => {
  it('lists every tenant with its limit and loads more', async () => {
    mockFetch({
      'GET /api/v1/admin/usage': ({ query }: RecordedCall) =>
        query.get('cursor')
          ? { items: [{ tenantId: 't_2', name: 'Globex', quotaBytes: null, ...nothing }], next_cursor: null }
          : { items: [{ tenantId: 't_1', name: 'Acme Corp', quotaBytes: 8 * GIB, ...amounts }], next_cursor: 'more' },
    });
    renderWithApp(() => <UsageByTenant />, { role: 'admin' });
    const table = await screen.findByRole('table', { name: 'Storage used by tenant' });
    expect(within(table).getByRole('row', { name: /Acme Corp/ }).textContent).toContain('6.0 GiB of 8.0 GiB (75%)');
    fireEvent.click(screen.getByRole('button', { name: 'Load more' }));
    expect((await screen.findByRole('row', { name: /Globex/ })).textContent).toContain('no limit');
    expect(screen.getByRole('row', { name: /Acme Corp/ })).toBeTruthy();
  });
});
