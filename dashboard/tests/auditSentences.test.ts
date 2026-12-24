import { describe, expect, it } from 'vitest';
import type { AuditEntry } from '../src/api/companyTypes';
import { AUDIT_SUBJECTS, detailText, sentenceOf } from '../src/lib/auditSentences';
import { dayName } from '../src/lib/times';

const entry = (action: string, detail: Record<string, unknown> = {}): AuditEntry => ({
  id: 'e1',
  at: '2026-12-24T09:14:00.000Z',
  tenantId: 't_1',
  actorKind: 'person',
  actorId: null,
  actor: 'anna@example.com',
  address: null,
  action,
  objectKind: 'person',
  objectId: null,
  object: null,
  detail,
});
const textOf = (action: string, detail?: Record<string, unknown>) => sentenceOf(entry(action, detail)).text;

describe('the audit log in sentences', () => {
  it('says what somebody did', () => {
    expect(textOf('people.add')).toBe('Added a person');
    expect(textOf('people.change', { enabled: false })).toBe('Disabled a person');
    expect(textOf('people.reset-password')).toBe('Reset the password of a person');
    expect(textOf('mailboxes.members.change')).toBe('Changed who uses a mailbox');
    expect(textOf('senders.add', { isTrusted: false })).toBe('Blocked a sender');
    expect(textOf('senders.add', { isTrusted: true })).toBe('Trusted a sender');
    expect(textOf('webhooks.rotate-secret')).toBe('Renewed the secret of a webhook');
  });

  it('marks what an administrator should notice', () => {
    expect(sentenceOf(entry('sign-in.refused')).mark?.tone).toBe('bad');
    for (const action of ['compliance.search', 'compliance.read', 'compliance.export']) expect(sentenceOf(entry(action)).mark?.label).toBe('Looked into mail');
  });

  it('never shows a code, not even one it does not know', () => {
    expect(textOf('new-things.add')).toBe('Added new things');
    expect(textOf('something')).toBe('Used something');
  });

  it('names the details, and leaves out what is empty', () => {
    expect(detailText({ by: 'passkey' })).toBe('With a passkey');
    expect(detailText({ reason: 'wrong_password' })).toBe('Wrong password');
    expect(detailText({ fields: ['requiresSecondFactor', 'name'] })).toBe('Changed requires second factor, name');
    expect(detailText({ role: 'tenant', enabled: true, scopes: [], note: null })).toBe('Administrator; May sign in');
    expect(detailText({ isOn: true })).toBe('Is on: yes');
  });

  it('can be searched by every subject once', () => {
    const values = AUDIT_SUBJECTS.map(({ value }) => value);
    expect(new Set(values).size).toBe(values.length);
  });
});

describe('the days of the log', () => {
  it('are named today and yesterday', () => {
    const now = new Date(2026, 11, 24, 10);
    expect(dayName(new Date(2026, 11, 24, 1).toISOString(), now)).toMatch(/^Today, /);
    expect(dayName(new Date(2026, 11, 23, 23).toISOString(), now)).toMatch(/^Yesterday, /);
    expect(dayName(new Date(2025, 11, 23).toISOString(), now)).toContain('2025');
  });
});
