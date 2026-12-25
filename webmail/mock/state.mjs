import { newId, refuseFor } from './http.mjs';
import { MockMailbox } from './mailbox.mjs';
import { sampleContacts, sampleEvents, sampleSharedEvents, sampleHeld, sampleMailboxes } from './samples.mjs';

const DELIVERY_MS = 2_500;
const BEAT_MS = 20_000;

const person = (name, role, change = {}) => ({
  id: newId(),
  name,
  password: 'eggmail-demo',
  role,
  mustChangePassword: false,
  mailboxIds: [],
  secondFactors: [],
  mustSetUpSecondFactor: false,
  ...change,
});

export class MockState {
  sessions = new Map();
  uploads = new Map();
  sent = new Map();
  appPasswords = [{ id: newId(), name: 'iPhone', createdAt: '2026-11-02T03:00:00Z', lastUsedAt: new Date().toISOString() }];
  linkedServers = [];
  preferences = { undoSeconds: 5, notifies: 'inbox', readReceipts: 'ask', weekStartsOn: 'monday' };
  contacts = sampleContacts();
  calendars = [{ id: newId(), name: 'Lịch của tôi', color: 'blue', isDefault: true, access: 'own', owner: null, sharedWith: 0 }];
  sharedCalendars = [{ id: newId(), name: 'Lịch xưởng', color: 'green', isDefault: false, access: 'read', owner: 'Vũ Quỳnh Mai', sharedWith: 0 }];
  addressBook = { id: newId(), name: 'Contacts', access: 'own', owner: null, sharedWith: 0 };
  shares = new Map();
  events = [];
  waitingForGroups = [];
  followers = new Set();
  timers = new Set();

  constructor({ hurry = 1 } = {}) {
    this.hurry = hurry;
    this.mailboxes = sampleMailboxes((mailbox) => this.announce(mailbox));
    const [personal, support, orders] = this.mailboxes;
    this.users = [
      person('lan', 'tenant', { mailboxIds: [personal.id, support.id, orders.id] }),
      person('mai', 'member', { mailboxIds: [support.id] }),
      person('new', 'member'),
      person('first', 'member', { mustChangePassword: true, mailboxIds: [support.id] }),
      person('admin', 'admin'),
      person('careful', 'member', { mustSetUpSecondFactor: true, mailboxIds: [support.id] }),
    ];
    for (const event of sampleEvents()) this.addEvent({ ...event, calendarId: this.calendars[0].id });
    for (const event of sampleSharedEvents()) this.addEvent({ ...event, calendarId: this.sharedCalendars[0].id });
    [personal.held, this.waitingForGroups] = sampleHeld(personal.address);
    const agent = {
      id: newId(),
      name: 'Mộc Assistant',
      mailboxIds: [personal.id],
      canDraft: true,
      canOrganize: true,
      sending: 'with_approval',
      recipients: 'known_contacts',
      allowedRecipients: [],
      dailySendLimit: 20,
      sentToday: 1,
      client: { id: 'mock-client', name: 'Mộc Assistant', host: 'assistant.example', isVerified: true },
      createdAt: '2026-12-01T02:00:00Z',
      lastUsedAt: new Date().toISOString(),
    };
    this.agents = [agent];
    for (const approval of personal.approvals) approval.connection = { id: agent.id, name: agent.name };
    const minutesAgo = (minutes) => new Date(Date.now() - minutes * 60_000).toISOString();
    const did = (minutes, action, detail, refused = false) => ({
      id: newId(),
      agentId: agent.id,
      mailboxId: personal.id,
      at: minutesAgo(minutes),
      action,
      detail,
      refused,
    });
    this.activity = [
      did(23, 'send_message', {
        subject: 'Re: Question about shipping to Osaka',
        to: ['yuki.tanaka@example.jp'],
        result: 'waiting_for_approval',
      }),
      did(24, 'read_thread', { subject: 'Question about shipping to Osaka' }),
      did(25, 'search_messages', { query: 'Osaka', found: 1 }),
      did(190, 'send_message', { subject: 'Hello', to: ['stranger@example.net'], reason: 'recipient_not_allowed' }, true),
    ];
  }

