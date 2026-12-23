import { ErrorBoundary as IsoErrorBoundary, LocationProvider, Route, Router, lazy, useLocation } from 'preact-iso';
import type { ComponentChildren, ComponentType } from 'preact';
import { ErrorBoundary } from './components/ErrorBoundary';
import { Layout } from './components/Layout';
import { WarningBanner } from './components/WarningBanner';
import { EmptyState, Loading, Button } from './components/ui';
import { AppProvider, useApp } from './state/app';
import { friendlyMessage } from './api/errorMessages';
import Login from './pages/Login';

const Overview = lazy(() => import('./pages/Overview'));
const Messages = lazy(() => import('./pages/Messages'));
const MessageDetail = lazy(() => import('./pages/MessageDetail'));
const Send = lazy(() => import('./pages/Send'));
const Domains = lazy(() => import('./pages/Domains'));
const DomainDetail = lazy(() => import('./pages/DomainDetail'));
const InboundMessages = lazy(() => import('./pages/InboundMessages'));
const InboundMessageDetail = lazy(() => import('./pages/InboundMessageDetail'));
const DomainInbound = lazy(() => import('./pages/DomainInbound'));
const Mailboxes = lazy(() => import('./pages/Mailboxes'));
const MailboxDetail = lazy(() => import('./pages/MailboxDetail'));
const Usage = lazy(() => import('./pages/Usage'));
const Webhooks = lazy(() => import('./pages/Webhooks'));
const Suppressions = lazy(() => import('./pages/Suppressions'));
const Credentials = lazy(() => import('./pages/Credentials'));
const Statistics = lazy(() => import('./pages/Statistics'));
const Settings = lazy(() => import('./pages/Settings'));
const Account = lazy(() => import('./pages/Account'));
const Tenants = lazy(() => import('./pages/admin/Tenants'));
const Users = lazy(() => import('./pages/admin/Users'));
const AdminKeys = lazy(() => import('./pages/admin/AdminKeys'));
const UsageByTenant = lazy(() => import('./pages/admin/UsageByTenant'));
const LinkedServers = lazy(() => import('./pages/admin/LinkedServers'));
const Status = lazy(() => import('./pages/admin/Status'));
const Certificates = lazy(() => import('./pages/admin/Certificates'));
const StorageSwitch = lazy(() => import('./pages/admin/StorageSwitch'));
const RelayRoutes = lazy(() => import('./pages/admin/RelayRoutes'));
const TlsPolicies = lazy(() => import('./pages/admin/TlsPolicies'));

const PAGES_OF_THE_DASHBOARD = /^\/(?!(?:mail|api)(?:[/?]|$))/;

function NotFound() {
  return (
    <EmptyState title="Page not found" action={<a href="/">Go to the overview</a>}>
      <p>There is no page at this address.</p>
    </EmptyState>
  );
}

function AdminOnly({ children }: { children: ComponentChildren }) {
  const { isAdmin } = useApp();
  if (!isAdmin) {
    return (
      <EmptyState title="Administrators only">
        <p>This page is only available to administrator accounts.</p>
      </EmptyState>
    );
  }
  return <>{children}</>;
}

const adminRoute = (C: ComponentType<any>) => (props: Record<string, unknown>) => (
  <AdminOnly>
    <C {...props} />
  </AdminOnly>
);
function NeedsTenant({ children }: { children: ComponentChildren }) {
  const { isAdmin, tenantId, tenants } = useApp();
  if (isAdmin && !tenantId) {
    return (
      <EmptyState title={tenants.length === 0 ? 'Create a tenant first' : 'Choose a tenant'}>
        <p>
          {tenants.length === 0
            ? 'Nothing here is set up yet: every domain, key and message belongs to a tenant.'
            : 'Pick a tenant in the header to see its data.'}{' '}
          <a href="/admin/tenants">Open the tenants page</a>.
        </p>
      </EmptyState>
    );
  }
  return <>{children}</>;
}

