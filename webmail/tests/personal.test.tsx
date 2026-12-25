import { fireEvent, screen, waitFor, within } from '@testing-library/dom';
import { beforeEach, describe, expect, it } from 'vitest';
import { en } from '../src/i18n/en';
import { dayText } from '../src/lib/laterTimes';
import { CALENDAR_PATH, CONTACTS_PATH, HELD, mailPath, settingsPath } from '../src/lib/places';
import { openMock } from './mock';
import type { Bridge } from './mock';

let mock: Bridge;

beforeEach(async () => {
  mock = await openMock();
});

const type = (field: HTMLElement, value: string) => fireEvent.input(field, { target: { value } });
const click = (name: string | RegExp) => fireEvent.click(screen.getByRole('button', { name }));
const form = async () => within(await screen.findByRole('dialog'));

async function open(path: string, user = 'lan') {
  await mock.signIn(user);
  return mock.open(path);
}

describe('contacts', () => {
  it('are found, written to and changed', async () => {
    await open(CONTACTS_PATH);
    await screen.findByText('Nguyễn Hoàng Minh');
    type(screen.getByRole('searchbox', { name: en.contacts.find }), 'harbour');
    await waitFor(() => expect(screen.queryByText('Nguyễn Hoàng Minh')).toBeNull());
    fireEvent.click(await screen.findByRole('link', { name: /David Okafor/ }));
    fireEvent.click(await screen.findByRole('button', { name: en.contacts.change('David Okafor') }));
    const edited = await form();
    type(edited.getByLabelText(en.contacts.emails), 'david@harbourhome.example\nnot-an-address');
    fireEvent.click(edited.getByRole('button', { name: en.save }));
    expect(await edited.findByText('Not a valid email address.')).toBeDefined();
    type(edited.getByLabelText(en.contacts.emails), 'david@harbourhome.example\nd.okafor@example.com');
    fireEvent.click(edited.getByRole('button', { name: en.save }));
    await waitFor(() => expect(mock.server.state.contacts.find(({ name }) => name === 'David Okafor')?.emails).toHaveLength(2));
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
    expect(await screen.findByText('d.okafor@example.com')).toBeDefined();
    click(en.contacts.write('David Okafor'));
    expect(await screen.findByRole('dialog', { name: en.composer.newMessage })).toBeDefined();
  });

  it('come from a file, and the company has its own list', async () => {
    await open(CONTACTS_PATH);
    await screen.findByText('Nguyễn Hoàng Minh');
    const picker = document.querySelector<HTMLInputElement>('input[type=file][accept*=vcf]');
    const card = new File(['BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Anna Lee\r\nEMAIL:anna@example.com\r\nEND:VCARD\r\n'], 'a.vcf', { type: 'text/vcard' });
    fireEvent.change(picker as HTMLInputElement, { target: { files: [card] } });
    expect(await screen.findByText('Anna Lee')).toBeDefined();
    expect(screen.getByText(en.contacts.imported(1, 0))).toBeDefined();
    fireEvent.click(screen.getByRole('link', { name: en.contacts.tabs.company }));
    expect(await screen.findByText('support@gommoc.example')).toBeDefined();
  });

  it('are deleted after a question, and invited to an event', async () => {
    await open(CONTACTS_PATH);
    fireEvent.click(await screen.findByRole('link', { name: /David Okafor/ }));
    click(en.contacts.delete);
    fireEvent.click(within(await screen.findByRole('alertdialog')).getByRole('button', { name: en.contacts.delete }));
    await waitFor(() => expect(screen.queryByText('David Okafor')).toBeNull());
    fireEvent.click(await screen.findByRole('link', { name: /Nguyễn Hoàng Minh/ }));
    fireEvent.click(await screen.findByRole('link', { name: en.contacts.invite }));
    expect((await form()).getByText('minh.nguyen@thienthanh.example')).toBeDefined();
    expect(window.location.pathname).toBe(CALENDAR_PATH);
  });

  it('take in a sender from a message', async () => {
    await open(mailPath(mock.personal.id));
    fireEvent.click(await screen.findByLabelText(/biến động số dư/));
    fireEvent.click(await screen.findByRole('button', { name: en.actions.moreOfMessage }));
    fireEvent.click(await screen.findByRole('menuitem', { name: en.actions.addContact }));
    await waitFor(() => expect(mock.server.state.contacts.map(({ name }) => name)).toContain('Ngân hàng An Phú'));
  });
});