  later(milliseconds, work) {
    const timer = setTimeout(() => {
      this.timers.delete(timer);
      work();
    }, milliseconds / this.hurry);
    this.timers.add(timer);
  }

  mailboxesOf(user) {
    return user.mailboxIds.map((id) => this.mailboxes.find((mailbox) => mailbox.id === id));
  }

  membersOf(mailbox, me) {
    const members = this.users.filter((user) => user.mailboxIds.includes(mailbox.id));
    return members.map((user) => ({
      userName: user.name,
      permission: mailbox.permission,
      addedAt: new Date(Date.now() - 40 * 24 * 60 * 60 * 1000).toISOString(),
      isMe: user === me,
    }));
  }

  addEvent(event) {
    const added = { uid: newId(), ...event, id: newId(), calendarId: event.calendarId ?? this.calendars[0].id };
    this.events.push(added);
    return added;
  }

  addMailbox(address, displayName, user) {
    const mailbox = new MockMailbox({ address, displayName }, (changed) => this.announce(changed));
    this.mailboxes.push(mailbox);
    user.mailboxIds.push(mailbox.id);
    this.tell(user, 'mailboxes');
    return mailbox;
  }

  mailboxFor(user, id, permission) {
    const mailbox = this.mailboxesOf(user).find((each) => each.id === id);
    const ranks = ['read', 'send', 'manage'];
    if (mailbox && ranks.indexOf(mailbox.permission) < ranks.indexOf(permission)) refuseFor('permission_missing');
    return mailbox;
  }

  announce(mailbox) {
    const isMember = ({ user }) => user.mailboxIds.includes(mailbox.id);
    for (const follower of [...this.followers].filter(isMember)) this.write(follower, 'changed', [mailbox]);
  }

  tell(user, event) {
    for (const follower of this.followers) if (follower.user === user) this.write(follower, event, this.mailboxesOf(user));
  }

  write({ response }, event, mailboxes) {
    const data = { mailboxes: mailboxes.map(({ id, sequence }) => ({ id, changeSequence: sequence })) };
    response.write(`event: ${event}\ndata: ${JSON.stringify(data)}\n\n`);
  }

  follow(user, response) {
    const follower = { user, response };
    response.writeHead(200, { 'Content-Type': 'text/event-stream', 'Cache-Control': 'no-store' });
    this.followers.add(follower);
    this.write(follower, 'mailboxes', this.mailboxesOf(user));
    const beat = setInterval(() => response.write(': alive\n\n'), BEAT_MS);
    response.on('close', () => {
      clearInterval(beat);
      this.followers.delete(follower);
    });
  }

  deliver(mailbox, sent) {
    this.later(DELIVERY_MS, () => {
      const recipients = sent.delivery.recipients.map((recipient) => this.deliverTo(recipient, sent));
      const states = new Set(recipients.map((recipient) => recipient.state));
      const state = states.size > 1 ? 'partly_delivered' : [...states][0];
      if (!mailbox.get(sent.id)) return;
      mailbox.touch(sent, { delivery: { state, recipients } });
      mailbox.announce();
    });
  }

  deliverTo({ address }, sent) {
    if (address.startsWith('nobody@')) {
      return { address, state: 'failed', code: 550, status: '5.1.1', reason: 'No such user here' };
    }
    const target = this.mailboxes.find((mailbox) => mailbox.address === address);
    if (target) {
      const { from, to, cc, subject, html, files } = sent;
      target.add({ from, to, cc, subject, html, files, isSeen: false });
      target.announce();
    }
    return { address, state: 'delivered' };
  }

  receive({ from, subject, text }) {
    const [mailbox] = this.mailboxes;
    const to = [{ name: mailbox.displayName, address: mailbox.address }];
    const message = mailbox.add({ from, to, subject, text, isSeen: false });
    mailbox.announce();
    return message;
  }

  close() {
    for (const timer of this.timers) clearTimeout(timer);
    for (const { response } of this.followers) response.end();
  }
}
