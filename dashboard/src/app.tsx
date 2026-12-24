import { derived, lazy, provideLocation, useLocation } from 'eggmail-ui';
import type { Child, Component } from 'eggmail-ui';
import { ErrorBoundary } from './components/ErrorBoundary';
import { Layout } from './components/Layout';
import { ServerWarnings } from './components/ServerWarnings';
import { EmptyState, ErrorNotice, Loading, Button } from './components/ui';
import { AppContext, createAppState, useApp } from './state/app';
import { friendlyMessage } from './api/errorMessages';
import Login from './pages/Login';

interface PageProps {
  id: string;
}

type PageModule = { default: Component<PageProps> | (() => Child) };

interface Route {
  path: string;
  needs: 'tenant' | 'admin' | 'everybody';
  page: Component<PageProps>;
}

const page = (load: () => Promise<PageModule>) =>
  lazy<PageProps>(
    load,
    () => <Loading />,
    (error) => <ErrorNotice error={error} title="This page could not be loaded" onRetry={() => location.reload()} />,
  );

const ROUTES: Route[] = [
  { path: '/', needs: 'tenant', page: page(() => import('./pages/Overview')) },
  { path: '/messages', needs: 'tenant', page: page(() => import('./pages/Messages')) },
  { path: '/messages/:id', needs: 'tenant', page: page(() => import('./pages/MessageDetail')) },
  { path: '/send', needs: 'tenant', page: page(() => import('./pages/Send')) },
  { path: '/domains', needs: 'tenant', page: page(() => import('./pages/Domains')) },
  { path: '/domains/:id', needs: 'tenant', page: page(() => import('./pages/DomainDetail')) },
  { path: '/domains/:id/inbound', needs: 'tenant', page: page(() => import('./pages/DomainInbound')) },
  { path: '/inbound', needs: 'tenant', page: page(() => import('./pages/InboundMessages')) },
  { path: '/inbound/messages/:id', needs: 'tenant', page: page(() => import('./pages/InboundMessageDetail')) },
  { path: '/mailboxes', needs: 'tenant', page: page(() => import('./pages/Mailboxes')) },
  { path: '/mailboxes/:id', needs: 'tenant', page: page(() => import('./pages/MailboxDetail')) },
  { path: '/people', needs: 'tenant', page: page(() => import('./pages/company/People')) },
  { path: '/groups', needs: 'tenant', page: page(() => import('./pages/company/Groups')) },
  { path: '/mail-rules', needs: 'tenant', page: page(() => import('./pages/company/MailRules')) },
  { path: '/protection', needs: 'tenant', page: page(() => import('./pages/company/Protection')) },
  { path: '/quarantine', needs: 'tenant', page: page(() => import('./pages/company/Quarantine')) },
  { path: '/sign-in', needs: 'tenant', page: page(() => import('./pages/company/SignIn')) },
  { path: '/audit', needs: 'tenant', page: page(() => import('./pages/company/AuditLog')) },
  { path: '/compliance', needs: 'tenant', page: page(() => import('./pages/company/Compliance')) },
  { path: '/domains/:id/dmarc', needs: 'tenant', page: page(() => import('./pages/company/DmarcReports')) },
  { path: '/usage', needs: 'tenant', page: page(() => import('./pages/Usage')) },
  { path: '/webhooks', needs: 'tenant', page: page(() => import('./pages/Webhooks')) },
  { path: '/suppressions', needs: 'tenant', page: page(() => import('./pages/Suppressions')) },
  { path: '/credentials', needs: 'tenant', page: page(() => import('./pages/Credentials')) },
  { path: '/statistics', needs: 'tenant', page: page(() => import('./pages/Statistics')) },
  { path: '/settings', needs: 'tenant', page: page(() => import('./pages/Settings')) },
  { path: '/account', needs: 'everybody', page: page(() => import('./pages/Account')) },
  { path: '/admin/tenants', needs: 'admin', page: page(() => import('./pages/admin/Tenants')) },
  { path: '/admin/users', needs: 'admin', page: page(() => import('./pages/admin/Users')) },
  { path: '/admin/audit', needs: 'admin', page: page(() => import('./pages/admin/PlatformAudit')) },
  { path: '/admin/sending-addresses', needs: 'admin', page: page(() => import('./pages/admin/SendingAddresses')) },
  { path: '/admin/api-keys', needs: 'admin', page: page(() => import('./pages/admin/AdminKeys')) },
  { path: '/admin/usage', needs: 'admin', page: page(() => import('./pages/admin/UsageByTenant')) },
  { path: '/admin/linked-servers', needs: 'admin', page: page(() => import('./pages/admin/LinkedServers')) },
  { path: '/admin/status', needs: 'admin', page: page(() => import('./pages/admin/Status')) },
  { path: '/admin/certificates', needs: 'admin', page: page(() => import('./pages/admin/Certificates')) },
  { path: '/admin/storage', needs: 'admin', page: page(() => import('./pages/admin/StorageSwitch')) },
  { path: '/admin/relay-routes', needs: 'admin', page: page(() => import('./pages/admin/RelayRoutes')) },
  { path: '/admin/tls-policies', needs: 'admin', page: page(() => import('./pages/admin/TlsPolicies')) },
];

