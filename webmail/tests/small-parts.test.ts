import { describe, expect, it, vi } from 'vitest';
import type { Agent, Mailbox } from '../src/api/types';
import { en } from '../src/i18n/en';
import { formatsOf } from '../src/i18n/formats';
import { vi as vietnamese } from '../src/i18n/vi';
import { grantOf, grantProblem, listedRecipients, newGrant } from '../src/lib/grants';
import { mailPath, placeOf } from '../src/lib/places';
import { Shortcuts } from '../src/lib/shortcuts';
import { timeLeft } from '../src/pages/settings/ImportJob';
import { Preferences } from '../src/state/preferences';
import { mailbox } from './samples';

const ID = 'a'.repeat(32);
const THREAD = 'b'.repeat(32);

describe('the address of a page', () => {
  it.each([
    ['/mail/', { page: 'start' }],
    ['/mail', { page: 'start' }],
    ['/mail/nothing', { page: 'start' }],
    ['/mail/choose', { page: 'choose' }],
    ['/mail/settings', { page: 'settings', tab: 'general' }],
    ['/mail/settings/ai', { page: 'settings', tab: 'ai' }],
    ['/mail/settings/unknown', { page: 'settings', tab: 'general' }],
    [mailPath(ID), { page: 'mail', mailboxId: ID, view: 'inbox', threadId: null }],
    [mailPath(ID, 'archive', THREAD), { page: 'mail', mailboxId: ID, view: 'archive', threadId: THREAD }],
    [`/mail/${ID}/inbox/not-an-id`, { page: 'mail', mailboxId: ID, view: 'inbox', threadId: null }],
  ])('%s', (path, place) => {
    expect(placeOf(path)).toEqual(place);
  });
});

describe('times', () => {
  const now = new Date(2026, 11, 23, 15, 30);
  const at = (...parts: [number, number, number, number, number]) => new Date(...parts).toISOString();
  const formats = formatsOf(en, () => now);

  it('fit into the narrow head of the calendar of a phone', () => {
    const [monday, sunday, january] = [new Date(2026, 11, 21), new Date(2026, 11, 27), new Date(2027, 0, 3)];
    expect(formats.shortWeek(monday, sunday)).toBe('21 – 27 Dec');
    expect(formats.shortWeek(sunday, january)).toBe('27 Dec – 3 Jan');
    const short = formatsOf(vietnamese, () => now);
    expect([short.shortWeek(monday, sunday), short.shortWeek(sunday, january)]).toEqual(['21 – 27/12', '27/12 – 3/1']);
    expect(short.shortMonth(monday)).toBe('12/2026');
  });

  it('get shorter the closer they are', () => {
    expect(formats.listTime(at(2026, 11, 23, 9, 5))).toBe('09:05');
    expect(formats.listTime(at(2026, 11, 22, 23, 59))).toBe('Yesterday');
    expect(formats.listTime(at(2026, 2, 4, 9, 5))).toBe('4 Mar');
    expect(formats.listTime(at(2025, 2, 4, 9, 5))).toBe('4 Mar 2025');
  });

  it('are said in words', () => {
    expect(formats.ago(at(2026, 11, 23, 15, 25))).toBe('5 minutes ago');
    expect(formats.ago(at(2026, 11, 22, 10, 0))).toBe('yesterday');
    expect(formats.duration(12 * 60_000)).toBe('12 minutes');
  });

  it('follow the language', () => {
    const inVietnamese = formatsOf(vietnamese, () => now);
    expect(inVietnamese.listTime(at(2026, 11, 22, 9, 5))).toBe(vietnamese.yesterday);
    expect(inVietnamese.number(1234567)).toBe('1.234.567');
  });
});

it('writes sizes with the unit that fits', () => {
  const { bytes } = formatsOf(en);
  expect([0, 999, 1000, 96_000, 1_500_000, 5_000_000_000].map(bytes)).toEqual(['0 B', '999 B', '1 KB', '94 KB', '1.4 MB', '4.7 GB']);
});

