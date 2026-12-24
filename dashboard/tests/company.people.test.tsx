import { describe, expect, it } from 'vitest';
import { fireEvent, screen, waitFor, within } from '@testing-library/dom';
import Groups, { addressesIn } from '../src/pages/company/Groups';
import People from '../src/pages/company/People';
import type { RecordedCall } from './helpers';
import { json, mockFetch, problem, renderWithApp } from './helpers';
import { domains } from './mailboxFixtures';
import { anna, boss, listed, team } from './companyFixtures';

const PEOPLE = '/api/v1/people';
const GROUPS = '/api/v1/groups';
const type = (label: string, value: string) => fireEvent.input(screen.getByLabelText(label), { target: { value } });
const choose = (label: string, value: string) => fireEvent.change(screen.getByLabelText(label), { target: { value } });
const click = (name: string) => fireEvent.click(screen.getByRole('button', { name }));
const confirm = async (name: string) => fireEvent.click(within(await screen.findByRole('dialog')).getByRole('button', { name }));

describe('People page', () => {
  const routes = (extra: Record<string, unknown> = {}) => ({ [`GET ${PEOPLE}`]: listed([anna, boss]), 'GET /api/v1/domains': domains, ...extra });

  it('shows who is in the company, their mailboxes and rights, and finds a person', async () => {
    mockFetch(routes());
    renderWithApp(() => <People />);
    const table = await screen.findByRole('table', { name: 'People' });
    const row = within(table).getByRole('row', { name: /Anna Nguyen/ });
    expect(within(row).getByRole('link', { name: 'anna@example.com' }).getAttribute('href')).toBe('/mailboxes/mb1');
    expect(row.textContent).toContain('Reads and writes mail only');
    expect(within(table).getByRole('row', { name: /tenant/ }).textContent).toContain('(you)');
    expect((screen.getByRole('button', { name: 'Remove tenant' }) as HTMLButtonElement).disabled).toBe(true);
    type('Find', 'ngu');
    await waitFor(() => expect(within(table).queryByRole('row', { name: /tenant/ })).toBeNull());
  });

  it('adds a person with a mailbox and shows the password once', async () => {
    const m = mockFetch(routes({ [`POST ${PEOPLE}`]: () => json({ ...anna, id: 'u_bao', userName: 'bao@example.com', name: 'Bao', password: 'first-password' }, 201) }));
    renderWithApp(() => <People />);
    await screen.findByRole('option', { name: 'example.org' });
    click('Add person');
    expect(await screen.findByText('Enter the part before the @.')).toBeTruthy();
    expect(m.callsTo('POST', PEOPLE)).toHaveLength(0);
    type('Name', 'Bao');
    type('Address before the @', 'bao');
    click('Add person');
    expect(await screen.findByText('first-password')).toBeTruthy();
    expect(m.callsTo('POST', PEOPLE)[0].body).toEqual({ name: 'Bao', userName: 'bao@example.com', role: 'member', mailbox: { address: 'bao@example.com' } });
    expect(screen.getByText('Bao was added.')).toBeTruthy();
  });

  it('gives an administrator only the chosen rights', async () => {
    const m = mockFetch(routes({ [`POST ${PEOPLE}`]: () => json({ ...boss, id: 'u_it', userName: 'it' }, 201) }));
    renderWithApp(() => <People />);
    fireEvent.click(await screen.findByLabelText('Create a mailbox for this person'));
    type('Sign-in name', 'it');
    choose('What they may do', 'some');
    click('Add person');
    expect(await screen.findByText('Choose at least one right.')).toBeTruthy();
    fireEvent.click(screen.getByLabelText('Domains and DNS'));
    click('Add person');
    await waitFor(() => expect(m.callsTo('POST', PEOPLE)).toHaveLength(1));
    expect(m.callsTo('POST', PEOPLE)[0].body).toEqual({ userName: 'it', role: 'tenant', scopes: ['domains'] });
  });

  it('changes only what was changed', async () => {
    const m = mockFetch(routes({ [`PATCH ${PEOPLE}/:id`]: ({ body }: RecordedCall) => json({ ...anna, ...(body as object) }) }));
    renderWithApp(() => <People />);
    fireEvent.click(await screen.findByRole('button', { name: 'Change Anna Nguyen' }));
    const dialog = await screen.findByRole('dialog');
    fireEvent.input(within(dialog).getByLabelText('Name'), { target: { value: 'Anna Tran' } });
    fireEvent.click(within(dialog).getByRole('button', { name: 'Save' }));
    expect(await screen.findByText('Anna Tran was changed.')).toBeTruthy();
    expect(m.callsTo('PATCH', `${PEOPLE}/u_anna`)[0].body).toEqual({ name: 'Anna Tran' });
  });

  it('removes lost second steps and a person after a question', async () => {
    const m = mockFetch(routes({ [`DELETE ${PEOPLE}/:id/second-factors`]: undefined, [`DELETE ${PEOPLE}/:id`]: undefined }));
    renderWithApp(() => <People />);
    fireEvent.click(await screen.findByRole('button', { name: 'Remove second steps of Anna Nguyen' }));
    await confirm('Remove second steps');
    expect(await screen.findByText(/signs in with the password alone/)).toBeTruthy();
    fireEvent.click(await screen.findByRole('button', { name: 'Remove Anna Nguyen' }));
    await confirm('Remove person');
    expect(await screen.findByText('Anna Nguyen was removed.')).toBeTruthy();
    expect(m.calls.filter(({ method }) => method === 'DELETE').map(({ path }) => path)).toEqual([`${PEOPLE}/u_anna/second-factors`, `${PEOPLE}/u_anna`]);
  });

  it('asks nothing about mailboxes from somebody who may not create them', async () => {
    mockFetch(routes());
    renderWithApp(() => <People />, { me: { user: 'it', userId: 'u_it', role: 'tenant', tenantId: 't_1', csrfToken: 'c', scopes: ['people'] } });
    await screen.findByRole('table', { name: 'People' });
    expect(screen.queryByLabelText('Create a mailbox for this person')).toBeNull();
    expect(screen.queryByLabelText('Address before the @')).toBeNull();
  });
});

