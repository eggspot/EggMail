import { describe, expect, it } from 'vitest';
import { screen } from '@testing-library/dom';
import Overview from '../src/pages/Overview';
import { anna, boss, held, listed } from './companyFixtures';
import { domains } from './mailboxFixtures';
import { mockFetch, problem, renderWithApp } from './helpers';

const usage = { mailboxCount: 3, messageCount: 12, mailboxBytes: 1024, inboundBytes: 0, historyBytes: 0, totalBytes: 1024, quotaBytes: null, domains: [] };
const routes = (extra: Record<string, unknown> = {}) => ({
  'GET /api/v1/people': listed([anna, boss]),
  'GET /api/v1/domains': domains,
  'GET /api/v1/quarantine': listed([held]),
  'GET /api/v1/usage': usage,
  'GET /api/v1/audit': listed([]),
  'GET /api/v1/stats': { granularity: 'hour', rows: [] },
  'GET /api/v1/stats/recent-events': [],
  ...extra,
});

describe('the overview of a company', () => {
  it('says what waits, and leads there', async () => {
    mockFetch(routes());
    renderWithApp(() => <Overview />);
    expect((await screen.findByRole('link', { name: /^Review: 1 message is held in quarantine/ })).getAttribute('href')).toBe('/quarantine');
    expect(screen.getByRole('link', { name: /without a second step/ }).getAttribute('href')).toBe('/people?show=unprotected');
  });

  it('never says that all is well when it could not look', async () => {
    mockFetch(routes({ 'GET /api/v1/domains': () => problem(500, 'server_error') }));
    renderWithApp(() => <Overview />);
    expect(await screen.findByText('Not everything could be checked')).toBeTruthy();
    expect(screen.queryByText('All in order')).toBeNull();
    expect(screen.queryByText('Nothing needs you')).toBeNull();
  });

  it('asks only for what the rights of the reader allow', async () => {
    const m = mockFetch(routes());
    renderWithApp(() => <Overview />, { me: { user: 'it', userId: 'u_it', role: 'tenant', tenantId: 't_1', csrfToken: 'c', scopes: ['domains'] } });
    await screen.findByRole('link', { name: /Domains/ });
    expect(screen.queryByRole('link', { name: /Mailboxes/ })).toBeNull();
    expect(m.calls.map(({ path }) => path).sort()).toEqual(['/api/v1/domains', '/api/v1/usage']);
  });
});
