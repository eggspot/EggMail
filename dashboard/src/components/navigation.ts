import type { IconName } from '../../../web-shared/components/Icon';

export interface NavItem {
  href: string;
  label: string;
  icon: IconName;
  inbound?: boolean;
  gateway?: boolean;
  scope?: string;
}

export interface NavGroup {
  title: string | null;
  items: NavItem[];
}

export const COMPANY_GROUPS: NavGroup[] = [
  { title: null, items: [{ href: '/', label: 'Overview', icon: 'home' }] },
  {
    title: 'People and mail',
    items: [
      { href: '/people', label: 'People', icon: 'users', scope: 'people' },
      { href: '/groups', label: 'Groups', icon: 'group', scope: 'people' },
      { href: '/mailboxes', label: 'Mailboxes', icon: 'mailbox', scope: 'mailboxes' },
      { href: '/domains', label: 'Domains', icon: 'globe', scope: 'domains' },
      { href: '/sign-in', label: 'Sign-in', icon: 'sign-in', scope: 'people' },
    ],
  },
  {
    title: 'Security',
    items: [
      { href: '/protection', label: 'Protection', icon: 'shield', scope: 'protection' },
      { href: '/mail-rules', label: 'Mail rules', icon: 'filter', scope: 'protection' },
      { href: '/quarantine', label: 'Quarantine', icon: 'spam', scope: 'protection' },
      { href: '/compliance', label: 'Retention and holds', icon: 'hourglass', scope: 'compliance' },
      { href: '/audit', label: 'Audit log', icon: 'log', scope: 'compliance' },
    ],
  },
  {
    title: 'Sending and API',
    items: [
      { href: '/messages', label: 'Messages', icon: 'send', scope: 'read' },
      { href: '/inbound', label: 'Inbound mail', icon: 'inbox', inbound: true, scope: 'inbound:read' },
      { href: '/statistics', label: 'Statistics', icon: 'chart', scope: 'read' },
      { href: '/suppressions', label: 'Suppressions', icon: 'block', scope: 'suppressions' },
      { href: '/send', label: 'Send test', icon: 'flask', scope: 'send' },
      { href: '/credentials', label: 'API keys and SMTP', icon: 'key', scope: 'keys' },
      { href: '/webhooks', label: 'Webhooks', icon: 'plug', scope: 'webhooks' },
    ],
  },
  {
    title: 'Company',
    items: [
      { href: '/usage', label: 'Storage use', icon: 'disk' },
      { href: '/settings', label: 'Settings', icon: 'settings' },
    ],
  },
];

export const SERVER_GROUPS: NavGroup[] = [
  {
    title: 'Server',
    items: [
      { href: '/admin/status', label: 'Server status', icon: 'pulse' },
      { href: '/admin/certificates', label: 'Certificates', icon: 'certificate' },
      { href: '/admin/storage', label: 'Storage switch', icon: 'switch' },
      { href: '/admin/linked-servers', label: 'Linked servers', icon: 'link', gateway: true },
    ],
  },
  {
    title: 'Companies',
    items: [
      { href: '/admin/tenants', label: 'Tenants', icon: 'building' },
      { href: '/admin/users', label: 'Users', icon: 'user' },
      { href: '/admin/usage', label: 'Storage by tenant', icon: 'disk' },
    ],
  },
  {
    title: 'Mail flow',
    items: [
      { href: '/admin/sending-addresses', label: 'Sending addresses', icon: 'mail' },
      { href: '/admin/relay-routes', label: 'Relay routes', icon: 'route' },
      { href: '/admin/tls-policies', label: 'TLS policies', icon: 'lock' },
    ],
  },
  {
    title: 'Access',
    items: [
      { href: '/admin/api-keys', label: 'Admin keys', icon: 'key' },
      { href: '/admin/audit', label: 'Audit log of the server', icon: 'log' },
    ],
  },
];

const ACCOUNT: NavItem = { href: '/account', label: 'Account', icon: 'user' };

export const isServerPage = (path: string) => path.startsWith('/admin/');

export function isActive(path: string, href: string): boolean {
  return href === '/' ? path === '/' : path === href || path.startsWith(`${href}/`);
}

export function pageNamed(path: string): string {
  const items = [...COMPANY_GROUPS, ...SERVER_GROUPS].flatMap((group) => group.items);
  return [...items, ACCOUNT].find(({ href }) => isActive(path, href))?.label ?? 'EggMail';
}
