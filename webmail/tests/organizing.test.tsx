import { fireEvent, screen, waitFor, within } from '@testing-library/dom';
import { beforeEach, describe, expect, it } from 'vitest';
import { en } from '../src/i18n/en';
import { localTimeText } from '../src/lib/laterTimes';
import { labelView, mailPath, settingsPath } from '../src/lib/places';
import { openMock } from './mock';
import type { Bridge } from './mock';

let mock: Bridge;

beforeEach(async () => {
  mock = await openMock();
  await mock.signIn('lan');
});

const type = (field: HTMLElement, value: string) => fireEvent.input(field, { target: { value } });
const click = (name: string | RegExp) => fireEvent.click(screen.getByRole('button', { name }));
const bar = () => screen.findByRole('toolbar', { name: en.actions.label });
const inInbox = (subject: string) => mock.personal.messages.find((message) => message.subject?.includes(subject));
const dialog = () => screen.findByRole('dialog');

async function read(subject: RegExp, view = 'inbox') {
  mock.open(mailPath(mock.personal.id, view));
  fireEvent.click(await screen.findByLabelText(subject));
  return bar();
}

function addLabel(name: string) {
  const label = { id: name.padEnd(32, '0'), name, color: 'green', keyword: `label-${name}` };
  mock.personal.labels.push(label);
  return label;
}

describe('labels', () => {
  it('are made and put on a conversation in one step, and collected in a view of their own', async () => {
    const toolbar = await read(/Wholesale order/);
    fireEvent.click(within(toolbar).getByRole('button', { name: en.labels.apply }));
    type(await screen.findByRole('searchbox', { name: en.labels.find }), 'Export');
    fireEvent.click(screen.getByRole('menuitem', { name: en.labels.createNamed('Export') }));
    await waitFor(() => expect(inInbox('Wholesale')?.keywords).toEqual([mock.personal.labels[0]?.keyword]));
    const link = await screen.findByRole('link', { name: 'Export' });
    fireEvent.click(link);
    expect(await screen.findByLabelText(/Wholesale order/)).toBeDefined();
    expect(screen.queryByLabelText(/biến động số dư/)).toBeNull();
    expect(window.location.pathname).toBe(mailPath(mock.personal.id, labelView(mock.personal.labels[0]?.id ?? '')));
  });

  it('go back to the inbox when the label of the address is gone', async () => {
    mock.open(mailPath(mock.personal.id, labelView('0'.repeat(32))));
    await waitFor(() => expect(window.location.pathname).toBe(mailPath(mock.personal.id)));
  });

  it('are renamed, recolored and deleted in the settings', async () => {
    addLabel('export');
    mock.open(settingsPath('labels'));
    fireEvent.click(await screen.findByRole('button', { name: `${en.edit}: export` }));
    type(within(await dialog()).getByLabelText(en.labels.name), 'Abroad');
    fireEvent.click(screen.getByRole('radio', { name: en.labels.colors.pink }));
    click(en.save);
    await waitFor(() => expect(mock.personal.labels[0]).toMatchObject({ name: 'Abroad', color: 'pink', keyword: 'label-export' }));
    fireEvent.click(await screen.findByRole('button', { name: `${en.labels.delete}: Abroad` }));
    fireEvent.click(within(await screen.findByRole('alertdialog')).getByRole('button', { name: en.labels.delete }));
    await waitFor(() => expect(mock.personal.labels).toEqual([]));
  });
});

describe('snoozing', () => {
  it('takes a conversation out of the inbox until its time, and back on undo', async () => {
    const toolbar = await read(/Wholesale order/);
    fireEvent.click(within(toolbar).getByRole('button', { name: en.later.snooze }));
    fireEvent.click(await screen.findByRole('menuitem', { name: new RegExp(en.later.choices.tomorrow) }));
    await waitFor(() => expect(mock.personal.timers).toHaveLength(1));
    expect(mock.personal.timers[0]?.kind).toBe('snooze');
    await waitFor(() => expect(screen.queryByLabelText(/Wholesale order/)).toBeNull());
    fireEvent.click(screen.getByText(en.undo));
    await waitFor(() => expect(inInbox('Wholesale')?.folderId).toBe(mock.personal.folder('inbox').id));
    expect(await screen.findByLabelText(/Wholesale order/)).toBeDefined();
  });

  it('refuses a time that has passed', async () => {
    const toolbar = await read(/Wholesale order/);
    fireEvent.click(within(toolbar).getByRole('button', { name: en.later.snooze }));
    fireEvent.click(await screen.findByRole('menuitem', { name: en.later.pick }));
    const field = screen.getByLabelText(en.later.at);
    type(field, '2020-01-01T08:00');
    expect(await screen.findByText(en.later.past)).toBeDefined();
    expect((screen.getByRole('button', { name: en.later.set }) as HTMLButtonElement).disabled).toBe(true);
    type(field, localTimeText(new Date(Date.now() + 86_400_000)));
    click(en.later.set);
    await waitFor(() => expect(mock.personal.timers).toHaveLength(1));
  });
});

