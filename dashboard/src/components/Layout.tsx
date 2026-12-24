import { Each, Show, classes, createRef, derived, effect, onShown, state, useLocation } from 'eggmail-ui';
import type { Child } from 'eggmail-ui';
import { Icon } from '../../../web-shared/components/Icon';
import type { IconName } from '../../../web-shared/components/Icon';
import { Menu, MenuItem } from '../../../web-shared/components/Menu';
import { initialsOf, tintOf } from '../../../web-shared/initials';
import { hasScope } from '../lib/scopes';
import { useApp } from '../state/app';
import { getTheme, nextTheme, setTheme } from '../state/theme';
import type { ThemeChoice } from '../state/theme';
import { COMPANY_GROUPS, SERVER_GROUPS, isActive, isServerPage, pageNamed } from './navigation';
import type { NavItem } from './navigation';

const ROLES: Record<string, string> = { admin: 'Administrator of the server', tenant: 'Administrator of the company', member: 'Person with a mailbox' };

const THEMES: Record<ThemeChoice, { label: string; icon: IconName }> = {
  system: { label: 'System theme', icon: 'device' },
  light: { label: 'Light theme', icon: 'sun' },
  dark: { label: 'Dark theme', icon: 'moon' },
};

function themeState() {
  const theme = state<ThemeChoice>(getTheme());
  const change = () => {
    theme.update(nextTheme);
    setTheme(theme());
  };
  return { theme, change };
}

export function ThemeToggle() {
  const { theme, change } = themeState();
  return (
    <button
      type="button"
      class="icon-btn theme-btn"
      onClick={change}
      title={() => THEMES[theme()].label}
      aria-label={() => `Color theme: ${THEMES[theme()].label}. Activate to change.`}
    >
      <Icon name={() => THEMES[theme()].icon} />
    </button>
  );
}

function ThemeItem() {
  const { theme, change } = themeState();
  return (
    <button type="button" class="nav-item" onClick={change}>
      <Icon name={() => THEMES[theme()].icon} />
      <span class="nav-text">{() => THEMES[theme()].label}</span>
    </button>
  );
}

function TenantPicker() {
  const { tenants, tenantId, setTenantId } = useApp();
  return (
    <label class="tenant-picker">
      <Icon name="building" />
      <select class="select" value={() => tenantId() ?? ''} onChange={(e) => setTenantId(e.currentTarget.value)} aria-label="Acting on tenant">
        <Each of={tenants} by={(tenant) => tenant.id}>
          {(tenant) => <option value={tenant().id}>{() => tenant().name}</option>}
        </Each>
      </select>
    </label>
  );
}

function AccountMenu() {
  const { me, logout } = useApp();
  const { route } = useLocation();
  const user = () => me()?.user ?? '';
  return (
    <Menu
      label="Your account"
      align="end"
      trigger={(props) => (
        <button type="button" class="account-btn" aria-label={() => `Account of ${user()}`} {...props}>
          <span class={() => `avatar av-${tintOf(user())}`} aria-hidden="true">
            {() => initialsOf({ address: user() })}
          </span>
        </button>
      )}
    >
      {(close) => (
        <>
          <p class="menu-head">
            <strong data-testid="signed-in-as">{user}</strong>
            <span>{() => ROLES[me()?.role ?? ''] ?? me()?.role}</span>
          </p>
          <MenuItem
            icon="user"
            label="Account"
            onChoose={() => {
              close();
              route('/account');
            }}
          />
          <MenuItem icon="sign-out" label="Sign out" onChoose={() => void logout()} />
        </>
      )}
    </Menu>
  );
}