const tenantRoute = (C: ComponentType<any>) => (props: Record<string, unknown>) => (
  <NeedsTenant>
    <C {...props} />
  </NeedsTenant>
);
const OverviewPage = tenantRoute(Overview);
const MessagesPage = tenantRoute(Messages);
const MessageDetailPage = tenantRoute(MessageDetail);
const SendPage = tenantRoute(Send);
const DomainsPage = tenantRoute(Domains);
const DomainDetailPage = tenantRoute(DomainDetail);
const InboundMessagesPage = tenantRoute(InboundMessages);
const InboundMessageDetailPage = tenantRoute(InboundMessageDetail);
const DomainInboundPage = tenantRoute(DomainInbound);
const MailboxesPage = tenantRoute(Mailboxes);
const MailboxDetailPage = tenantRoute(MailboxDetail);
const UsagePage = tenantRoute(Usage);
const WebhooksPage = tenantRoute(Webhooks);
const SuppressionsPage = tenantRoute(Suppressions);
const CredentialsPage = tenantRoute(Credentials);
const StatisticsPage = tenantRoute(Statistics);
const SettingsPage = tenantRoute(Settings);
const TenantsPage = adminRoute(Tenants);
const UsersPage = adminRoute(Users);
const AdminKeysPage = adminRoute(AdminKeys);
const UsageByTenantPage = adminRoute(UsageByTenant);
const LinkedServersPage = adminRoute(LinkedServers);
const StatusPage = adminRoute(Status);
const CertificatesPage = adminRoute(Certificates);
const StoragePage = adminRoute(StorageSwitch);
const RelayRoutesPage = adminRoute(RelayRoutes);
const TlsPoliciesPage = adminRoute(TlsPolicies);

function Routes() {
  const { path } = useLocation();
  const { tenantId, me } = useApp();
  if (me?.mustChangePassword) {
    return (
      <ErrorBoundary resetKey="password">
        <IsoErrorBoundary>
          <Account />
        </IsoErrorBoundary>
      </ErrorBoundary>
    );
  }
  return (
    <ErrorBoundary resetKey={path}>
      <IsoErrorBoundary>
          <Router key={tenantId ?? 'none'}>
            <Route path="/" component={OverviewPage} />
            <Route path="/messages" component={MessagesPage} />
            <Route path="/messages/:id" component={MessageDetailPage} />
            <Route path="/send" component={SendPage} />
            <Route path="/domains" component={DomainsPage} />
            <Route path="/domains/:id" component={DomainDetailPage} />
            <Route path="/domains/:id/inbound" component={DomainInboundPage} />
            <Route path="/inbound" component={InboundMessagesPage} />
            <Route path="/inbound/messages/:id" component={InboundMessageDetailPage} />
            <Route path="/mailboxes" component={MailboxesPage} />
            <Route path="/mailboxes/:id" component={MailboxDetailPage} />
            <Route path="/usage" component={UsagePage} />
            <Route path="/webhooks" component={WebhooksPage} />
            <Route path="/suppressions" component={SuppressionsPage} />
            <Route path="/credentials" component={CredentialsPage} />
            <Route path="/statistics" component={StatisticsPage} />
            <Route path="/settings" component={SettingsPage} />
            <Route path="/account" component={Account} />
            <Route path="/admin/tenants" component={TenantsPage} />
            <Route path="/admin/users" component={UsersPage} />
            <Route path="/admin/api-keys" component={AdminKeysPage} />
            <Route path="/admin/usage" component={UsageByTenantPage} />
            <Route path="/admin/linked-servers" component={LinkedServersPage} />
            <Route path="/admin/status" component={StatusPage} />
            <Route path="/admin/certificates" component={CertificatesPage} />
            <Route path="/admin/storage" component={StoragePage} />
            <Route path="/admin/relay-routes" component={RelayRoutesPage} />
            <Route path="/admin/tls-policies" component={TlsPoliciesPage} />
            <Route default component={NotFound} />
          </Router>
      </IsoErrorBoundary>
    </ErrorBoundary>
  );
}

export function OfflineScreen() {
  const { offlineError, retry } = useApp();
  return (
    <div class="login-wrap">
      <WarningBanner />
      <main class="login card" id="main">
        <h1>Server not available</h1>
        <p role="alert">{offlineError ? friendlyMessage(offlineError) : 'The server is not reachable.'}</p>
        <p class="muted">
          {offlineError?.code === 'not_ready'
            ? 'The server answered 503 not_ready: the storage backend is down or still starting. Mail already accepted is not lost.'
            : 'The dashboard keeps no data offline.'}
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
        <p class="muted">You are signed in as {me?.user}. This page is for the people who manage domains and mailboxes.</p>
        <a class="btn btn-primary" href="/mail/">
          Open your mail
        </a>
        <Button onClick={() => void logout()}>Sign out</Button>
      </main>
    </div>
  );
}

export function Shell() {
  const { status, me } = useApp();
  if (status === 'loading') {
    return (
      <div class="login-wrap">
        <Loading label="Connecting to the server" />
      </div>
    );
  }
  if (status === 'offline') return <OfflineScreen />;
  if (status === 'anonymous') return <Login />;
  if (me?.role === 'member') return <MailOnly />;
  return (
    <Layout>
      <Routes />
    </Layout>
  );
}

export function App() {
  return (
    <ErrorBoundary>
      <LocationProvider scope={PAGES_OF_THE_DASHBOARD}>
        <AppProvider>
          <Shell />
        </AppProvider>
      </LocationProvider>
    </ErrorBoundary>
  );
}