describe('the calendar', () => {
  const today = dayText(new Date());
  const day = `${CALENDAR_PATH}?show=day&date=${today}`;

  it('shows a week with events, and a month', async () => {
    await open(`${CALENDAR_PATH}?show=week&date=${today}`);
    expect((await screen.findAllByRole('button', { name: /Kiểm lò nung/ })).length).toBeGreaterThan(0);
    expect(screen.getAllByRole('group').length).toBeGreaterThanOrEqual(7);
    click(en.calendar.views.month);
    await waitFor(() => expect(screen.getAllByRole('group').length).toBeGreaterThanOrEqual(28));
    expect(window.location.search).toContain('show=month');
  });

  it('makes an event and invites people', async () => {
    await open(day);
    await screen.findByRole('button', { name: /Kiểm lò nung/ });
    click(en.calendar.newEvent);
    const event = await form();
    type(event.getByLabelText(en.calendar.summary), 'Glaze test');
    const choose = (label: string, value: string) => fireEvent.change(event.getByLabelText(label), { target: { value } });
    choose(en.calendar.startTime, '10:00');
    choose(en.calendar.endTime, '09:00');
    expect(await event.findByText(en.calendar.backwards)).toBeDefined();
    choose(en.calendar.endTime, '11:30');
    const people = event.getByRole('combobox', { name: `${en.calendar.people}: ${en.composer.addRecipient}` });
    type(people, 'support@gommoc.example');
    fireEvent.keyDown(people, { key: 'Enter' });
    fireEvent.change(event.getByLabelText(en.calendar.repeat), { target: { value: 'weekly' } });
    expect(await event.findByText(en.calendar.isAvailable, {}, { timeout: 3_000 })).toBeDefined();
    fireEvent.click(event.getByRole('button', { name: en.calendar.saveAndInvite }));
    await waitFor(() => expect(mock.server.state.events.find(({ summary }) => summary === 'Glaze test')).toBeDefined());
    const made = mock.server.state.events.find(({ summary }) => summary === 'Glaze test');
    expect(made?.recurrence).toBe('FREQ=WEEKLY');
    expect(made?.attendees.map(({ address }) => address)).toEqual(['support@gommoc.example']);
    expect(await screen.findByRole('button', { name: /Glaze test/ })).toBeDefined();
  });

  it('changes one day of a series, and deletes another', async () => {
    const weekly = mock.server.state.events.find(({ summary }) => summary === 'Họp xưởng');
    await open(day);
    fireEvent.click(await screen.findByRole('button', { name: /Họp xưởng/ }));
    const changed = await form();
    expect(((await changed.findByLabelText(en.calendar.scope)) as HTMLSelectElement).value).toBe('one');
    expect(changed.queryByLabelText(en.calendar.repeat)).toBeNull();
    type(changed.getByLabelText(en.calendar.summary), 'Họp ngắn');
    fireEvent.click(changed.getByRole('button', { name: en.save }));
    expect(await screen.findByRole('button', { name: /Họp ngắn/ })).toBeDefined();
    expect(weekly?.leftOut).toHaveLength(1);
    fireEvent.click(screen.getByRole('button', { name: /Họp ngắn/ }));
    fireEvent.click(await (await form()).findByRole('button', { name: en.calendar.deleteEvent }));
    fireEvent.click(within(await screen.findByRole('alertdialog')).getByRole('button', { name: en.calendar.deleteEvent }));
    await waitFor(() => expect(screen.queryByRole('button', { name: /Họp ngắn/ })).toBeNull());
  });

  it('finds events by their words, but no private one of a colleague', async () => {
    await open(`${CALENDAR_PATH}?q=${encodeURIComponent('kiểm lò')}`);
    fireEvent.click(await screen.findByRole('button', { name: /Kiểm lò nung/ }));
    expect(((await (await form()).findByLabelText(en.calendar.summary)) as HTMLInputElement).value).toBe('Kiểm lò nung');
    fireEvent.click((await form()).getByRole('button', { name: en.cancel }));
    const search = screen.getByRole('searchbox', { name: en.calendar.find });
    type(search, 'khám bệnh');
    fireEvent.submit(search.closest('form') as HTMLFormElement);
    expect(await screen.findByText(en.search.none)).toBeDefined();
  });

  it('hides a calendar and makes another', async () => {
    await open(day);
    await screen.findByRole('button', { name: /Kiểm lò nung/ });
    fireEvent.click(screen.getByRole('checkbox', { name: 'Lịch của tôi' }));
    await waitFor(() => expect(screen.queryByRole('button', { name: /Kiểm lò nung/ })).toBeNull());
    click(en.calendar.newCalendar);
    const calendar = await form();
    type(calendar.getByLabelText(en.calendar.calendarName), 'Family');
    fireEvent.click(calendar.getByRole('radio', { name: en.labels.colors.orange }));
    fireEvent.click(calendar.getByRole('button', { name: en.save }));
    await waitFor(() => expect(mock.server.state.calendars[1]).toMatchObject({ name: 'Family', color: 'orange' }));
    window.localStorage.clear();
  });
});

