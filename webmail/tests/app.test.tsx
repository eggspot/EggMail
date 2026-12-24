import { fireEvent, screen, waitFor, within } from '@testing-library/preact';
import { beforeEach, describe, expect, it } from 'vitest';
import { en } from '../src/i18n/en';
import { mailPath, settingsPath } from '../src/lib/places';
import { openMock } from './mock';
import type { Bridge } from './mock';

let mock: Bridge;

beforeEach(async () => {
  mock = await openMock();
});

const type = (field: HTMLElement, value: string) => fireEvent.input(field, { target: { value } });
const click = (name: string | RegExp) => fireEvent.click(screen.getByRole('button', { name }));
const reader = () => screen.findByRole('toolbar', { name: en.actions.label });
const inInbox = (subject: string) => mock.personal.messages.find((message) => message.subject?.includes(subject));

async function openInbox(user = 'lan', path = mailPath(mock.personal.id)) {
  await mock.signIn(user);
  return mock.open(path);
}

describe('signing in', () => {
  it('says what is wrong and then opens the mail', async () => {
    mock.open();
    type(await screen.findByLabelText(en.signIn.user), 'lan');
    type(screen.getByLabelText(en.signIn.password), 'wrong');
    click(en.signIn.submit);
    expect(await screen.findByText(en.signIn.wrong)).toBeDefined();
    type(screen.getByLabelText(en.signIn.password), 'eggmail-demo');
    click(en.signIn.submit);
    expect(await screen.findByText(en.choose.title)).toBeDefined();
    fireEvent.click(screen.getByRole('button', { name: /lan@gommoc\.example/ }));
    expect(await screen.findByLabelText(/Wholesale order/)).toBeDefined();
    expect(window.location.pathname).toBe(mailPath(mock.personal.id));
  });

  it('explains why a sign-in with another service failed', async () => {
    mock.open('/mail/?signInError=not_linked');
    expect(await screen.findByText(en.signIn.problems.not_linked ?? '')).toBeDefined();
    const other = screen.getByRole('link', { name: en.signIn.with('Example ID') });
    expect(other.getAttribute('href')).toBe('/api/v1/session/oidc?returnTo=%2Fmail%2F&remember=true');
  });

  it('asks again when the session ends, and keeps what is on the page', async () => {
    await openInbox();
    await screen.findByLabelText(/Wholesale order/);
    mock.server.state.sessions.clear();
    fireEvent.click(screen.getByLabelText(en.list.refresh));
    expect(await screen.findByText(en.signIn.again)).toBeDefined();
    expect(screen.getByLabelText(/Wholesale order/)).toBeDefined();
    type(screen.getByLabelText(en.signIn.password), 'eggmail-demo');
    click(en.signIn.submit);
    await waitFor(() => expect(screen.queryByText(en.signIn.again)).toBeNull());
  });

  it.each([
    ['admin', en.administrator.title],
    ['new', en.noMailbox.title],
    ['first', en.password.title],
  ])('as %s shows the page for that person', async (user, title) => {
    await mock.signIn(user);
    mock.open();
    expect(await screen.findByText(title)).toBeDefined();
  });
});

