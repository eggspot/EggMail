import type { Agent, Grant, Permission } from '../api/types';
import type { Texts } from '../i18n';

export const MOST_A_DAY = 1000;

export interface GrantableMailbox {
  id: string;
  address: string;
  displayName: string;
  permission: Permission;
}

export function newGrant(name: string, mailboxes: GrantableMailbox[]): Grant {
  const own = mailboxes.find((mailbox) => mailbox.permission === 'manage') ?? mailboxes[0];
  return {
    name,
    mailboxIds: own ? [own.id] : [],
    canDraft: true,
    canOrganize: false,
    sending: 'with_approval',
    recipients: 'known_contacts',
    allowedRecipients: [],
    dailySendLimit: 20,
  };
}

export function grantOf(agent: Agent): Grant {
  const { name, mailboxIds, canDraft, canOrganize, sending, recipients, allowedRecipients, dailySendLimit } = agent;
  return { name, mailboxIds, canDraft, canOrganize, sending, recipients, allowedRecipients, dailySendLimit };
}

export function listedRecipients(typed: string): string[] {
  return [...new Set(typed.split(/[\s,;]+/).filter(Boolean))];
}

export function grantProblem(grant: Grant, { ai }: Texts): string | null {
  if (!grant.name.trim()) return ai.grant.needsName;
  if (!grant.mailboxIds.length) return ai.grant.needsMailbox;
  if (grant.sending !== 'never' && grant.recipients === 'list' && !grant.allowedRecipients.length) return ai.grant.needsList;
  return null;
}
