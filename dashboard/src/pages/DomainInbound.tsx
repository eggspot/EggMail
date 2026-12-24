import { Each, Show, action, derived, loaded, state } from 'eggmail-ui';
import type { Child, Live } from 'eggmail-ui';
import { Icon } from '../../../web-shared/components/Icon';
import { api } from '../api/endpoints';
import { fieldErrors } from '../api/errorMessages';
import type { InboundRoute, InboundRouteProbe, InboundSettings, Webhook } from '../api/types';
import { RecordStatusChip } from '../components/DnsRecordsTable';
import { SelectField } from '../components/SelectField';
import {
  ACTIONS,
  Button,
  Card,
  CheckField,
  Chip,
  Confirmation,
  CodeValue,
  Dialog,
  EmptyState,
  Field,
  Listed,
  Loading,
  Notice,
  PageHeader,
  Problem,
  Table,
  TextField,
  WhenLoaded,
  numeric,
  RowMenu,
} from '../components/ui';
import { pageTitle } from '../lib/hooks';
import {
  ACTION_KINDS,
  DMARC_ACTIONS,
  MATCH_KINDS,
  describeAction,
  describeMatch,
  effectiveText,
  emptyRouteForm,
  routeRequest,
  routeToForm,
  settingsPatch,
  settingsToForm,
  validateRoute,
  validateSettings,
} from '../lib/inbound';
import type { RouteErrors, RouteForm, SettingsErrors, SettingsForm } from '../lib/inbound';
import { useApp } from '../state/app';

interface SettingsCardProps {
  domainId: string;
  settings: Live<InboundSettings>;
  onSaved: (s: InboundSettings) => void;
}

