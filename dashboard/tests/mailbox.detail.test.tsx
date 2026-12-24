import { describe, expect, it } from 'vitest';
import { fireEvent, screen, waitFor, within } from '@testing-library/dom';
import MailboxDetail from '../src/pages/MailboxDetail';
import type { Mailbox } from '../src/api/types';
import { json, mockFetch, problem, renderWithApp } from './helpers';
import type { RecordedCall } from './helpers';
import { GIB, mailbox, people } from './mailboxFixtures';

const PATH = '/api/v1/mailboxes/mb1';
const type = (label: string, value: string) => fireEvent.input(screen.getByLabelText(label), { target: { value } });
const click = (name: string) => fireEvent.click(screen.getByRole('button', { name }));

function open(over: Partial<Mailbox> = {}, extra: Record<string, unknown> = {}, role: 'admin' | 'tenant' = 'admin') {
  let stored: Mailbox = { ...mailbox, ...over };
  const change = (next: Partial<Mailbox>) => {
    stored = { ...stored, ...next };
    return json(stored);
  };
  const m = mockFetch({
    [`GET ${PATH}`]: () => stored,
    [`PATCH ${PATH}`]: ({ body }: RecordedCall) => change(body as Partial<Mailbox>),
    [`DELETE ${PATH}`]: () => {
      change({ status: 'deleted', deletedAt: '2026-10-20T09:00:00.000Z' });
      return undefined;
    },
    [`POST ${PATH}/restore`]: () => change({ status: 'active', deletedAt: null }),
    [`POST ${PATH}/aliases`]: ({ body }: RecordedCall) => change({ aliases: [...stored.aliases!, (body as { address: string }).address] }),
    [`DELETE ${PATH}/aliases/:address`]: (_call: RecordedCall, { address }: Record<string, string>) => {
      change({ aliases: stored.aliases!.filter((alias) => alias !== address) });
      return undefined;
    },
    [`PUT ${PATH}/members/:userId`]: ({ body }: RecordedCall, { userId }: Record<string, string>) => {
      const { permission } = body as { permission: 'read' | 'send' | 'manage' };
      const member = { userId, userName: userId.replace('u_', ''), permission };
      change({ members: [...stored.members!.filter((one) => one.userId !== userId), member] });
      return json(member);
    },
    [`DELETE ${PATH}/members/:userId`]: (_call: RecordedCall, { userId }: Record<string, string>) => {
      change({ members: stored.members!.filter((one) => one.userId !== userId) });
      return undefined;
    },
    'GET /api/v1/people': { items: people, next_cursor: null },
    ...extra,
  });
  renderWithApp(() => <MailboxDetail id="mb1" />, { role });
  return m;
}