describe('sending later', () => {
  it('keeps the message until its time, and gives it back to be changed', async () => {
    const app = mock.open(mailPath(mock.personal.id));
    await screen.findByLabelText(/Wholesale order/);
    await app.composing.startFromLink(app.store.mailboxes[0]!, 'mailto:minh@example.com?subject=Later&body=Hello');
    const composer = await screen.findByRole('dialog', { name: en.composer.newMessage });
    await within(composer).findByRole('textbox', { name: en.composer.message });
    fireEvent.click(within(composer).getAllByRole('button', { name: en.later.sendLater }).at(-1) as HTMLElement);
    fireEvent.click(await screen.findByRole('menuitem', { name: new RegExp(en.later.choices.tomorrow) }));
    await waitFor(() => expect(mock.personal.timers[0]?.kind).toBe('send'));
    const scheduled = await screen.findByRole('link', { name: new RegExp(`^${en.folderNames.scheduled}`) });
    fireEvent.click(scheduled);
    fireEvent.click(await screen.findByLabelText(/Later/));
    fireEvent.click(await screen.findByRole('button', { name: en.later.stop }));
    expect(await screen.findByRole('dialog', { name: en.composer.newMessage })).toBeDefined();
    expect(mock.personal.timers).toEqual([]);
  });
});

describe('what a sender asks for', () => {
  it('is answered only when the person agrees', async () => {
    await read(/Spring catalogue call/);
    expect(await screen.findByText(en.receipts.asked('David Okafor'))).toBeDefined();
    click(en.receipts.no);
    await waitFor(() => expect(inInbox('Spring catalogue call')?.isReceiptSent).toBe(false));
    expect(screen.queryByText(en.receipts.asked('David Okafor'))).toBeNull();
  });

  it('puts an accepted invitation into the calendar', async () => {
    await read(/Spring catalogue call/);
    const card = await screen.findByRole('region', { name: en.calendar.invitation });
    expect(within(card).getByText('Video call')).toBeDefined();
    fireEvent.click(within(card).getByRole('button', { name: en.calendar.replies.accepted }));
    await waitFor(() => expect(mock.server.state.events.map(({ summary }) => summary)).toContain('Spring catalogue call'));
    await waitFor(() =>
      expect(screen.getByRole('button', { name: en.calendar.replies.accepted }).getAttribute('aria-pressed')).toBe('true'),
    );
  });

  it('leaves a mailing list after a question, and marks mail from outside', async () => {
    await read(/Kiln fair 2027/);
    expect(await screen.findByText(en.reader.external)).toBeDefined();
    fireEvent.click(await screen.findByRole('button', { name: en.unsubscribing.action }));
    fireEvent.click(within(await screen.findByRole('alertdialog')).getByRole('button', { name: en.unsubscribing.action }));
    expect(await screen.findByText(en.unsubscribing.isDone)).toBeDefined();
    expect(inInbox('Kiln fair')?.keywords).toContain('$unsubscribed');
  });
});

describe('templates', () => {
  it('are written in the settings and put into a message', async () => {
    const app = mock.open(settingsPath('templates'));
    fireEvent.click(await screen.findByRole('button', { name: en.templates.create }));
    const form = within(await dialog());
    type(form.getByLabelText(en.templates.name), 'Price list');
    type(form.getByLabelText(en.composer.subject), 'Our prices');
    const save = form.getByRole('button', { name: en.save }) as HTMLButtonElement;
    await waitFor(() => expect(save.disabled).toBe(false));
    fireEvent.click(save);
    await waitFor(() => expect(mock.personal.templates[0]).toMatchObject({ name: 'Price list', subject: 'Our prices' }));
    mock.personal.templates[0]!.html = '<div>See the list.</div>';
    await app.templates.refresh(mock.personal.id);
    await app.composing.startNew(app.store.mailboxes[0]!);
    const composer = await screen.findByRole('dialog', { name: en.composer.newMessage });
    const text = await within(composer).findByRole('textbox', { name: en.composer.message });
    fireEvent.click(within(composer).getByRole('button', { name: en.composer.more }));
    fireEvent.click(await screen.findByRole('menuitem', { name: 'Price list' }));
    await waitFor(() => expect(text.textContent).toContain('See the list.'));
    expect((within(composer).getByLabelText(en.composer.subject) as HTMLInputElement).value).toBe('Our prices');
    fireEvent.click(within(composer).getByRole('button', { name: en.composer.more }));
    fireEvent.click(await screen.findByRole('menuitemradio', { name: en.composer.askForReceipt }));
    await waitFor(() => expect(mock.personal.messages.find(({ subject }) => subject === 'Our prices')?.asksForReceipt).toBe(true), { timeout: 5_000 });
  });
});