function SettingsCard({ domainId, settings, onSaved }: SettingsCardProps) {
  const form = state<SettingsForm>(settingsToForm(settings()));
  const errors = state<SettingsErrors>({});
  const isSaved = state(false);
  const save = action(async (patch: ReturnType<typeof settingsPatch>) => {
    const s = await api.updateInboundSettings(domainId, patch);
    onSaved(s);
    form.set(settingsToForm(s));
    isSaved.set(true);
  });
  const set = (change: Partial<SettingsForm>) => {
    isSaved.set(false);
    form.update((before) => ({ ...before, ...change }));
  };
  const server = derived(() => fieldErrors(save.error()));
  const patch = derived(() => settingsPatch(settings(), form()));
  const isChanged = derived(() => Object.keys(patch()).length > 0);
  const eff = settings().effective;
  type LimitName = Exclude<{ [K in keyof SettingsForm]: SettingsForm[K] extends string ? K : never }[keyof SettingsForm], 'dmarcAction'>;
  const limit = (name: LimitName, serverName: string) => ({
    value: () => form()[name],
    onInput: (typed: string) => set({ [name]: typed }),
    error: () => errors()[name] ?? server()[serverName],
    autocomplete: 'off',
  });

  const submit = async (e: Event) => {
    e.preventDefault();
    const found = validateSettings(form());
    errors.set(found);
    if (!Object.keys(found).length && isChanged()) await save.run(patch());
  };

  return (
    <Card title="Settings">
      <form class="stack" onSubmit={submit} aria-label="Inbound settings" noValidate>
        <CheckField
          label="Receive mail for this domain"
          hint="The server accepts mail for the addresses your routes handle and refuses everything else. The domain must be verified."
          checked={() => form().enabled}
          onChange={(enabled) => set({ enabled })}
        />
        <SelectField
          label="When a message fails DMARC"
          hint={() => DMARC_ACTIONS.find((each) => each.value === form().dmarcAction)?.help}
          value={() => form().dmarcAction}
          choices={DMARC_ACTIONS}
          onChange={(dmarcAction) => set({ dmarcAction })}
        />
        <div class="form-grid">
          <TextField
            label="Largest message (MiB)"
            {...limit('maxMessageMiB', 'maxMessageBytes')}
            placeholder={effectiveText('bytes', eff.maxMessageBytes).replace(' MiB', '')}
            hint={`Empty: the server value (${effectiveText('bytes', eff.maxMessageBytes)} applies). You can only lower it.`}
            inputMode="decimal"
          />
          <TextField
            label="Messages per minute"
            {...limit('maxMessagesPerMinute', 'maxMessagesPerMinute')}
            placeholder={String(eff.maxMessagesPerMinute)}
            hint={`Empty: the server value (${eff.maxMessagesPerMinute}). For the whole domain.`}
            inputMode="numeric"
          />
          <TextField
            label="Messages per minute from one sender address"
            {...limit('maxMessagesPerMinutePerRemote', 'maxMessagesPerMinutePerRemote')}
            placeholder={String(eff.maxMessagesPerMinutePerRemote)}
            hint={`Empty: the server value (${eff.maxMessagesPerMinutePerRemote}).`}
            inputMode="numeric"
          />
          <TextField
            label="Stored mail limit (MiB)"
            {...limit('maxStoredMiB', 'maxStoredBytes')}
            placeholder={eff.maxStoredBytes === 0 ? '0' : effectiveText('storedBytes', eff.maxStoredBytes).replace(' MiB', '')}
            hint={`Empty: the server value (${effectiveText('storedBytes', eff.maxStoredBytes)}). At the limit senders are told to retry later (452). 0 is unlimited.`}
            inputMode="decimal"
          />
          <TextField
            label="Keep received mail (days)"
            {...limit('retentionDays', 'retentionDays')}
            placeholder={String(eff.retentionDays)}
            hint={`Empty: the server value (${effectiveText('days', eff.retentionDays)}). 0 keeps messages forever.`}
            inputMode="numeric"
          />
        </div>
        {() =>
          form().retentionDays.trim() === '0' && (
            <Notice tone="warn" title="Messages are kept forever">
              Received mail is personal data. Without an end date the stored mail grows until the stored mail limit is reached; make sure that is what you want.
            </Notice>
          )
        }
        {() => settings().warnings?.map((warning) => <Notice tone="warn">{warning.message}</Notice>)}
        <Problem of={save.error} title="The settings were not saved" />
        {() => isSaved() && <Notice tone="ok">Settings saved.</Notice>}
        <div class="row">
          <Button type="submit" variant="primary" busy={save.isBusy} disabled={() => !isChanged()}>
            Save settings
          </Button>
        </div>
      </form>
    </Card>
  );
}

function MxAdvice({ domainName, settings }: { domainName: string; settings: InboundSettings }) {
  const host = settings.mx.host;
  if (!host) {
    return (
      <Notice tone="warn">This server has no fully qualified host name configured (<code>Hostname</code>), so there is no MX record to suggest yet. Ask the operator.</Notice>
    );
  }
  const value = `${settings.mx.priority} ${host}`;
  return (
    <div class="stack">
      <p>
        Publish this record so that other servers deliver the mail of <strong>{domainName}</strong> here:
      </p>
      <Table caption="MX record to publish" columns={['Type', 'Host', 'Value', 'Status']}>
        <tr>
          <td>
            <code>MX</code>
          </td>
          <td>
            <CodeValue text={domainName} what="MX host" testId="mx-host" />
          </td>
          <td>
            <CodeValue text={value} what="MX value" testId="mx-value" />
          </td>
          <td>{settings.mx.status ? <RecordStatusChip status={settings.mx.status} /> : <Chip>Not checked</Chip>}</td>
        </tr>
      </Table>
      <ul class="dns-hints">
        <li>
          Replace the domain's existing MX records, or give this one the lowest preference number to make it the first choice. Other MX records keep receiving mail until you remove them.
        </li>
        <li>
          <code>{host}</code> needs an <code>A</code> or <code>AAAA</code> record, and <strong>port 25 must be reachable from the Internet</strong> (many hosting providers and home networks block it).
        </li>
        <li>
          If you publish MTA-STS or TLS-RPT for this domain, the <code>mx:</code> line of the policy has to name <code>{host}</code> too, or senders that enforce the policy will refuse to deliver. STARTTLS is offered, never required, unless a policy says so.
        </li>
        <li>
          The status is checked with <strong>Check DNS</strong> on the <a href={`/domains/${settings.domainId}`}>domain page</a>.
        </li>
      </ul>
    </div>
  );
}