describe('Mailbox page', () => {
  it('shows people and other addresses, and links to the mail only for somebody who may read it', async () => {
    open();
    expect(await screen.findByRole('heading', { name: 'hello@example.com' })).toBeTruthy();
    expect(screen.getByRole('table', { name: 'People who use this mailbox' }).textContent).toContain('mai');
    expect(screen.getByText('info@example.com')).toBeTruthy();
    expect(screen.queryByRole('link', { name: 'Open the mail' })).toBeNull();
  });

  it('links a member to the mailbox in the webmail', async () => {
    open({ members: [{ userId: 'u_tenant', userName: 'tenant', permission: 'manage' }] }, {}, 'tenant');
    expect((await screen.findByRole('link', { name: 'Open the mail' })).getAttribute('href')).toBe('/mail/mb1/inbox');
  });

  it('gives a person access, changes it and takes it away', async () => {
    const m = open();
    await screen.findByRole('option', { name: 'lan' });
    expect([...(screen.getByLabelText('Person') as HTMLSelectElement).options].map((one) => one.textContent)).toEqual(['Choose a person', 'lan']);
    fireEvent.change(screen.getByLabelText('Person'), { target: { value: 'u_lan' } });
    click('Add person');
    expect(await screen.findByText('lan can use this mailbox now.')).toBeTruthy();
    expect(m.callsTo('PUT', `${PATH}/members/u_lan`)[0].body).toEqual({ permission: 'send' });
    expect(await screen.findByText(/Everybody of this tenant can use it/)).toBeTruthy();

    fireEvent.change(screen.getByLabelText('What mai may do'), { target: { value: 'read' } });
    expect(await screen.findByText('The access of mai was changed.')).toBeTruthy();
    expect(m.callsTo('PUT', `${PATH}/members/u_mai`)[0].body).toEqual({ permission: 'read' });

    click('Remove mai');
    expect(await screen.findByText('mai can no longer open this mailbox.')).toBeTruthy();
    await waitFor(() => expect(screen.queryByLabelText('What mai may do')).toBeNull());
  });

  it('says when nobody can read the mail', async () => {
    open({ members: [] });
    expect(await screen.findByText('Nobody can read this mailbox')).toBeTruthy();
  });

  it('removes another address', async () => {
    const m = open();
    await screen.findByText('info@example.com');
    click('Remove info@example.com');
    expect(await screen.findByText('info@example.com was removed.')).toBeTruthy();
    expect(m.calls.some((call) => call.method === 'DELETE' && call.path === `${PATH}/aliases/info%40example.com`)).toBe(true);
  });

  it('sends a new address in lower case and shows a conflict', async () => {
    let isTaken = true;
    const m = open(
      {},
      {
        [`POST ${PATH}/aliases`]: () => (isTaken ? problem(409, 'conflict', { detail: 'sales@example.com already belongs to a mailbox.', reason: 'address_taken' }) : json(mailbox)),
      },
    );
    await screen.findByText('info@example.com');
    type('Address', ' Sales@Example.com ');
    click('Add address');
    expect(await screen.findByText(/sales@example\.com already belongs to a mailbox/)).toBeTruthy();
    isTaken = false;
    click('Add address');
    expect(await screen.findByText('Mail to sales@example.com arrives here now.')).toBeTruthy();
    expect(m.callsTo('POST', `${PATH}/aliases`)[0].body).toEqual({ address: 'sales@example.com' });
    expect((screen.getByLabelText('Address') as HTMLInputElement).value).toBe('');
  });

  it('saves only the settings that changed, and clears a limit with an empty field', async () => {
    const m = open({ quotaBytes: 5 * GIB, dailySendLimit: 200 });
    const save = (await screen.findByRole('button', { name: 'Save' })) as HTMLButtonElement;
    expect(save.disabled).toBe(true);
    type('Storage limit in GiB (optional)', '');
    type('Messages it may send a day (optional)', '0');
    fireEvent.click(save);
    expect(await screen.findByText('The settings were saved.')).toBeTruthy();
    expect(m.callsTo('PATCH', PATH)[0].body).toEqual({ quotaBytes: null, dailySendLimit: 0 });
  });

  it('refuses limits that are not numbers before sending them', async () => {
    const m = open();
    await screen.findByRole('button', { name: 'Save' });
    type('Storage limit in GiB (optional)', '-1');
    type('Messages it may send a day (optional)', '1.5');
    click('Save');
    expect(await screen.findByText(/Enter a number of GiB/)).toBeTruthy();
    expect(screen.getByText(/Enter a whole number from 0 to 1000000/)).toBeTruthy();
    expect(m.callsTo('PATCH', PATH)).toHaveLength(0);
  });

  it('suspends and activates', async () => {
    const m = open();
    await screen.findByRole('button', { name: 'Suspend mailbox' });
    click('Suspend mailbox');
    expect(await screen.findByText('The mailbox is suspended.')).toBeTruthy();
    fireEvent.click(await screen.findByRole('button', { name: 'Activate mailbox' }));
    expect(await screen.findByText('The mailbox is active again.')).toBeTruthy();
    expect(m.callsTo('PATCH', PATH).map((call) => call.body)).toEqual([{ status: 'suspended' }, { status: 'active' }]);
  });

  it('deletes after a confirmation, then offers only to restore', async () => {
    const m = open();
    await screen.findByRole('button', { name: 'Delete mailbox' });
    click('Delete mailbox');
    const dialog = await screen.findByRole('dialog');
    expect(m.callsTo('DELETE', PATH)).toHaveLength(0);
    fireEvent.click(within(dialog).getByRole('button', { name: 'Delete mailbox' }));
    expect(await screen.findByText('This mailbox is deleted')).toBeTruthy();
    expect(screen.queryByRole('button', { name: 'Save' })).toBeNull();
    click('Restore mailbox');
    expect(await screen.findByText('The mailbox was restored.')).toBeTruthy();
    expect(await screen.findByRole('button', { name: 'Delete mailbox' })).toBeTruthy();
  });

  it('says when a mailbox is gone', async () => {
    mockFetch({ [`GET ${PATH}`]: () => problem(404, 'not_found') });
    renderWithApp(() => <MailboxDetail id="mb1" />);
    expect(await screen.findByText(/That item was not found/)).toBeTruthy();
  });
});