describe('what an AI may do', () => {
  const personal = mailbox({ id: 'personal', permission: 'manage' });
  const shared: Mailbox = mailbox({ id: 'shared', permission: 'send' });

  it('starts with reading, drafting and sending after approval, in one mailbox', () => {
    expect(newGrant('Assistant', [shared, personal])).toMatchObject({
      mailboxIds: ['personal'],
      canDraft: true,
      canOrganize: false,
      sending: 'with_approval',
      recipients: 'known_contacts',
      dailySendLimit: 20,
    });
  });

  it('is not complete without a name, a mailbox and the listed people', () => {
    const grant = newGrant('Assistant', [personal]);
    expect(grantProblem(grant, en)).toBeNull();
    expect(grantProblem({ ...grant, name: ' ' }, en)).toBe(en.ai.grant.needsName);
    expect(grantProblem({ ...grant, mailboxIds: [] }, en)).toBe(en.ai.grant.needsMailbox);
    expect(grantProblem({ ...grant, recipients: 'list' }, en)).toBe(en.ai.grant.needsList);
    expect(grantProblem({ ...grant, recipients: 'list', sending: 'never' }, en)).toBeNull();
  });

  it('is sent without what only describes the connection', () => {
    const agent = { ...newGrant('A', [personal]), id: '1', sentToday: 3, client: null, createdAt: '', lastUsedAt: null } satisfies Agent;
    expect(Object.keys(grantOf(agent))).not.toContain('sentToday');
    expect(listedRecipients('a@example.com, @example.org\na@example.com')).toEqual(['a@example.com', '@example.org']);
  });
});

it('tells how long an import still takes once it has run for a while', () => {
  const first = { at: 0, done: 0 };
  expect(timeLeft(first, { at: 5_000, done: 100 }, 1000)).toBeNull();
  expect(timeLeft(first, { at: 20_000, done: 0 }, 1000)).toBeNull();
  expect(timeLeft(first, { at: 20_000, done: 100 }, null)).toBeNull();
  expect(timeLeft(first, { at: 20_000, done: 100 }, 1000)).toBe(180_000);
});

it('remembers whose images may be shown', () => {
  const preferences = new Preferences();
  expect(preferences.showsImagesOf('shop.example')).toBe(false);
  preferences.trust('shop.example');
  expect(new Preferences().showsImagesOf('shop.example')).toBe(true);
  preferences.stopTrusting('shop.example');
  expect(preferences.showsImagesOf('shop.example')).toBe(false);
  preferences.images = 'always';
  expect(preferences.showsImagesOf('other.example')).toBe(true);
});

describe('keyboard shortcuts', () => {
  const press = (key: string, target: Element = document.body, change: KeyboardEventInit = {}) =>
    target.dispatchEvent(new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true, ...change }));

  function listen() {
    const shortcuts = new Shortcuts();
    const [archive, inbox] = [vi.fn(), vi.fn()];
    shortcuts.add({ archive, inbox });
    return { archive, inbox, shortcuts, stop: shortcuts.start() };
  }

  it('work with one key or with g and another', () => {
    const { archive, inbox, stop } = listen();
    press('e');
    press('g');
    press('i');
    press('i');
    stop();
    press('e');
    expect(archive).toHaveBeenCalledTimes(1);
    expect(inbox).toHaveBeenCalledTimes(1);
  });

  it('stay quiet while somebody types or uses the browser', () => {
    const { archive, stop } = listen();
    const field = document.body.appendChild(document.createElement('input'));
    press('e', field);
    press('e', document.body, { ctrlKey: true });
    field.remove();
    stop();
    expect(archive).not.toHaveBeenCalled();
  });

  it('go to the page that was opened last', () => {
    const { archive, shortcuts, stop } = listen();
    const above = vi.fn();
    const leave = shortcuts.add({ archive: above });
    press('e');
    leave();
    press('e');
    stop();
    expect(above).toHaveBeenCalledTimes(1);
    expect(archive).toHaveBeenCalledTimes(1);
  });
});
