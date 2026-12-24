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
};
