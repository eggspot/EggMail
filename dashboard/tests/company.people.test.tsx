import { describe, expect, it } from 'vitest';
import { fireEvent, screen, waitFor, within } from '@testing-library/dom';
import Groups, { addressesIn } from '../src/pages/company/Groups';
import People from '../src/pages/company/People';
import { passwordFile, peopleIn } from '../src/lib/peopleList';
import type { RecordedCall } from './helpers';
import { json, mockFetch, openForm, problem, renderWithApp, rowAction } from './helpers';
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
    expect(row.textContent).toContain('Mail only');
    expect(within(table).getByRole('row', { name: /tenant/ }).textContent).toContain('You');
    expect((await rowAction('Remove tenant')).disabled).toBe(true);
    type('Find by name or address', 'ngu');
    await waitFor(() => expect(within(table).queryByRole('row', { name: /tenant/ })).toBeNull());
  });

  it('adds a person with a mailbox and shows the password once', async () => {
    const m = mockFetch(routes({ [`POST ${PEOPLE}`]: () => json({ ...anna, id: 'u_bao', userName: 'bao@example.com', name: 'Bao', password: 'first-password' }, 201) }));
    renderWithApp(() => <People />);
    await openForm('Add people');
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
    await openForm('Add people');
    fireEvent.click(await screen.findByLabelText('Create a mailbox for this person'));
    type('Sign-in name', 'it');
    fireEvent.click(screen.getByLabelText('Administrator with some rights'));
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
    fireEvent.click(await rowAction('Change Anna Nguyen'));
    const dialog = await screen.findByRole('dialog');
    fireEvent.input(within(dialog).getByLabelText('Name'), { target: { value: 'Anna Tran' } });
    fireEvent.click(within(dialog).getByRole('button', { name: 'Save' }));
    expect(await screen.findByText('Anna Tran was changed.')).toBeTruthy();
    expect(m.callsTo('PATCH', `${PEOPLE}/u_anna`)[0].body).toEqual({ name: 'Anna Tran' });
  });

  it('removes lost second steps and a person after a question', async () => {
    const m = mockFetch(routes({ [`DELETE ${PEOPLE}/:id/second-factors`]: undefined, [`DELETE ${PEOPLE}/:id`]: undefined }));
    renderWithApp(() => <People />);
    fireEvent.click(await rowAction('Remove second steps of Anna Nguyen'));
    await confirm('Remove second steps');
    expect(await screen.findByText(/signs in with the password alone/)).toBeTruthy();
    fireEvent.click(await rowAction('Remove Anna Nguyen'));
    await confirm('Remove person');
    expect(await screen.findByText('Anna Nguyen was removed.')).toBeTruthy();
    expect(m.calls.filter(({ method }) => method === 'DELETE').map(({ path }) => path)).toEqual([`${PEOPLE}/u_anna/second-factors`, `${PEOPLE}/u_anna`]);
  });

  it('asks nothing about mailboxes from somebody who may not create them', async () => {
    mockFetch(routes());
    renderWithApp(() => <People />, { me: { user: 'it', userId: 'u_it', role: 'tenant', tenantId: 't_1', csrfToken: 'c', scopes: ['people'] } });
    await openForm('Add people');
    expect(screen.queryByLabelText('Create a mailbox for this person')).toBeNull();
    expect(screen.queryByLabelText('Address before the @')).toBeNull();
  });
});

describe('a list of people', () => {
  const shortOf = (text: string) => peopleIn(text).map(({ name, address, problem }) => [name, address, problem].filter(Boolean));

  it('is read however it was written', () => {
    expect(shortOf('Anna Nguyen, Anna@Example.com')).toEqual([['Anna Nguyen', 'anna@example.com']]);
    expect(shortOf('anna@example.com\tAnna Nguyen\tSales')).toEqual([['Anna Nguyen', 'anna@example.com']]);
    expect(shortOf('Anna;Nguyen;anna@example.com')).toEqual([['Anna Nguyen', 'anna@example.com']]);
    expect(shortOf('"Nguyen, Anna" <anna@example.com>')).toEqual([['Nguyen, Anna', 'anna@example.com']]);
    expect(shortOf('\uFEFFName,Mail\r\n"Tran, Bao",bao@example.com\r\n,,\r\n\r\nlan@example.com')).toEqual([
      ['Tran, Bao', 'bao@example.com'],
      ['lan@example.com'],
    ]);
  });

  it('says what is wrong with a line', () => {
    expect(peopleIn('anna@example.com\n\nBao\nlan@nowhere\nANNA@example.com').map(({ line, problem }) => [line, problem])).toEqual([
      [1, undefined],
      [3, 'There is no address in this line.'],
      [4, '“lan@nowhere” is not an address.'],
      [5, 'anna@example.com is in the list twice.'],
    ]);
  });

  it('gives passwords in a file that a spreadsheet runs nothing of', () => {
    const file = passwordFile([{ name: '=1+1 "x"', userName: 'anna@example.com', password: 'p-1' }]);
    expect(file).toBe(`\uFEFFName,Sign-in name,First password\r\n"'=1+1 ""x""","anna@example.com","p-1"\r\n`);
  });
});