interface RouteDialogProps {
  domainId: string;
  route: InboundRoute | null;
  endpoints: Live<Webhook[]>;
  onClose: () => void;
  onSaved: (r: InboundRoute) => void;
}

const FORMAT_HELP: Record<RouteForm['webhookFormat'], string> = {
  json: 'A JSON document with the envelope, the verdicts, the text and HTML (cut when large) and the attachments listed by reference.',
  raw_mime: 'The message itself (message/rfc822) with the envelope in headers; limited in size.',
};
const FORMATS = [
  { value: 'json', label: 'JSON' },
  { value: 'raw_mime', label: 'Raw message' },
] as const;
const FORWARD_FIELDS = ['action.forwardTo', ...Array.from({ length: 10 }, (_, i) => `action.forwardTo[${i}]`)];

function RouteDialog({ domainId, route, endpoints, onClose, onSaved }: RouteDialogProps) {
  const form = state<RouteForm>(route ? routeToForm(route) : emptyRouteForm);
  const errors = state<RouteErrors>({});
  const save = action(async () => {
    const body = routeRequest(form());
    onSaved(route ? await api.updateInboundRoute(domainId, route.id, body) : await api.createInboundRoute(domainId, body));
  });
  const set = (change: Partial<RouteForm>) => form.update((before) => ({ ...before, ...change }));
  const server = derived(() => fieldErrors(save.error()));
  const errorOf = (field: keyof RouteErrors, ...names: string[]) => () =>
    errors()[field] ?? names.map((name) => server()[name]).find(Boolean);
  const matchKind = derived(() => form().matchKind);
  const actionKind = derived(() => form().actionKind);
  const matchesOne = derived(() => matchKind() !== 'catch_all');
  const callsWebhook = derived(() => actionKind() === 'webhook');
  const forwards = derived(() => actionKind() === 'forward');

  const submit = async (e: Event) => {
    e.preventDefault();
    const found = validateRoute(form());
    errors.set(found);
    if (!Object.keys(found).length) await save.run();
  };

  return (
    <Dialog title={route ? 'Edit route' : 'Add route'} onClose={onClose} isWide>
      <form class="stack" onSubmit={submit} noValidate aria-label="Route">
        <TextField
          label="Name"
          value={() => form().name}
          onInput={(name) => set({ name })}
          error={errorOf('name', 'name')}
          hint="For you only; optional."
          autocomplete="off"
        />
        <div class="form-grid">
          <SelectField label="Matches" value={matchKind} choices={MATCH_KINDS} onChange={(kind) => set({ matchKind: kind })} />
          {() =>
            matchesOne() && (
              <TextField
                label={matchKind() === 'wildcard' ? 'Pattern (before the @)' : 'Address (before the @)'}
                value={() => form().localPart}
                onInput={(localPart) => set({ localPart })}
                error={errorOf('localPart', 'match.localPart')}
                placeholder={matchKind() === 'wildcard' ? 'billing-*' : 'support'}
                hint="Capitals do not matter."
                autocomplete="off"
                spellcheck={false}
              />
            )
          }
        </div>
        <Show when={matchesOne}>
          {() => (
            <CheckField
              label="Also match name+anything"
              hint="support+billing@ reaches the route for support@, unless a route for support+billing comes first."
              checked={() => form().plusAddressing}
              onChange={(plusAddressing) => set({ plusAddressing })}
            />
          )}
        </Show>
        <TextField
          label="Order"
          value={() => form().order}
          onInput={(order) => set({ order })}
          error={errorOf('order', 'order')}
          hint="The first enabled route that matches wins; the lowest number is checked first. Put a catch-all last."
          inputMode="numeric"
          autocomplete="off"
        />
        <SelectField
          label="Then"
          hint={() => ACTION_KINDS.find((each) => each.value === actionKind())?.help}
          value={actionKind}
          choices={ACTION_KINDS}
          onChange={(kind) => set({ actionKind: kind })}
        />
        <Show when={callsWebhook}>
          {() => (
            <>
              <SelectField
                label="Webhook endpoint"
                error={errorOf('webhookEndpointId', 'action.webhookEndpointId')}
                value={() => form().webhookEndpointId}
                choices={() => [
                  { value: '', label: 'Choose an endpoint' },
                  ...endpoints().map(({ id, url, enabled }) => ({ value: id, label: enabled ? url : `${url} (disabled)` })),
                ]}
                onChange={(webhookEndpointId) => set({ webhookEndpointId })}
              />
              <SelectField
                label="Format"
                hint={() => FORMAT_HELP[form().webhookFormat]}
                value={() => form().webhookFormat}
                choices={FORMATS}
                onChange={(webhookFormat) => set({ webhookFormat })}
              />
            </>
          )}
        </Show>
        <Show when={forwards}>
          {() => (
            <Field
              label="Forward to"
              error={errorOf('forwardTo', ...FORWARD_FIELDS)}
              hint="One to ten addresses, one per line. They cannot be in a domain this server receives for (that would loop)."
            >
              {({ id, describedBy, invalid }) => (
                <textarea
                  id={id}
                  rows={3}
                  aria-describedby={describedBy}
                  aria-invalid={invalid}
                  value={() => form().forwardTo}
                  onInput={(e) => set({ forwardTo: e.currentTarget.value })}
                  spellcheck={false}
                />
              )}
            </Field>
          )}
        </Show>
        <CheckField
          label="Enabled"
          hint="A disabled route is skipped for new mail; messages already waiting for it are still served."
          checked={() => form().enabled}
          onChange={(enabled) => set({ enabled })}
        />
        <Problem of={save.error} title="The route was not saved" />
        <div class="row end">
          <Button onClick={onClose}>Cancel</Button>
          <Button type="submit" variant="primary" busy={save.isBusy}>
            {route ? 'Save route' : 'Add route'}
          </Button>
        </div>
      </form>
    </Dialog>
  );
}

