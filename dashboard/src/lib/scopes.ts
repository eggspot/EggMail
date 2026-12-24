import type { Me } from '../api/types';

export const SCOPE_HELP: Record<string, string> = {
  tenants: 'create, change and suspend tenants',
  users: 'manage the people of tenants, never administrators',
  usage: 'read how much storage each tenant uses',
  send: 'send mail',
  read: 'read messages and statistics',
  domains: 'manage domains',
  webhooks: 'manage webhooks',
  suppressions: 'manage suppressions',
  keys: 'manage API keys and SMTP credentials',
  'inbound:read': 'read received mail, its settings and routes',
  'inbound:write': 'change inbound settings and routes, delete and retry received mail',
  mailboxes: 'create, change and delete mailboxes and choose who uses them',
  people: 'manage people, groups and sign-in, also for the directory of the company (SCIM)',
  protection: 'manage mail rules, senders and quarantine',
  compliance: 'read the audit log, hold mail and search in it',
};

export function hasScope(me: Me | null, scope: string): boolean {
  if (!me || me.role === 'member') return false;
  return !me.scopes || me.scopes.includes(scope);
}