function Navigation({ onLeave }: { onLeave: () => void }) {
  const { me, capabilities, isAdmin } = useApp();
  const { path } = useLocation();
  const isOnServer = derived(() => isAdmin() && isServerPage(path()));
  const mayOpen = (item: NavItem) =>
    (!item.inbound || capabilities()?.inbound?.enabled === true) &&
    (!item.gateway || capabilities()?.linkedServers === true) &&
    (!item.scope || hasScope(me(), item.scope));
  const groups = derived(() =>
    (isOnServer() ? SERVER_GROUPS : COMPANY_GROUPS)
      .map(({ title, items }) => ({ title, items: items.filter(mayOpen) }))
      .filter(({ items }) => items.length),
  );
  const pageOf = (item: NavItem) => (
    <a class="nav-item" href={item.href} aria-current={() => (isActive(path(), item.href) ? 'page' : undefined)} onClick={onLeave}>
      <Icon name={item.icon} />
      <span class="nav-text">{item.label}</span>
    </a>
  );
  return (
    <nav id="site-nav" class="rail" aria-label="Main">
      <Show when={isAdmin}>
        {() => (
          <div class="app-switch is-inline">
            <a class="app-switch-item" href="/" aria-current={() => (isOnServer() ? undefined : 'page')}>
              <Icon name="building" /> Company
            </a>
            <a class="app-switch-item" href="/admin/status" aria-current={() => (isOnServer() ? 'page' : undefined)}>
              <Icon name="server" /> Server
            </a>
          </div>
        )}
      </Show>
      {() =>
        groups().map(({ title, items }) => (
          <div class="nav-group">
            {title && <h2 class="rail-label">{title}</h2>}
            {items.map(pageOf)}
          </div>
        ))
      }
      <div class="rail-tools">
        <Show when={() => me()?.role === 'tenant'}>
          {() => (
            <a class="nav-item" href="/mail/">
              <Icon name="mail" />
              <span class="nav-text">Your mail</span>
            </a>
          )}
        </Show>
        <ThemeItem />
      </div>
      <p class="rail-foot" data-testid="version">
        {() => capabilities() && `EggMail ${capabilities()?.version}`}
      </p>
    </nav>
  );
}

export function Layout({ children }: { children: Child }) {
  const { me, isAdmin, tenants } = useApp();
  const { path } = useLocation();
  const isDrawerOpen = state(false);
  const main = createRef<HTMLElement>();
  const focusMain = () => main.current?.focus();

  let shownPath = path();
  effect(() => {
    if (path() === shownPath) return;
    shownPath = path();
    isDrawerOpen.set(false);
    main.current?.scrollTo?.(0, 0);
    onShown(focusMain);
  });

  const isFree = derived(() => me()?.mustChangePassword !== true && me()?.mustSetUpSecondFactor !== true);
  const picksTenant = derived(() => isAdmin() && tenants().length > 0 && !isServerPage(path()));
  const isOfCompany = derived(() => me()?.role === 'tenant');
  const hasMail = derived(() => isOfCompany() && isFree());
  return (
    <div
      class={classes('app', 'app-admin', () => isDrawerOpen() && 'is-drawer-open')}
      onKeyDown={(e) => e.key === 'Escape' && isDrawerOpen.set(false)}
    >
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
              class="icon-btn menu-btn"
              aria-label="Menu"
              aria-expanded={isDrawerOpen}
              aria-controls="site-nav"
              onClick={() => isDrawerOpen.update((wasOpen) => !wasOpen)}
            >
              <Icon name="menu" />
            </button>
          )}
        </Show>
        <a class="brand" href="/">
          <span class="brand-mark" aria-hidden="true">
            <Icon name="mail" />
          </span>
          EggMail <span class="tag tag-accent">Admin</span>
        </a>
        <p class="topbar-title" aria-hidden="true">
          <strong>{() => pageNamed(path())}</strong>
          <span>{() => me()?.tenantName ?? me()?.user}</span>
        </p>
        <Show when={isOfCompany}>
          {() => (
            <span class="topbar-context">
              <Icon name="building" /> {() => me()?.tenantName}
            </span>
          )}
        </Show>
        <Show when={picksTenant}>{() => <TenantPicker />}</Show>
        <div class="topbar-end">
          <Show when={hasMail}>
            {() => (
              <a class="btn" href="/mail/">
                <Icon name="mail" /> Your mail
              </a>
            )}
          </Show>
          <ThemeToggle />
          <AccountMenu />
        </div>
      </header>
      <Show when={isFree}>{() => <Navigation onLeave={() => isDrawerOpen.set(false)} />}</Show>
      <div class={classes('scrim', () => isDrawerOpen() && 'is-open')} onClick={() => isDrawerOpen.set(false)} />
      <main id="main" ref={main} tabIndex={-1} class="main">
        <div class="page">{children}</div>
      </main>
    </div>
  );
}