interface RouteWarning {
  routeId: string;
  route: string;
  message: string;
}

const nameOfRoute = (r: InboundRoute) => r.name || describeMatch(r);

function RoutesCard({ domainId, isReceiving }: { domainId: string; isReceiving: Live<boolean> }) {
  const routes = loaded(() => api.inboundRoutes(domainId));
  const hooks = loaded(() => api.webhooks());
  const endpoints = derived(() => hooks.data() ?? []);
  const editing = state<InboundRoute | 'new' | null>(null);
  const deleting = state<InboundRoute | null>(null);
  const warnings = state<RouteWarning[]>([]);
  const togglingId = state<string | null>(null);
  const toggle = action(async (r: InboundRoute) => {
    togglingId.set(r.id);
    await api.updateInboundRoute(domainId, r.id, { enabled: !r.enabled });
    routes.reload();
  });
  const list = derived(() => (routes.data() ?? []).toSorted((a, b) => a.order - b.order || a.createdAt.localeCompare(b.createdAt)));
  const withoutWarningsOf = ({ id }: InboundRoute) => warnings().filter((warning) => warning.routeId !== id);
  const close = () => editing.set(null);
  const saved = (r: InboundRoute) => {
    close();
    const found = (r.warnings ?? []).map(({ message }) => ({ routeId: r.id, route: nameOfRoute(r), message }));
    warnings.set([...withoutWarningsOf(r), ...found]);
    routes.reload();
  };
  const empty = () => (
    <EmptyState title="No routes yet">
      <p>Add a route to start receiving. A catch-all route with the action Store keeps everything sent to the domain.</p>
    </EmptyState>
  );
  const drawRow = (shown: Live<InboundRoute>) => () => {
    const r = shown();
    const name = nameOfRoute(r);
    return (
      <tr>
        <td class="num">{r.order}</td>
        <td class="wrap">{r.name || <span class="muted">(no name)</span>}</td>
        <td class="wrap">
          <code>{describeMatch(r)}</code>
        </td>
        <td class="wrap">{() => describeAction(r, endpoints().find((each) => each.id === r.action.webhookEndpointId)?.url)}</td>
        <td>
          <span class={`state ${r.enabled ? 'state-ok' : 'state-off'}`}>{r.enabled ? 'Enabled' : 'Disabled'}</span>
        </td>
        <td>
          <RowMenu
            about={`${name}`}
            actions={[
              { label: 'Edit', icon: 'pencil', onChoose: () => editing.set(r), name: `Edit route ${name}` },
              { label: r.enabled ? 'Disable' : 'Enable', icon: r.enabled ? 'pause' : 'check', onChoose: () => void toggle.run(r), name: `${r.enabled ? 'Disable' : 'Enable'} route ${name}` },
              { label: 'Delete', icon: 'trash', onChoose: () => deleting.set(r), name: `Delete route ${name}`, isDanger: true },
            ]}
          />
        </td>
      </tr>
    );
  };

  return (
    <Card
      title="Routes"
      id="routes"
      actions={
        <Button icon="plus" onClick={() => editing.set('new')}>
          Add route
        </Button>
      }
    >
      <p class="muted">
        A message is handled by the <strong>first enabled route that matches</strong> its recipient, from the lowest order. A recipient no route matches is refused, except <code>postmaster</code>, which is always accepted and stored.
      </p>
      {() =>
        !isReceiving() && (
          <Notice tone="info">Receiving is off for this domain: routes are prepared but no mail arrives until you turn it on above.</Notice>
        )
      }
      <Problem of={toggle.error} />
      {() => warnings().map(({ route, message }) => <Notice tone="warn" title={`Route ${route}`}>{message}</Notice>)}
      <WhenLoaded of={routes}>
        {() => (
          <Listed items={list} empty={empty}>
            {() => (
              <Table caption="Routes in the order they are checked" columns={[numeric('Order'), 'Name', 'Matches', 'Action', 'State', ACTIONS]}>
                <Each of={list} by={(r) => r.id}>
                  {drawRow}
                </Each>
              </Table>
            )}
          </Listed>
        )}
      </WhenLoaded>
      {() => {
        const edited = editing();
        if (!edited) return null;
        return (
          <RouteDialog
            domainId={domainId}
            route={edited === 'new' ? null : edited}
            endpoints={endpoints}
            onClose={close}
            onSaved={saved}
          />
        );
      }}
      <Confirmation
        about={deleting}
        title={() => 'Delete this route?'}
        confirmLabel="Delete route"
        act={(r) => api.deleteInboundRoute(domainId, r.id)}
        onDone={(r) => {
          warnings.set(withoutWarningsOf(r));
          routes.reload();
        }}
      >
        {(r) => (
          <p>
            Mail for <code>{describeMatch(r)}</code> is refused from now on unless another route matches. Messages already received for it keep waiting, but their action fails.
          </p>
        )}
      </Confirmation>
    </Card>
  );
}

