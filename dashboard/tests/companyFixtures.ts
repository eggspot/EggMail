import type { CompanyPerson, CompanyPolicy, HeldMail, MailGroup, MailRule } from '../src/api/companyTypes';

export const listed = <T,>(items: T[]) => ({ items, next_cursor: null });

export const anna: CompanyPerson = {
  id: 'u_anna',
  userName: 'anna@example.com',
  name: 'Anna Nguyen',
  role: 'member',
  scopes: null,
  enabled: true,
  hasSecondFactor: true,
  externalId: null,
  createdAt: '2026-10-01T09:00:00.000Z',
  mailboxes: [{ id: 'mb1', address: 'anna@example.com', permission: 'manage' }],
  mayChange: true,
};

export const boss: CompanyPerson = {
  ...anna,
  id: 'u_tenant',
  userName: 'tenant',
  name: null,
  role: 'tenant',
  hasSecondFactor: false,
  mailboxes: [],
};

export const policy: CompanyPolicy = {
  requiresSecondFactor: false,
  onlyCompanySignIn: false,
  shortestPassword: 10,
  allowsAppPasswords: true,
  createsMailboxes: true,
  forwarding: 'anywhere',
  dangerousFiles: 'hold',
  dangerousFileTypes: ['exe', 'js'],
  peopleReleaseMail: true,
  marksExternalSenders: true,
  keepsMailDays: null,
  keepsDiscardedDays: 30,
  keepsAuditDays: 400,
};

export const team: MailGroup = {
  id: 'g1',
  domainId: 'd1',
  address: 'team@example.com',
  name: 'Everybody',
  whoMayWrite: 'company',
  isModerated: false,
  externalId: null,
  createdAt: '2026-10-01T09:00:00.000Z',
  members: [
    { address: 'anna@example.com', isModerator: true },
    { address: 'bao@example.com', isModerator: false },
  ],
};

export const legalNote: MailRule = {
  id: 'r1',
  name: 'Legal note',
  direction: 'outgoing',
  enabled: true,
  order: 0,
  changedAt: '2026-10-01T09:00:00.000Z',
  rule: {
    matches: 'all',
    conditions: [{ look: 'is_external', value: true }],
    actions: [{ do: 'add_text', atTop: false, text: 'Example Ltd' }],
    stops: false,
  },
};

export const held: HeldMail = {
  id: 'h1',
  receivedAt: '2026-10-12T07:00:00.000Z',
  from: 'billing@unknown.example',
  to: 'anna@example.com',
  subject: 'Your invoice',
  size: 48_211,
  reason: 'virus',
  detail: 'Eicar-Test-Signature',
  heldFor: 'mailbox',
};