describe('Groups page', () => {
  const routes = (extra: Record<string, unknown> = {}) => ({ [`GET ${GROUPS}`]: listed([team]), 'GET /api/v1/domains': domains, ...extra });

  it('reads addresses however they are separated, each once', () => {
    expect(addressesIn(' A@x.example, b@x.example;\n a@x.example ')).toEqual(['a@x.example', 'b@x.example']);
  });

  it('creates a group with members and those who decide', async () => {
    const m = mockFetch(routes({ [`POST ${GROUPS}`]: ({ body }: RecordedCall) => json({ ...team, ...(body as object), id: 'g2' }, 201) }));
    renderWithApp(() => <Groups />);
    await screen.findByRole('option', { name: 'example.com' });
    type('Address before the @', 'sales');
    type('Members', 'anna@example.com\nbao@example.com');
    type('Members who decide', 'anna@example.com');
    fireEvent.click(screen.getByLabelText('Mail waits until somebody decides'));
    click('Create group');
    expect(await screen.findByText('sales@example.com was created.')).toBeTruthy();
    expect(m.callsTo('POST', GROUPS)[0].body).toEqual({
      address: 'sales@example.com',
      whoMayWrite: 'company',
      isModerated: true,
      members: [
        { address: 'anna@example.com', isModerator: true },
        { address: 'bao@example.com', isModerator: false },
      ],
    });
  });

  it('shows what is wrong with a member next to the list', async () => {
    const refused = () => problem(400, 'validation_failed', { errors: [{ field: 'members[1].address', message: 'Enter the address of a person or of another group.' }] });
    mockFetch(routes({ [`PATCH ${GROUPS}/:id`]: refused }));
    renderWithApp(() => <Groups />);
    fireEvent.click(await screen.findByRole('button', { name: 'Change team@example.com' }));
    const dialog = await screen.findByRole('dialog');
    expect((within(dialog).getByLabelText('Members') as HTMLTextAreaElement).value).toBe('bao@example.com');
    expect((within(dialog).getByLabelText('Members who decide') as HTMLTextAreaElement).value).toBe('anna@example.com');
    fireEvent.click(within(dialog).getByRole('button', { name: 'Save group' }));
    expect(await screen.findByText('Enter the address of a person or of another group.')).toBeTruthy();
    expect(within(dialog).getByLabelText('Members').getAttribute('aria-invalid')).toBe('true');
  });

  it('deletes a group after a question', async () => {
    const m = mockFetch(routes({ [`DELETE ${GROUPS}/:id`]: undefined }));
    renderWithApp(() => <Groups />);
    fireEvent.click(await screen.findByRole('button', { name: 'Delete team@example.com' }));
    await confirm('Delete group');
    expect(await screen.findByText('team@example.com was deleted.')).toBeTruthy();
    expect(m.callsTo('DELETE', `${GROUPS}/g1`)).toHaveLength(1);
  });
});