function replyText(r: InboundRouteProbe): string {
  switch (r.reply) {
    case '250':
      return 'accepted';
    case '550 5.1.1':
      return 'refused: no route handles this address';
    case '550 5.7.1':
      return 'refused: this domain does not receive mail';
    case '450 4.2.1':
      return 'asked to try again later: the domain is not verified at the moment, or the tenant is suspended';
    default:
      return r.reply;
  }
}

function ProbeCard({ domainId, domainName }: { domainId: string; domainName: string }) {
  const local = state('');
  const result = state<InboundRouteProbe | null>(null);
  const probe = action(async () => result.set(await api.probeInboundRoute(domainId, `${local().trim()}@${domainName}`)));
  return (
    <Card title="Try an address">
      <form
        class="stack"
        onSubmit={(e) => {
          e.preventDefault();
          if (local().trim()) void probe.run();
        }}
        aria-label="Try an address"
      >
        <div class="row">
          <TextField
            label="Address"
            value={local}
            onInput={local.set}
            placeholder="support"
            autocomplete="off"
            spellcheck={false}
            hint={`at @${domainName}; nothing is sent or stored`}
          />
          <Button type="submit" busy={probe.isBusy} disabled={() => !local().trim()}>
            Test
          </Button>
        </div>
        <Problem of={probe.error} />
        {() => {
          const found = result();
          return found && <ProbeResult result={found} />;
        }}
      </form>
    </Card>
  );
}