describe('several people at once', () => {
  const openSeveral = async () => {
    await openForm('Add people');
    fireEvent.click(screen.getByRole('tab', { name: 'Several from a list or a file' }));
  };
  const LIST = 'One person in each line';
  const routes = (answer: (call: RecordedCall) => Response) => ({
    [`GET ${PEOPLE}`]: listed([boss]),
    'GET /api/v1/domains': domains,
    [`POST ${PEOPLE}`]: answer,
  });
  const nameIn = ({ body }: RecordedCall) => (body as { userName: string }).userName;

  it('are added one after the other, and who was refused stays in the list with the reason', async () => {
    const taken = { errors: [{ field: 'userName', message: 'A user with this name already exists.' }] };
    const m = mockFetch(
      routes((call) => {
        const userName = nameIn(call);
        if (userName.startsWith('bao')) return problem(400, 'validation_failed', taken);
        return json({ ...anna, id: `u_${userName}`, name: null, userName, password: `first-of-${userName}` }, 201);
      }),
    );
    renderWithApp(() => <People />);
    await openSeveral();
    type(LIST, 'Anna, anna@example.com\nBao, bao@example.com\nlan@example.com');
    click('Add 3 people');
    expect(await screen.findByText('2 people were added.')).toBeTruthy();
    expect(m.callsTo('POST', PEOPLE).map(({ body }) => body)).toEqual([
      { name: 'Anna', userName: 'anna@example.com', role: 'member', mailbox: { address: 'anna@example.com' } },
      { name: 'Bao', userName: 'bao@example.com', role: 'member', mailbox: { address: 'bao@example.com' } },
      { userName: 'lan@example.com', role: 'member', mailbox: { address: 'lan@example.com' } },
    ]);
    expect((screen.getByLabelText(LIST) as HTMLTextAreaElement).value).toBe('Bao, bao@example.com');
    expect(await screen.findByText('bao@example.com: A user with this name already exists.')).toBeTruthy();
    const passwords = screen.getByRole('table', { name: 'First passwords' });
    expect(within(passwords).getByText('first-of-lan@example.com')).toBeTruthy();
    click('I have saved them');
    await waitFor(() => expect(screen.queryByRole('table', { name: 'First passwords' })).toBeNull());
  });

  it('are not added while a line is wrong, and wait when the server stops answering', async () => {
    const m = mockFetch(
      routes((call) => (nameIn(call).startsWith('anna') ? json({ ...anna, password: 'first' }, 201) : problem(503, 'not_ready'))),
    );
    renderWithApp(() => <People />);
    fireEvent.click(within(screen.getByRole('dialog')).getByRole('button', { name: 'Add people' }));
    expect(await screen.findByText('Enter at least one person.')).toBeTruthy();
    await openSeveral();
    type(LIST, 'anna@example.com\nBao');
    click('Add 2 people');
    expect(await screen.findByText('Line 2: There is no address in this line.')).toBeTruthy();
    expect(m.callsTo('POST', PEOPLE)).toHaveLength(0);
    type(LIST, 'anna@example.com\nbao@example.com\nlan@example.com');
    click('Add 3 people');
    expect(await screen.findByText('Not everybody was added. The people who are left stay in the list.')).toBeTruthy();
    expect(m.callsTo('POST', PEOPLE)).toHaveLength(2);
    expect((screen.getByLabelText(LIST) as HTMLTextAreaElement).value).toBe('bao@example.com\nlan@example.com');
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
    await openForm('New group');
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
    fireEvent.click(await rowAction('Change team@example.com'));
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
    fireEvent.click(await rowAction('Delete team@example.com'));
    await confirm('Delete group');
    expect(await screen.findByText('team@example.com was deleted.')).toBeTruthy();
    expect(m.callsTo('DELETE', `${GROUPS}/g1`)).toHaveLength(1);
  });
});