describe('sharing', () => {
  it('shows the calendar of a colleague, and private events as busy', async () => {
    const today = dayText(new Date());
    await open(`${CALENDAR_PATH}?show=day&date=${today}`);
    fireEvent.click(await screen.findByRole('button', { name: /Giao men mới/ }));
    const event = await form();
    const [, close] = await event.findAllByRole('button', { name: en.close });
    expect(event.queryByRole('button', { name: en.calendar.removeEvent })).toBeNull();
    fireEvent.click(close as HTMLElement);
    expect(screen.queryByText('Khám bệnh')).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: new RegExp(`^${en.calendar.hidden}`) }));
    expect(screen.queryByRole('dialog')).toBeNull();
    click(en.calendar.aboutCalendar('Lịch xưởng'));
    fireEvent.click((await form()).getByRole('button', { name: en.calendar.leave }));
    await waitFor(() => expect(mock.server.state.sharedCalendars).toEqual([]));
  });

  it('gives a colleague the own calendar, and takes it back', async () => {
    await open(CALENDAR_PATH);
    fireEvent.click(await screen.findByRole('button', { name: en.calendar.editCalendar('Lịch của tôi') }));
    fireEvent.click((await form()).getByRole('button', { name: en.sharing.share }));
    const sharing = await screen.findByLabelText(en.sharing.colleague);
    type(sharing, 'nobody@gommoc.example');
    click(en.sharing.add);
    expect(await screen.findByText(/Name somebody of the company/)).toBeDefined();
    type(sharing, 'mai@gommoc.example');
    click(en.sharing.add);
    const right = (await screen.findByLabelText(en.sharing.rightOf('Vũ Quỳnh Mai'))) as HTMLSelectElement;
    expect(right.value).toBe('read');
    fireEvent.change(right, { target: { value: 'write' } });
    const shared = () => [...mock.server.state.shares.values()].flat();
    await waitFor(() => expect(shared()).toMatchObject([{ name: 'Vũ Quỳnh Mai', canWrite: true }]));
    fireEvent.click(screen.getByRole('button', { name: en.sharing.remove('Vũ Quỳnh Mai') }));
    await waitFor(() => expect(shared()).toEqual([]));
  });
});

describe('held mail', () => {
  it('is delivered or refused by the person who may decide', async () => {
    await open(mailPath(mock.personal.id, HELD));
    expect(await screen.findByText('Nghỉ Tết')).toBeDefined();
    expect(screen.getByText(en.held.askAdministrator)).toBeDefined();
    click(`${en.held.release}: Nghỉ Tết`);
    await waitFor(() => expect(mock.server.state.waitingForGroups).toEqual([]));
    fireEvent.click(await screen.findByRole('button', { name: `${en.held.release}: Weekly offers` }));
    await waitFor(() => expect(mock.personal.held).toHaveLength(1));
    expect(mock.personal.messages.at(-1)?.subject).toBe('Weekly offers');
  });
});

describe('the account', () => {
  it('asks for the second step once one is set up', async () => {
    await open(settingsPath('security'));
    fireEvent.click(await screen.findByRole('button', { name: en.security.addApp }));
    const setup = await form();
    expect(await setup.findByRole('img', { name: en.security.qrCode })).toBeDefined();
    type(setup.getByLabelText(en.security.codeShown), '123456');
    type(setup.getByLabelText(en.security.yourPassword), 'eggmail-demo');
    fireEvent.click(setup.getByRole('button', { name: en.security.turnOn }));
    expect(await screen.findByText(en.security.recoveryText)).toBeDefined();
    click(en.security.savedCodes);
    expect(await screen.findByText('Authenticator app')).toBeDefined();

    mock.server.state.sessions.clear();
    fireEvent.click(screen.getByRole('link', { name: en.settings.back }));
    type(await screen.findByLabelText(en.signIn.password), 'eggmail-demo');
    click(en.signIn.submit);
    type(await screen.findByLabelText(en.secondStep.code), '000 000');
    click(en.signIn.submit);
    expect(await screen.findByText(en.secondStep.wrong)).toBeDefined();
    type(screen.getByLabelText(en.secondStep.code), '123 456');
    click(en.signIn.submit);
    await waitFor(() => expect(screen.queryByText(en.secondStep.title)).toBeNull());
  });

  it('signs other devices out', async () => {
    await open(settingsPath('security'));
    expect(await screen.findByText('Safari, iPhone')).toBeDefined();
    click(en.security.endOthers);
    await waitFor(() => expect(screen.queryByText('Safari, iPhone')).toBeNull());
  });

  it('opens the mail only after the second step a company asks for', async () => {
    await open('/mail/', 'careful');
    expect(await screen.findByText(en.security.needed)).toBeDefined();
    fireEvent.click(await screen.findByRole('button', { name: en.security.addApp }));
    const setup = await form();
    type(await setup.findByLabelText(en.security.codeShown), '123456');
    type(setup.getByLabelText(en.security.yourPassword), 'eggmail-demo');
    fireEvent.click(setup.getByRole('button', { name: en.security.turnOn }));
    fireEvent.click(await screen.findByRole('button', { name: en.security.savedCodes }));
    expect(await screen.findByRole('region', { name: en.list.label })).toBeDefined();
  });
});
