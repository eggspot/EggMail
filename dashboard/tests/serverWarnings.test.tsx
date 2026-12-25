import { describe, expect, it } from 'vitest';
import { screen } from '@testing-library/dom';
import { ServerWarnings } from '../src/components/ServerWarnings';
import { HistoryGate } from '../src/components/HistoryGate';
import { makeCapabilities, renderWithApp } from './helpers';

const syncOff = { code: 'sqlite_sync_off', message: 'SQLite runs with synchronous=OFF.' };

describe('warnings about the server', () => {
  it('are not there without a reason', () => {
    renderWithApp(() => <ServerWarnings />, { role: 'admin' });
    expect(document.querySelector('.banner')).toBeNull();
  });

  it('say in plain words what can be lost and how to change it', () => {
    renderWithApp(() => <ServerWarnings />, { role: 'admin', capabilities: makeCapabilities({ warnings: [syncOff] }) });
    const alert = screen.getByRole('alert');
    expect(alert.getAttribute('data-warning')).toBe('sqlite_sync_off');
    expect(alert.textContent).toContain('Mail can be lost in a power cut');
    expect(alert.textContent).toContain('Sqlite:SyncMode');
  });

  it('are for the operator, not for an administrator of a company', () => {
    renderWithApp(() => <ServerWarnings />, { capabilities: makeCapabilities({ warnings: [syncOff] }) });
    expect(screen.queryByRole('alert')).toBeNull();
  });

  it('are polite when nothing is lost', () => {
    renderWithApp(() => <ServerWarnings />, { role: 'admin', capabilities: makeCapabilities({ warnings: [{ code: 'certificate_expiring', message: 'Certificate expires in 9 days.' }] }) });
    expect(screen.getByRole('status').textContent).toContain('Certificate expires in 9 days.');
    expect(screen.queryByRole('alert')).toBeNull();
  });
});

describe('certificate (ACME) warnings', () => {
  it('shows the pending and failing states with a readable title and the server text', () => {
    renderWithApp(() => <ServerWarnings />, {
      role: 'admin',
      capabilities: makeCapabilities({
        warnings: [
          { code: 'acme_pending', message: 'The certificate for mail.example.com is being requested.' },
          { code: 'acme_failing', message: 'Last error: Timeout during connect. Next attempt: 2026-10-15 08:30 UTC.' },
        ],
      }),
    });
    const banners = screen.getAllByRole('status');
    expect(banners).toHaveLength(2);
    expect(banners[0].textContent).toContain('Certificate pending');
    expect(banners[0].textContent).toContain('being requested');
    expect(banners[1].textContent).toContain('Certificate request failing');
    expect(banners[1].textContent).toContain('Next attempt: 2026-10-15 08:30 UTC.');
  });
});

describe('history mode adaptation', () => {
  it('shows an explanatory empty state instead of children when history is statsonly', () => {
    renderWithApp(
      () => <HistoryGate what="Message search">{() => <p>per-message content</p>}</HistoryGate>,
      { mode: 'statsonly' },
    );
    expect(screen.queryByText('per-message content')).toBeNull();
    expect(screen.getByRole('heading', { name: /history is not recorded/i })).toBeTruthy();
    expect(screen.getByText(/Message search needs per-message history/)).toBeTruthy();
    expect(document.body.textContent).toContain('History:Mode=StatsOnly');
  });

  it('renders children when history is full', () => {
    renderWithApp(
      () => <HistoryGate>{() => <p>per-message content</p>}</HistoryGate>,
      { mode: 'full' },
    );
    expect(screen.getByText('per-message content')).toBeTruthy();
  });

  it('adapts to history.mode only and never to the backend name', () => {
    for (const backend of ['sqlite', 'postgres', 'something-new']) {
      const { unmount } = renderWithApp(
        () => <HistoryGate>{() => <p>content-{backend}</p>}</HistoryGate>,
        { mode: 'full', capabilities: makeCapabilities({ backend, mode: 'full' }) },
      );
      expect(screen.getByText(`content-${backend}`)).toBeTruthy();
      unmount();
    }
    for (const backend of ['sqlite', 'postgres']) {
      const { unmount } = renderWithApp(
        () => <HistoryGate>{() => <p>hidden</p>}</HistoryGate>,
        { mode: 'statsonly', capabilities: makeCapabilities({ backend, mode: 'statsonly' }) },
      );
      expect(screen.queryByText('hidden')).toBeNull();
      unmount();
    }
  });
});
