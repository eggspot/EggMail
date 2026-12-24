import type { IconName } from '../../../web-shared/components/Icon';
import type { AuditEntry } from '../api/companyTypes';

export interface AuditSentence {
  text: string;
  icon: IconName;
  mark?: { label: string; tone: 'warn' | 'bad' };
}

const VERBS: Record<string, string> = {
  add: 'Added',
  change: 'Changed',
  remove: 'Removed',
  'reset-password': 'Reset the password of',
  rotate: 'Renewed',
  'rotate-secret': 'Renewed the secret of',
  release: 'Released',
  replay: 'Repeated',
  restore: 'Restored',
  retry: 'Tried again',
  test: 'Tested',
};

const THINGS: Record<string, [string, IconName]> = {
  'api-keys': ['an API key', 'key'],
  certificates: ['a certificate', 'certificate'],
  'certificates.acme': ['an automatic certificate', 'certificate'],
  domains: ['a domain', 'globe'],
  'domains.inbound': ['how a domain receives mail', 'inbox'],
  groups: ['a group', 'group'],
  holds: ['a hold', 'hourglass'],
  'identity-provider': ['the sign-in service of the company', 'sign-in'],
  'inbound.messages': ['received mail', 'inbox'],
  'linked-servers': ['a linked server', 'link'],
  'mail-rules': ['a mail rule', 'filter'],
  'mail.agents': ['an AI connection', 'spark'],
  'mail.agent-consent': ['an AI connection', 'spark'],
  'mail.app-passwords': ['an app password', 'key'],
  'mail.linked-servers': ['a linked server', 'link'],
  'mail.mailboxes.auto-reply': ['an automatic reply', 'reply'],
  'mail.mailboxes.forwarding': ['where a mailbox forwards its mail', 'forward'],
  'mail.mailboxes.quarantine': ['a held message', 'spam'],
  'mail.mailboxes.rules': ['a personal mail rule', 'filter'],
  'mail.mailboxes.senders': ['a sender on a personal list', 'block'],
  'mail.sharing': ['who sees a calendar or address book', 'calendar'],
  mailboxes: ['a mailbox', 'mailbox'],
  'mailboxes.aliases': ['another address of a mailbox', 'mailbox'],
  'mailboxes.members': ['who uses a mailbox', 'users'],
  'me.password': ['their own password', 'key'],
  'me.recovery-codes': ['their own recovery codes', 'key'],
  'me.second-factors': ['their own second step', 'shield'],
  'me.sessions': ['their own sign-ins', 'sign-out'],
  people: ['a person', 'users'],
  policy: ['the rules of the company', 'shield'],
  quarantine: ['a held message', 'spam'],
  'relay-routes': ['a relay route', 'route'],
  senders: ['a sender on the list of the company', 'block'],
  'sending-addresses': ['a sending address', 'mail'],
  settings: ['a setting', 'settings'],
  'smtp-credentials': ['an SMTP sign-in', 'key'],
  suppressions: ['an address that gets no mail', 'block'],
  tenants: ['a company', 'building'],
  'tenants.by-external-id': ['a company', 'building'],
  'tenants.sending-address': ['the sending address of a company', 'mail'],
  'tls-policies': ['a TLS policy', 'lock'],
  users: ['a user', 'user'],
  'users.app-passwords': ['an app password of a user', 'key'],
  'users.external-logins': ['how a user signs in elsewhere', 'link'],
  webhooks: ['a webhook', 'plug'],
  'webhook-events': ['a webhook event', 'plug'],
};

const SENTENCES: Record<string, AuditSentence> = {
  'compliance.export': { text: 'Downloaded mail of the company', icon: 'eye', mark: { label: 'Looked into mail', tone: 'warn' } },
  'compliance.read': { text: 'Read a message of somebody else', icon: 'eye', mark: { label: 'Looked into mail', tone: 'warn' } },
  'compliance.search': { text: 'Searched in the mail of the company', icon: 'eye', mark: { label: 'Looked into mail', tone: 'warn' } },
  'domains.dkim.rotate': { text: 'Started a new DKIM key', icon: 'key' },
  'domains.dkim.rotate.remove': { text: 'Kept the old DKIM key', icon: 'key' },
  'holds.remove': { text: 'Released a hold', icon: 'hourglass' },
  'identity-provider.remove': { text: 'Disconnected the sign-in service', icon: 'sign-in' },
  'mail.link-requests.remove': { text: 'Refused a linked server', icon: 'link' },
  'mail.moderation.release': { text: 'Let a message into a group', icon: 'group' },
  'mail.moderation.remove': { text: 'Refused a message to a group', icon: 'group' },
  'mailboxes.members.remove': { text: 'Took a mailbox away from a person', icon: 'users' },
  'maintenance.run': { text: 'Started the maintenance', icon: 'pulse' },
  'me.password.add': { text: 'Changed their own password', icon: 'key' },
  'me.recovery-codes.add': { text: 'Made new recovery codes', icon: 'key' },
  'me.second-factors.authenticator-app.add': { text: 'Set up an authenticator app', icon: 'shield' },
  'me.second-factors.authenticator-app.start': { text: 'Began to set up an authenticator app', icon: 'shield' },
  'me.second-factors.passkey.add': { text: 'Added a passkey', icon: 'shield' },
  'me.second-factors.passkey.start': { text: 'Began to add a passkey', icon: 'shield' },
  'me.sessions.remove': { text: 'Signed out elsewhere', icon: 'sign-out' },
  'people.second-factors.remove': { text: 'Removed the second steps of a person', icon: 'shield' },
  'people.sessions.remove': { text: 'Signed a person out everywhere', icon: 'sign-out' },
  'quarantine.remove': { text: 'Deleted a held message', icon: 'trash' },
  'sign-in': { text: 'Signed in', icon: 'sign-in' },
  'sign-in.refused': { text: 'Sign-in refused', icon: 'sign-in', mark: { label: 'Refused', tone: 'bad' } },
  'users.access-tokens.add': { text: 'Signed in for a user', icon: 'user', mark: { label: 'Acts for a user', tone: 'warn' } },
  'users.access-tokens.remove': { text: 'Ended the access for a user', icon: 'user' },
  'users.second-factors.remove': { text: 'Removed the second steps of a user', icon: 'shield' },
  'verp-keys.rotate': { text: 'Renewed the keys of bounce addresses', icon: 'key' },
  'webhooks.previous-secret.remove': { text: 'Removed the old secret of a webhook', icon: 'plug' },
};

