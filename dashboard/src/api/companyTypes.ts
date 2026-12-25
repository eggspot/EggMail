import type { MailboxPermission } from './types';

export type CompanyRole = 'tenant' | 'member';

export const SCOPE_NAMES = {
  people: 'People, groups and sign-in',
  mailboxes: 'Mailboxes',
  protection: 'Mail rules, senders and quarantine',
  compliance: 'Audit log, holds and search in mail',
  domains: 'Domains and DNS',
  read: 'Messages and statistics',
  send: 'Sending',
  webhooks: 'Webhooks',
  suppressions: 'Suppression list',
  keys: 'API keys and SMTP sign-ins',
  'inbound:read': 'Reading received mail',
  'inbound:write': 'Changing received mail',
} as const;

export type Scope = keyof typeof SCOPE_NAMES;

export interface CompanyPerson {
  id: string;
  userName: string;
  name: string | null;
  role: CompanyRole;
  scopes: Scope[] | null;
  enabled: boolean;
  hasSecondFactor: boolean;
  externalId: string | null;
  createdAt: string;
  mailboxes: { id: string; address: string; permission: MailboxPermission }[];
  mayChange: boolean;
  password?: string;
}

export interface NewPerson {
  userName?: string;
  name?: string;
  password?: string;
  role?: CompanyRole;
  scopes?: Scope[];
  mailbox?: { address?: string; quotaBytes?: number };
}

export interface PersonPatch {
  name?: string | null;
  enabled?: boolean;
  role?: CompanyRole;
  scopes?: Scope[] | null;
}

export type GroupWriters = 'everyone' | 'company' | 'members';

export interface GroupMember {
  address: string;
  isModerator: boolean;
}

export interface MailGroup {
  id: string;
  domainId: string;
  address: string;
  name: string;
  whoMayWrite: GroupWriters;
  isModerated: boolean;
  externalId: string | null;
  createdAt: string;
  members: GroupMember[];
}

export interface GroupBody {
  address?: string;
  name?: string;
  whoMayWrite?: GroupWriters;
  isModerated?: boolean;
  members?: GroupMember[];
}

export type ForwardingRule = 'anywhere' | 'company' | 'nobody';
export type DangerousFileRule = 'deliver' | 'hold' | 'refuse';

export interface CompanyPolicy {
  requiresSecondFactor: boolean;
  onlyCompanySignIn: boolean;
  shortestPassword: number;
  allowsAppPasswords: boolean;
  createsMailboxes: boolean;
  forwarding: ForwardingRule;
  dangerousFiles: DangerousFileRule;
  dangerousFileTypes: string[];
  peopleReleaseMail: boolean;
  marksExternalSenders: boolean;
  keepsMailDays: number | null;
  keepsDiscardedDays: number | null;
  keepsAuditDays: number;
}

export type TextTest = 'contains' | 'contains_not' | 'is' | 'begins_with' | 'ends_with';

export type RuleCondition =
  | { look: 'from' | 'recipient' | 'subject' | 'body' | 'attachment_name'; test: TextTest; value: string }
  | { look: 'header'; name: string; test: TextTest; value: string }
  | { look: 'has_attachment' | 'is_external' | 'is_from_list'; value: boolean }
  | { look: 'larger_than'; bytes: number };

export type CompanyAction =
  | { do: 'refuse'; text: string }
  | { do: 'hold' }
  | { do: 'treat_as_spam' }
  | { do: 'add_text'; atTop: boolean; text: string }
  | { do: 'add_to_subject'; text: string }
  | { do: 'copy_to'; addresses: string[] };

export interface CompanyMailRule {
  matches: 'all' | 'any';
  conditions: RuleCondition[];
  actions: CompanyAction[];
  stops: boolean;
}

export type RuleDirection = 'incoming' | 'outgoing';

export interface MailRuleBody {
  name: string;
  direction: RuleDirection;
  enabled: boolean;
  order: number;
  rule: CompanyMailRule;
}

export interface MailRule extends MailRuleBody {
  id: string;
  changedAt: string;
}

export interface SenderEntry {
  id: string;
  sender: string;
  isTrusted: boolean;
  createdAt: string;
}

export type HeldReason = 'virus' | 'dangerous_file' | 'company_rule' | 'moderation';

export interface HeldMail {
  id: string;
  receivedAt: string;
  from: string;
  to: string;
  subject: string | null;
  size: number;
  reason: HeldReason;
  detail: string | null;
  heldFor: 'mailbox' | 'group';
}

export interface IdentityProviderInfo {
  provider: {
    name: string;
    issuer: string;
    clientId: string;
    hasClientSecret: boolean;
    linksByAddress: boolean;
    enabled: boolean;
    changedAt: string;
  } | null;
  callbackUrl: string | null;
  loginProvider: string;
  scimUrl: string | null;
}

export interface IdentityProviderBody {
  name: string;
  issuer: string;
  clientId: string;
  clientSecret?: string;
  linksByAddress: boolean;
  enabled: boolean;
}

export interface AuditEntry {
  id: string;
  at: string;
  tenantId: string | null;
  actorKind: string;
  actorId: string | null;
  actor: string;
  address: string | null;
  action: string;
  objectKind: string;
  objectId: string | null;
  object: string | null;
  detail: Record<string, unknown>;
}

export interface AuditQuery {
  action?: string;
  actor?: string;
  object?: string;
  from?: string;
  to?: string;
  tenantId?: string;
  cursor?: string;
}

export interface LegalHold {
  id: string;
  name: string;
  mailboxIds: string[];
  createdBy: string;
  createdAt: string;
  releasedAt: string | null;
}

export interface FoundMail {
  mailboxId: string;
  mailbox: string;
  id: string;
  receivedAt: string;
  from: string | null;
  subject: string | null;
  snippet: string;
  size: number;
  attachmentCount: number;
  wasDeleted: boolean;
}

export interface MailSearch {
  text?: string;
  mailboxId?: string;
  from?: string;
  after?: string;
  before?: string;
  cursor?: string;
}

export interface DmarcSource {
  source: string;
  messageCount: number;
  passed: number;
  refused: number;
}

export interface DmarcReport {
  id: string;
  reporter: string;
  name: string;
  beginsAt: string;
  endsAt: string;
  receivedAt: string;
}

export interface DmarcSummary {
  reportAddress: string;
  messageCount: number;
  passed: number;
  refused: number;
  sources: DmarcSource[];
  reports: DmarcReport[];
}

export interface DmarcRow {
  source: string;
  messageCount: number;
  disposition: string;
  dkim: string;
  spf: string;
  headerFrom: string;
}

export interface SendingAddress {
  id: string;
  name: string;
  address: string;
  hostName: string;
  enabled: boolean;
  isOnThisServer: boolean;
  tenants: string[];
  createdAt: string;
}

export interface SendingAddressBody {
  name: string;
  address: string;
  hostName: string;
  enabled: boolean;
}