describe('reading mail', () => {
  it('opens a conversation and marks it as read', async () => {
    await openInbox();
    fireEvent.click(await screen.findByLabelText(/Wholesale order/));
    await reader();
    expect(await screen.findByTitle(en.reader.frameTitle('David Okafor'))).toBeDefined();
    await waitFor(() => expect(inInbox('Wholesale')?.isSeen).toBe(true));
  });

  it('leaves it unread when the person says so', async () => {
    await openInbox();
    fireEvent.click(await screen.findByLabelText(/Wholesale order/));
    const bar = await reader();
    await waitFor(() => expect(inInbox('Wholesale')?.isSeen).toBe(true));
    fireEvent.click(within(bar).getByLabelText(en.actions.unread));
    await waitFor(() => expect(inInbox('Wholesale')?.isSeen).toBe(false));
    await waitFor(() => expect(window.location.pathname).toBe(mailPath(mock.personal.id)));
    await new Promise((resolve) => setTimeout(resolve, 100));
    expect(inInbox('Wholesale')?.isSeen).toBe(false);
  });

  it('goes on to the next conversation after archiving, and brings the first back on undo', async () => {
    await openInbox();
    fireEvent.click(await screen.findByLabelText(/Wholesale order/));
    fireEvent.click(within(await reader()).getByLabelText(en.actions.archive));
    await waitFor(() => expect(screen.queryByLabelText(/Wholesale order/)).toBeNull());
    expect(await screen.findByRole('heading', { level: 1, name: /biến động số dư/ })).toBeDefined();
    fireEvent.click(screen.getByText(en.undo));
    expect(await screen.findByLabelText(/Wholesale order/)).toBeDefined();
    await waitFor(() => expect(inInbox('Wholesale')?.folderId).toBe(mock.personal.folder('inbox').id));
  });

  it('shows new mail by itself', async () => {
    await openInbox();
    await screen.findByLabelText(/Wholesale order/);
    mock.server.state.receive({ from: { address: 'new@example.com' }, subject: 'Brand new', text: 'Hello' });
    expect(await screen.findByLabelText(/Brand new/)).toBeDefined();
  });

  it('warns about a message that is not from whom it says', async () => {
    await openInbox('lan', mailPath(mock.personal.id, 'spam'));
    fireEvent.click(await screen.findByLabelText(/Your account is locked/));
    expect(await screen.findByText(en.reader.suspicious)).toBeDefined();
  });

  it('shows delivery problems of sent mail', async () => {
    await openInbox('lan', mailPath(mock.personal.id, 'sent'));
    fireEvent.click(await screen.findByLabelText(/Catalogue 2027/));
    expect(await screen.findByText(en.reader.failedText)).toBeDefined();
  });

  it('offers nothing that changes mail in a mailbox that may only be read', async () => {
    await openInbox('lan', mailPath(mock.orders.id));
    expect(await screen.findByText(en.list.onlyReading)).toBeDefined();
    fireEvent.click(await screen.findByLabelText(/Order GM-2290/));
    const bar = await reader();
    expect(within(bar).queryByLabelText(en.actions.archive)).toBeNull();
    expect(screen.queryByText(en.reader.reply)).toBeNull();
    expect(screen.queryByRole('button', { name: en.compose })).toBeNull();
  });
});

describe('searching', () => {
  it('finds mail in every mailbox, whatever its accents, and goes back', async () => {
    await openInbox();
    const box = await screen.findByRole('searchbox', { name: en.search.label });
    type(box, 'gom');
    fireEvent.submit(box.closest('form') as HTMLFormElement);
    expect((await screen.findAllByLabelText(/Báo giá men gốm/)).length).toBeGreaterThan(0);
    expect(window.location.search).toBe('?q=gom');
    fireEvent.click(screen.getByLabelText(en.search.clear));
    await waitFor(() => expect(window.location.pathname).toBe(mailPath(mock.personal.id)));
  });

  it('says so when there is nothing', async () => {
    await openInbox('lan', `${mailPath(mock.personal.id, 'search')}?q=zeppelin`);
    expect((await screen.findAllByText(en.search.none)).length).toBeGreaterThan(0);
  });
});

describe('without a connection', () => {
  it('keeps the page and sends the changes later', async () => {
    const app = await openInbox();
    await screen.findByLabelText(/Wholesale order/);
    mock.isOffline = true;
    window.dispatchEvent(new Event('offline'));
    expect(await screen.findByText(en.offline.title)).toBeDefined();
    const [row] = app.store.list(mock.personal.id, { kind: 'folder', folderId: mock.personal.folder('inbox').id, filter: 'all' }).rows;
    if (row) app.organizing.archive([row]);
    expect(await screen.findByText(new RegExp(en.offline.waiting(0, 1)))).toBeDefined();
    mock.isOffline = false;
    window.dispatchEvent(new Event('online'));
    await waitFor(() => expect(screen.queryByText(en.offline.title)).toBeNull());
    await waitFor(() => expect(app.store.hasUnsentEdits()).toBe(false));
  });
});