function ProbeResult({ result }: { result: InboundRouteProbe }) {
  return (
    <div role="status" data-testid="probe-result">
      <p>
        <strong>{result.address}</strong>: {replyText(result)} <code>{result.reply}</code>
      </p>
      {result.route && (
        <p>
          Handled by route <strong>{nameOfRoute(result.route)}</strong> ({describeAction(result.route)}).
        </p>
      )}
    </div>
  );
}

const CAN_RECEIVE = ['verified', 'temporary_failure'];

export default function DomainInbound({ id }: { id: string }) {
  const { capabilities } = useApp();
  const domain = loaded(() => api.domain(id));
  const settings = loaded(() => api.inboundSettings(id));
  pageTitle(() => (domain.data() ? `Inbound mail - ${domain.data()?.name}` : 'Inbound mail'));
  const isServerOff = derived(() => capabilities() !== null && !capabilities()?.inbound?.enabled);
  const both = derived(() => {
    const [known, wanted] = [domain.data(), settings.data()];
    return known && wanted && { domain: known, settings: wanted };
  });
  const waiting = () => (): Child => {
    if (domain.error() !== undefined) return <Problem of={domain.error} onRetry={domain.reload} />;
    if (settings.error() !== undefined) return <Problem of={settings.error} onRetry={settings.reload} />;
    return <Loading label="Loading inbound settings" />;
  };

  return (
    <Show when={both} otherwise={waiting}>
      {(known) => {
        const { name } = known().domain;
        const current = derived(() => known().settings);
        const isReceiving = derived(() => current().enabled);
        const isUnverified = derived(() => !CAN_RECEIVE.includes(known().domain.status));
        return (
          <>
            <PageHeader
              title={`Inbound mail: ${name}`}
              parent={{ href: `/domains/${id}`, label: name }}
              mark={() => (isReceiving() ? <Chip tone="ok">Receiving</Chip> : <Chip>Off</Chip>)}
              subtitle="What happens to mail that arrives for this domain."
              actions={
                <a class="btn btn-outline" href="/inbound">
                  <Icon name="inbox" /> Received messages
                </a>
              }
            />
            {() =>
              isServerOff() && (
                <Notice tone="warn" title="Inbound mail is not enabled on this server">
                  The operator switches it on with <code>Inbound:Enabled</code>. You can prepare the settings and routes now; no mail is received until then.
                </Notice>
              )
            }
            {() =>
              isUnverified() && (
                <Notice tone="warn" title="The domain is not verified">
                  A domain can receive mail only after its DNS records are verified: otherwise whoever points an MX record at this server could read its mail. Verify it on the{' '}
                  <a href={`/domains/${id}`}>domain page</a> first.
                </Notice>
              )
            }
            <SettingsCard domainId={id} settings={current} onSaved={settings.setData} />
            <Card title="DNS: where senders deliver">{() => <MxAdvice domainName={name} settings={current()} />}</Card>
            <RoutesCard domainId={id} isReceiving={isReceiving} />
            <ProbeCard domainId={id} domainName={name} />
          </>
        );
      }}
    </Show>
  );
}