const inWords = (code: string) => code.replace(/[.-]/g, ' ').replace(/([a-z])([A-Z])/g, '$1 $2').toLowerCase();

function senderSentence({ action, detail }: AuditEntry): AuditSentence | undefined {
  if (action !== 'senders.add') return undefined;
  return detail.isTrusted ? { text: 'Trusted a sender', icon: 'check' } : { text: 'Blocked a sender', icon: 'block' };
}

function personSentence({ action, detail }: AuditEntry): AuditSentence | undefined {
  const isDisabling = ['people.change', 'users.change'].includes(action) && detail.enabled === false;
  return isDisabling ? { text: 'Disabled a person', icon: 'pause' } : undefined;
}

function composed(action: string): AuditSentence {
  const parts = action.split('.');
  const verb = VERBS[parts.at(-1) ?? ''];
  const thing = parts.slice(0, -1).join('.');
  if (!verb || !thing) return { text: `Used ${inWords(action)}`, icon: 'log' };
  const [name, icon] = THINGS[thing] ?? [inWords(thing), 'log' as const];
  return { text: `${verb} ${name}`, icon };
}

export function sentenceOf(entry: AuditEntry): AuditSentence {
  return SENTENCES[entry.action] ?? senderSentence(entry) ?? personSentence(entry) ?? composed(entry.action);
}

const WAYS_IN: Record<string, string> = {
  password: 'With the password',
  passkey: 'With a passkey',
  authenticator_app: 'With the password and an authenticator app',
  recovery_code: 'With the password and a recovery code',
  identity_provider: 'With the sign-in service of the company',
  scim: 'By the directory of the company',
};
const REFUSALS: Record<string, string> = {
  wrong_password: 'Wrong password',
  wrong_second_step: 'Wrong second step',
  unknown_passkey: 'Unknown passkey',
  company_sign_in_required: 'The company uses its own sign-in service',
};
const YES_OR_NO: Record<string, string> = { true: 'yes', false: 'no' };

function valueText(value: unknown): string {
  if (Array.isArray(value)) return value.map(valueText).join(', ');
  if (typeof value === 'object') return JSON.stringify(value);
  const text = String(value);
  return YES_OR_NO[text] ?? text;
}

function detailPart([name, value]: [string, unknown]): string {
  const text = valueText(value);
  if (name === 'by') return WAYS_IN[text] ?? `By ${inWords(text)}`;
  if (name === 'reason') return REFUSALS[text] ?? `Reason: ${inWords(text.replace(/_/g, ' '))}`;
  if (name === 'fields') return `Changed ${(value as unknown[]).map((field) => inWords(String(field))).join(', ')}`;
  if (name === 'role') return { member: 'Mail only', tenant: 'Administrator', admin: 'Administrator of the server' }[text] ?? text;
  if (name === 'enabled') return value ? 'May sign in' : 'May not sign in';
  const label = inWords(name);
  return `${label.charAt(0).toUpperCase()}${label.slice(1)}: ${text}`;
}

export function detailText(detail: Record<string, unknown>): string {
  const isShown = (name: string, value: unknown) => name !== 'isTrusted' && value !== null && value !== '' && !(Array.isArray(value) && !value.length);
  return Object.entries(detail)
    .filter(([name, value]) => isShown(name, value))
    .map(detailPart)
    .join('; ');
}

export const AUDIT_SUBJECTS = [
  { value: '', label: 'Any change' },
  { value: 'people', label: 'People' },
  { value: 'sign-in', label: 'Sign-in' },
  { value: 'groups', label: 'Groups' },
  { value: 'mailboxes', label: 'Mailboxes' },
  { value: 'domains', label: 'Domains' },
  { value: 'mail-rules', label: 'Mail rules' },
  { value: 'senders', label: 'Blocked and trusted senders' },
  { value: 'quarantine', label: 'Quarantine' },
  { value: 'compliance', label: 'Looking into mail' },
  { value: 'holds', label: 'Holds' },
  { value: 'policy', label: 'Rules of the company' },
  { value: 'identity-provider', label: 'Sign-in service' },
  { value: 'api-keys', label: 'API keys' },
  { value: 'smtp-credentials', label: 'SMTP sign-ins' },
  { value: 'webhooks', label: 'Webhooks' },
  { value: 'settings', label: 'Settings' },
  { value: 'mail.', label: 'What people changed in their own mail' },
  { value: 'me.', label: 'What people changed in their own account' },
];