describe('the draft of an AI', () => {
  it('is sent after a look at it', async () => {
    await openInbox('lan', mailPath(mock.personal.id, 'approvals'));
    fireEvent.click(await screen.findByLabelText(/shipping to Osaka/));
    const card = await screen.findByRole('region', { name: en.approval.label });
    expect(within(card).getByText(en.approval.by('Mộc Assistant'))).toBeDefined();
    const send = within(card).getByRole('button', { name: en.approval.send });
    await waitFor(() => expect(send.hasAttribute('disabled')).toBe(false));
    fireEvent.click(send);
    await waitFor(() => expect(mock.personal.approvals).toEqual([]));
    expect(await screen.findByText(en.approval.sent)).toBeDefined();
  });
});

describe('the settings', () => {
  it('show a new app password once', async () => {
    await openInbox('lan', settingsPath('apps'));
    fireEvent.click(await screen.findByRole('button', { name: en.apps.create }));
    type(await screen.findByLabelText(en.apps.name), 'Outlook');
    fireEvent.submit(screen.getByLabelText(en.apps.name).closest('form') as HTMLFormElement);
    expect(await screen.findByText(en.apps.ready('Outlook'))).toBeDefined();
    expect(screen.getByText(/^\w{4}-\w{4}-\w{4}-\w{4}$/)).toBeDefined();
  });

  it('list the connections of AIs with what they may do', async () => {
    await openInbox('lan', settingsPath('ai'));
    expect((await screen.findAllByText('Mộc Assistant')).length).toBeGreaterThan(0);
    expect(screen.getAllByText(en.ai.sending.with_approval, { exact: false }).length).toBeGreaterThan(0);
  });

  it('show who else can open a shared mailbox', async () => {
    await openInbox('lan', settingsPath('general'));
    expect(await screen.findByText(en.general.you('lan'))).toBeDefined();
    expect(screen.queryByText('mai')).toBeNull();
    const shared = mock.server.state.mailboxes.find(({ address }) => address === 'support@gommoc.example');
    const choice = screen.getByLabelText(en.settings.mailbox);
    fireEvent.change(choice, { target: { value: shared?.id } });
    expect(await screen.findByText('mai')).toBeDefined();
  });

  it('change the language at once', async () => {
    const app = await openInbox('lan', settingsPath('general'));
    await screen.findAllByText(en.general.display);
    app.language.choose('vi');
    await waitFor(() => expect(screen.queryByText(en.general.display)).toBeNull());
    expect(document.documentElement.lang).toBe('vi');
  });
});

describe('connecting', () => {
  it('an application that is not known is refused without sending the person to it', async () => {
    await openInbox('lan', '/mail/connect-ai?client_id=unknown');
    expect(await screen.findByText(en.ai.consent.problems.unknown_client ?? '')).toBeDefined();
  });

  it('an AI shows who asks and what it may do', async () => {
    await openInbox('lan', '/mail/connect-ai?client_id=known');
    expect(await screen.findByText(en.ai.consent.title('Mộc Assistant'))).toBeDefined();
    expect(screen.getByText(en.ai.grant.withApproval)).toBeDefined();
  });

  it('a server links it to an address', async () => {
    await openInbox('lan', '/mail/connect-server?code=BCDF-GHJK');
    expect(await screen.findByText(/home-server/)).toBeDefined();
    expect(await screen.findByText(/203\.0\.113\.24/)).toBeDefined();
  });

  it('a wrong code can be typed again', async () => {
    await openInbox('lan', '/mail/connect-server?code=XXXX-XXXX');
    expect(await screen.findByText(en.servers.unknownCode)).toBeDefined();
  });
});