const Account = ROUTES.find(({ path }) => path === '/account')?.page ?? NotFound;
const PAGES_OF_OTHERS = /^\/(?:mail|api)(?:\/|$)/;

function placeOf(path: string): { route: Route; id: string } | null {
  const parts = path.split('/').filter(Boolean);
  for (const route of ROUTES) {
    const wanted = route.path.split('/').filter(Boolean);
    const isMatch = wanted.length === parts.length && wanted.every((part, index) => part === ':id' || part === parts[index]);
    if (isMatch) return { route, id: decodeURIComponent(parts[wanted.indexOf(':id')] ?? '') };
  }
  return null;
}

function NotFound() {
  return (
    <EmptyState title="Page not found" action={<a href="/">Go to the overview</a>}>
      <p>There is no page at this address.</p>
    </EmptyState>
  );
}

function AdministratorsOnly() {
  return (
    <EmptyState title="Administrators only">
      <p>This page is only available to administrator accounts.</p>
    </EmptyState>
  );
}

function TenantNeeded({ hasTenants }: { hasTenants: boolean }) {
  return (
    <>
      <ServerWarnings />
      <EmptyState icon="building" title={hasTenants ? 'Choose a tenant' : 'Create a tenant first'}>
        <p>
          {hasTenants
            ? 'Pick a tenant in the header to see its data.'
            : 'Nothing here is set up yet: every domain, key and message belongs to a tenant.'}{' '}
          <a href="/admin/tenants">Open the tenants page</a>.
        </p>
      </EmptyState>
    </>
  );
}

function Pages(): Child {
  const { path } = useLocation();
  const { tenantId, tenants, isAdmin, me } = useApp();
  const mustFinishAccount = derived(() => me()?.mustChangePassword === true || me()?.mustSetUpSecondFactor === true);
  const refusal = derived(() => {
    const needs = placeOf(path())?.route.needs;
    if (needs === 'admin' && !isAdmin()) return 'admin';
    if (needs === 'tenant' && isAdmin() && !tenantId()) return tenants().length ? 'choose' : 'create';
    return null;
  });
  return () => {
    if (mustFinishAccount()) return <Account id="" />;
    const place = placeOf(path());
    tenantId();
    if (!place) return <NotFound />;
    if (refusal() === 'admin') return <AdministratorsOnly />;
    if (refusal()) return <TenantNeeded hasTenants={refusal() === 'choose'} />;
    const { page: Page } = place.route;
    return <Page id={place.id} />;
  };
}

export function OfflineScreen() {
  const { offlineError, retry } = useApp();
  const message = () => {
    const error = offlineError();
    return error ? friendlyMessage(error) : 'The server is not reachable.';
  };
  return (
    <div class="login-wrap">
      <main class="login card" id="main">
        <h1>Server not available</h1>
        <p role="alert">{message}</p>
        <p class="muted">
          {() =>
            offlineError()?.code === 'not_ready'
              ? 'The server answered 503 not_ready: the storage backend is down or still starting. Mail already accepted is not lost.'
              : 'The dashboard keeps no data offline.'
          }
        </p>
        <Button variant="primary" onClick={retry}>
          Try again
        </Button>
      </main>
    </div>
  );
}

function MailOnly() {
  const { me, logout } = useApp();
  return (
    <div class="login-wrap">
      <main class="login card" id="main">
        <h1>Your mail is one page further</h1>
        <p class="muted">You are signed in as {() => me()?.user}. This page is for the people who manage domains and mailboxes.</p>
        <a class="btn btn-primary" href="/mail/">
          Open your mail
        </a>
        <Button onClick={() => void logout()}>Sign out</Button>
      </main>
    </div>
  );
}

export function Shell(): Child {
  const { status, me } = useApp();
  const shown = derived(() => (status() === 'authenticated' && me()?.role === 'member' ? 'mail' : status()));
  return () => {
    switch (shown()) {
      case 'loading':
        return (
          <div class="login-wrap">
            <Loading label="Connecting to the server" />
          </div>
        );
      case 'offline':
        return <OfflineScreen />;
      case 'anonymous':
        return <Login />;
      case 'mail':
        return <MailOnly />;
      case 'authenticated':
        return <Layout>{() => <ErrorBoundary>{() => <Pages />}</ErrorBoundary>}</Layout>;
    }
  };
}

export function App() {
  provideLocation((path) => !PAGES_OF_OTHERS.test(path));
  AppContext.provide(createAppState());
  return <ErrorBoundary>{() => <Shell />}</ErrorBoundary>;
}