describe('the settings of a mailbox', () => {
  it('make a rule with a condition and an action', async () => {
    addLabel('invoices');
    mock.open(settingsPath('rules'));
    await screen.findByText(en.rules.none);
    click(en.rules.create);
    const form = within(await dialog());
    type(form.getByLabelText(en.rules.name), 'Invoices');
    fireEvent.change(form.getByLabelText(en.rules.look), { target: { value: 'subject' } });
    type(form.getByLabelText(en.rules.text), 'invoice');
    fireEvent.change(form.getByLabelText(en.rules.deed), { target: { value: 'label' } });
    fireEvent.click(form.getByRole('button', { name: en.save }));
    await waitFor(() => expect(mock.personal.rules).toHaveLength(1));
    expect(mock.personal.rules[0]).toMatchObject({
      name: 'Invoices',
      enabled: true,
      rule: {
        matches: 'all',
        conditions: [{ look: 'subject', test: 'contains', value: 'invoice' }],
        actions: [{ do: 'label', labelId: mock.personal.labels[0]?.id }],
      },
    });
    expect(await screen.findByText(/Subject contains “invoice” → Label as invoices/)).toBeDefined();
    fireEvent.click(screen.getByRole('switch', { name: en.rules.isOn('Invoices') }));
    await waitFor(() => expect(mock.personal.rules[0]?.enabled).toBe(false));
  });

  it('answer mail automatically between two times', async () => {
    mock.open(settingsPath('away'));
    fireEvent.click(await screen.findByRole('switch', { name: new RegExp(en.away.isOn) }));
    click(en.away.save);
    expect(await screen.findByText(en.away.needsText)).toBeDefined();
    expect(mock.personal.autoReply).toBeUndefined();
    type(screen.getByLabelText(en.away.text), 'I am back on Monday.');
    fireEvent.click(screen.getByLabelText(en.away.onlyBetween));
    type(await screen.findByLabelText(en.away.from), '2027-01-04T08:00');
    type(screen.getByLabelText(en.away.until), '2027-01-03T08:00');
    expect(await screen.findByText(en.away.backwards)).toBeDefined();
    type(screen.getByLabelText(en.away.until), '2027-01-08T18:00');
    click(en.away.save);
    await waitFor(() => expect(mock.personal.autoReply).toMatchObject({ isOn: true, text: 'I am back on Monday.' }));
    expect(mock.personal.autoReply?.startsAt).toBe(new Date('2027-01-04T08:00').toISOString());
  });

  it('forward mail and keep a copy', async () => {
    mock.open(settingsPath('away'));
    type(await screen.findByLabelText(en.away.forwardTo), 'lan@home.example, lan@other.example');
    click(en.away.saveForwarding);
    await waitFor(() => expect(mock.personal.forwarding).toEqual({ addresses: ['lan@home.example', 'lan@other.example'], keepsCopy: true }));
  });

  it('block a sender from a message, and show it in the list', async () => {
    await read(/Wholesale order/);
    fireEvent.click(await screen.findByRole('button', { name: en.actions.moreOfMessage }));
    fireEvent.click(await screen.findByRole('menuitem', { name: en.actions.block }));
    await waitFor(() => expect(mock.personal.senders).toMatchObject([{ sender: 'david@harbourhome.example', isTrusted: false }]));
    fireEvent.click(screen.getAllByRole('link', { name: en.menu.settings })[0] as HTMLElement);
    fireEvent.click((await screen.findAllByRole('link', { name: en.settings.tabs.senders }))[0] as HTMLElement);
    fireEvent.click(await screen.findByRole('button', { name: `${en.remove}: david@harbourhome.example` }));
    expect(await screen.findByText(en.senders.none)).toBeDefined();
  });

  it('cannot be changed by somebody who only writes in the mailbox', async () => {
    await mock.signIn('mai');
    mock.open(settingsPath('away'));
    expect(await screen.findAllByText(en.settings.needsManage)).toHaveLength(1);
    expect(((await screen.findByRole('button', { name: en.away.save })) as HTMLButtonElement).disabled).toBe(true);
  });
});

describe('the time to undo', () => {
  it('is what the person chose, on every device', async () => {
    const app = mock.open(settingsPath('general'));
    const choice = (await screen.findByLabelText(en.general.undoTime)) as HTMLSelectElement;
    await waitFor(() => expect(choice.value).toBe('5'));
    fireEvent.change(choice, { target: { value: '20' } });
    await waitFor(() => expect(app.outbox.undoTime).toBe(20_000));
    expect(mock.server.state.preferences.undoSeconds).toBe(20);
  });
});
