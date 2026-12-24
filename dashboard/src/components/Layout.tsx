import { Each, Show, classes, createRef, derived, effect, onShown, state, useLocation } from 'eggmail-ui';
import type { Child } from 'eggmail-ui';
import { getTheme, nextTheme, setTheme } from '../state/theme';
import type { ThemeChoice } from '../state/theme';
import { hasScope } from '../lib/scopes';
import { useApp } from '../state/app';
import { WarningBanner } from './WarningBanner';

interface NavItem {
  href: string;
  label: string;
  admin?: boolean;
  inbound?: boolean;
  gateway?: boolean;
  scope?: string;
}

export const NAV_ITEMS: NavItem[] = [
  { href: '/', label: 'Overview' },
  { href: '/messages', label: 'Messages', scope: 'read' },
  { href: '/inbound', label: 'Inbound mail', inbound: true, scope: 'inbound:read' },
  { href: '/send', label: 'Send test', scope: 'send' },
  { href: '/domains', label: 'Domains', scope: 'domains' },
  { href: '/people', label: 'People', scope: 'people' },
  { href: '/mailboxes', label: 'Mailboxes', scope: 'mailboxes' },
  { href: '/groups', label: 'Groups', scope: 'people' },
  { href: '/mail-rules', label: 'Mail rules', scope: 'protection' },
  { href: '/protection', label: 'Protection', scope: 'protection' },
  { href: '/quarantine', label: 'Quarantine', scope: 'protection' },
  { href: '/sign-in', label: 'Sign-in', scope: 'people' },
  { href: '/compliance', label: 'Retention and holds', scope: 'compliance' },
  { href: '/audit', label: 'Audit log', scope: 'compliance' },
  { href: '/webhooks', label: 'Webhooks', scope: 'webhooks' },
  { href: '/suppressions', label: 'Suppressions', scope: 'suppressions' },
  { href: '/credentials', label: 'API keys and SMTP', scope: 'keys' },
  { href: '/statistics', label: 'Statistics', scope: 'read' },
  { href: '/usage', label: 'Storage use' },
  { href: '/settings', label: 'Settings' },
  { href: '/account', label: 'Account' },
  { href: '/admin/tenants', label: 'Tenants', admin: true },
  { href: '/admin/users', label: 'Users', admin: true },
  { href: '/admin/audit', label: 'Audit log of the server', admin: true },
  { href: '/admin/sending-addresses', label: 'Sending addresses', admin: true },
  { href: '/admin/api-keys', label: 'Admin keys', admin: true },
  { href: '/admin/usage', label: 'Storage by tenant', admin: true },
  { href: '/admin/status', label: 'Server status', admin: true },
  { href: '/admin/certificates', label: 'Certificates', admin: true },
  { href: '/admin/relay-routes', label: 'Relay routes', admin: true },
  { href: '/admin/tls-policies', label: 'TLS policies', admin: true },
  { href: '/admin/linked-servers', label: 'Linked servers', admin: true, gateway: true },
  { href: '/admin/storage', label: 'Storage switch', admin: true },
];

function isActive(path: string, href: string) {
  return href === '/' ? path === '/' : path === href || path.startsWith(`${href}/`);
}

const THEME_LABEL: Record<ThemeChoice, string> = { system: 'System theme', light: 'Light theme', dark: 'Dark theme' };

export function ThemeToggle() {
  const theme = state<ThemeChoice>(getTheme());
  const change = () => {
    theme.update(nextTheme);
    setTheme(theme());
  };
  return (
    <button
      type="button"
      class="btn btn-small"
      onClick={change}
      aria-label={() => `Color theme: ${THEME_LABEL[theme()]}. Activate to change.`}
    >
      {() => THEME_LABEL[theme()]}
    </button>
  );
}

function TenantPicker() {
  const { tenants, tenantId, setTenantId } = useApp();
  return (
    <label class="tenant-picker">
      <span class="sr-only">Acting on tenant</span>
      <select value={() => tenantId() ?? ''} onChange={(e) => setTenantId(e.currentTarget.value)} aria-label="Acting on tenant">
        <Each of={tenants} by={(tenant) => tenant.id}>
          {(tenant) => <option value={tenant().id}>{() => tenant().name}</option>}
        </Each>
      </select>
    </label>
  );
}

export function Layout({ children }: { children: Child }) {
  const { me, capabilities, isAdmin, tenants, logout } = useApp();
  const { path } = useLocation();
  const navOpen = state(false);
  const main = createRef<HTMLElement>();
  const focusMain = () => main.current?.focus();

  let shownPath = path();
  effect(() => {
    if (path() === shownPath) return;
    shownPath = path();
    navOpen.set(false);
    onShown(focusMain);
  });

  const isFree = derived(() => me()?.mustChangePassword !== true && me()?.mustSetUpSecondFactor !== true);
  const picksTenant = derived(() => isAdmin() && tenants().length > 0);
  const hasMail = derived(() => me()?.role === 'tenant' && isFree());
  const items = derived(() => {
    const has = { inbound: capabilities()?.inbound?.enabled === true, gateway: capabilities()?.linkedServers === true };
    return NAV_ITEMS.filter(
      (item) =>
        (!item.admin || isAdmin()) &&
        (!item.inbound || has.inbound) &&
        (!item.gateway || has.gateway) &&
        (!item.scope || hasScope(me(), item.scope)),
    );
  });

  return (
    <div class="shell">
      <a
        class="skip-link"
        href="#main"
        onClick={(e) => {
          e.preventDefault();
          focusMain();
        }}
      >
        Skip to content
      </a>
      <header class="topbar">
        <Show when={isFree}>
          {() => (
            <button
              type="button"
              class="btn btn-small nav-toggle"
              aria-expanded={navOpen}
              aria-controls="site-nav"
              onClick={() => navOpen.update((wasOpen) => !wasOpen)}
            >
              Menu
            </button>
          )}
        </Show>
        <a class="brand" href="/">
          <span class="brand-egg" aria-hidden="true" /> EggMail
        </a>
        <div class="topbar-info muted small" data-testid="backend-info">
          <Show when={capabilities}>
            {(known) => <span>{() => `v${known().version} · storage: ${known().backend} · history: ${known().history.mode}`}</span>}
          </Show>
        </div>
        <div class="topbar-actions">
          <Show when={picksTenant}>{() => <TenantPicker />}</Show>
          <ThemeToggle />
          <Show when={hasMail}>
            {() => (
              <a class="btn btn-small" href="/mail/">
                Your mail
              </a>
            )}
          </Show>
          <span class="user small">
            {() => me()?.user} <span class="muted">{() => `(${me()?.role})`}</span>
          </span>
          <button type="button" class="btn btn-small" onClick={() => void logout()}>
            Sign out
          </button>
        </div>
      </header>
      <WarningBanner />
      <div class="body">
        <Show when={isFree}>
          {() => (
            <nav id="site-nav" class={classes('sidenav', () => navOpen() && 'open')} aria-label="Main">
              <ul>
                <Each of={items} by={(item) => item.href}>
                  {(item) => (
                    <li>
                      <a href={item().href} aria-current={() => (isActive(path(), item().href) ? 'page' : undefined)}>
                        {item().label}
                      </a>
                    </li>
                  )}
                </Each>
              </ul>
            </nav>
          )}
        </Show>
        <main id="main" ref={main} tabIndex={-1} class="main">
          {children}
        </main>
      </div>
    </div>
  );
}
