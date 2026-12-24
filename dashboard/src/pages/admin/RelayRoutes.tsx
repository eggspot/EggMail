import { Each, Show, action, batch, derived, loaded, state } from 'eggmail-ui';
import type { Live } from 'eggmail-ui';
import { api } from '../../api/endpoints';
import { fieldErrors } from '../../api/errorMessages';
import type { RelayRoute, RelayRouteCreate, RelayRoutePatch, RelayTlsMode } from '../../api/types';
import { SelectField } from '../../components/SelectField';
import {
  ACTIONS,
  Button,
  Card,
  Chip,
  Confirmation,
  Dialog,
  DoneNote,
  EmptyState,
  Field,
  Listed,
  Notice,
  PageHeader,
  Problem,
  RowMenu,
  Table,
  TextField,
  WhenLoaded,
  numeric,
} from '../../components/ui';
import { pageTitle } from '../../lib/hooks';

export const RELAY_TLS_MODES: { value: RelayTlsMode; label: string; hint: string }[] = [
  { value: 'verify', label: 'verify: STARTTLS, certificate and host name checked (recommended)', hint: 'Mail is only handed over when the relay presents a valid certificate for its host name.' },
  { value: 'implicit', label: 'implicit: TLS from the first byte (port 465), certificate checked', hint: 'For relays on port 465. The certificate and host name are checked.' },
  { value: 'required', label: 'required: STARTTLS, certificate not checked', hint: 'Encrypted, but anyone in the path could impersonate the relay. Not for passwords.' },
  { value: 'starttls', label: 'starttls: STARTTLS when offered, otherwise plaintext', hint: 'Opportunistic. Not for passwords.' },
  { value: 'none', label: 'none: no TLS', hint: 'Plaintext. Credentials are refused in this mode.' },
];

export function parseDomains(text: string): string[] {
  return text
    .split(/[\s,]+/)
    .map((d) => d.trim())
    .filter(Boolean);
}

const LARGEST_PORT = 65_535;
const LARGEST_PRIORITY = 1_000;

function isWholeNumber(text: string, least: number, most: number): boolean {
  return /^\d+$/.test(text) && Number(text) >= least && Number(text) <= most;
}

interface FormState {
  name: string;
  host: string;
  port: string;
  tlsMode: RelayTlsMode;
  userName: string;
  password: string;
  removeCredentials: boolean;
  priority: string;
  enabled: boolean;
  domains: string;
  sendingDomains: string;
}

function initial(route?: RelayRoute): FormState {
  return {
    name: route?.name ?? '',
    host: route?.host ?? '',
    port: route ? String(route.port) : '',
    tlsMode: route?.tlsMode ?? 'verify',
    userName: route?.userName ?? '',
    password: '',
    removeCredentials: false,
    priority: route ? String(route.priority) : '',
    enabled: route?.enabled ?? true,
    domains: route ? route.domains.join('\n') : '',
    sendingDomains: route ? route.sendingDomains.join('\n') : '',
  };
}

function domainErrors(errs: Record<string, string>, field: 'domains' | 'sendingDomains'): string | undefined {
  const all = Object.entries(errs)
    .filter(([k]) => k === field || k.startsWith(`${field}[`))
    .map(([k, v]) => {
      const index = /\[(\d+)\]$/.exec(k)?.[1];
      return index === undefined ? v : `Entry ${Number(index) + 1}: ${v}`;
    });
  return all.length ? all.join(' ') : undefined;
}

const KNOWN_FIELDS = /^(?:name|host|port|tlsMode|userName|password|priority|domains|sendingDomains|removeCredentials)(?:\[|$)/;
const WEAK_MODES: RelayTlsMode[] = ['required', 'starttls'];
const numberOf = (text: string) => (text.trim() ? Number(text) : undefined);

function patchOf(route: RelayRoute, f: FormState): RelayRoutePatch {
  const [port, priority, user] = [numberOf(f.port), numberOf(f.priority), f.userName.trim()];
  const patch: RelayRoutePatch = {
    name: f.name.trim(),
    host: f.host.trim(),
    tlsMode: f.tlsMode,
    enabled: f.enabled,
    domains: parseDomains(f.domains),
    sendingDomains: parseDomains(f.sendingDomains),
  };
  if (port !== undefined) patch.port = port;
  if (priority !== undefined) patch.priority = priority;
  if (f.removeCredentials) return { ...patch, removeCredentials: true };
  if (user && user !== (route.userName ?? '')) patch.userName = user;
  if (!f.password) return patch;
  const loginName = patch.userName ?? route.userName;
  return { ...patch, password: f.password, ...(loginName ? { userName: loginName } : {}) };
}

function newRouteOf(f: FormState): RelayRouteCreate {
  const [port, priority, user] = [numberOf(f.port), numberOf(f.priority), f.userName.trim()];
  const sendingDomains = parseDomains(f.sendingDomains);
  const body: RelayRouteCreate = {
    name: f.name.trim(),
    host: f.host.trim(),
    tlsMode: f.tlsMode,
    enabled: f.enabled,
    domains: parseDomains(f.domains),
    ...(sendingDomains.length ? { sendingDomains } : {}),
  };
  if (port !== undefined) body.port = port;
  if (priority !== undefined) body.priority = priority;
  if (user) body.userName = user;
  if (f.password) body.password = f.password;
  return body;
}

function loginProblems(route: RelayRoute, f: FormState): Record<string, string> {
  const [user, port] = [f.userName.trim(), f.port.trim()];
  const isMoved = f.host.trim().toLowerCase() !== route.host || (port !== '' && Number(port) !== route.port) || f.tlsMode !== route.tlsMode;
  if (!user) return { userName: 'An empty field keeps the stored login. To remove it, tick "Remove the stored user name and password".' };
  if (f.password) return {};
  if (user !== route.userName) return { password: 'A changed user name needs its password.' };
  if (!isMoved) return {};
  return { password: 'Type the password again: changing the host, port or TLS mode of a route with a stored login needs it, so the stored secret is never sent somewhere you did not choose for it.' };
}

function problemsOf(route: RelayRoute | undefined, f: FormState): Record<string, string> {
  const [port, priority, hasStoredLogin] = [f.port.trim(), f.priority.trim(), !!route?.userName];
  const problems: Record<string, string> = {};
  if (port && !isWholeNumber(port, 1, LARGEST_PORT)) problems.port = `Enter a whole number from 1 to ${LARGEST_PORT}.`;
  if (priority && !isWholeNumber(priority, 0, LARGEST_PRIORITY)) problems.priority = `Enter a whole number from 0 to ${LARGEST_PRIORITY}.`;
  if (route && hasStoredLogin && !f.removeCredentials) Object.assign(problems, loginProblems(route, f));
  const keepsLogin = !f.removeCredentials && (!!f.userName.trim() || !!f.password || hasStoredLogin);
  if (f.tlsMode === 'none' && keepsLogin) {
    problems.tlsMode = 'Not with a login: the password would be sent in plaintext. Remove the login first, or pick another mode.';
  }
  return problems;
}

interface DomainsFieldProps {
  label: string;
  value: Live<string>;
  error: Live<string | undefined>;
  hint: string;
  rows: number;
  onInput: (text: string) => void;
}

function DomainsField({ label, value, error, hint, rows, onInput }: DomainsFieldProps) {
  return (
    <Field label={label} error={error} hint={hint}>
      {({ id, describedBy, invalid }) => (
        <textarea
          id={id}
          rows={rows}
          value={value}
          spellcheck={false}
          aria-describedby={describedBy}
          aria-invalid={invalid}
          onInput={(e) => onInput(e.currentTarget.value)}
        />
      )}
    </Field>
  );
}

interface RouteFormProps {
  route?: RelayRoute;
  onSaved: (r: RelayRoute) => void;
  onCancel?: () => void;
  submitLabel: string;
}

type TextName = Exclude<keyof FormState, 'tlsMode' | 'removeCredentials' | 'enabled'>;

function RouteForm({ route, onSaved, onCancel, submitLabel }: RouteFormProps) {
  const form = state(initial(route));
  const local = state<Record<string, string>>({});
  const set = (change: Partial<FormState>) =>
    batch(() => {
      local.set({});
      form.update((before) => ({ ...before, ...change }));
    });
  const save = action(async () => {
    const saved = route ? await api.updateRelayRoute(route.id, patchOf(route, form())) : await api.createRelayRoute(newRouteOf(form()));
    onSaved(saved);
    if (!route) form.set(initial());
  });
  const refused = derived(() => fieldErrors(save.error()));
  const isExplained = derived(() => Object.keys(refused()).some((field) => KNOWN_FIELDS.test(field)));
  const errors = derived((): Record<string, string> => ({ ...refused(), ...local() }));
  const text = (name: TextName) => ({
    value: () => form()[name],
    onInput: (typed: string) => set({ [name]: typed }),
    error: () => errors()[name],
  });
  const domainsText = (name: 'domains' | 'sendingDomains') => ({ ...text(name), error: () => domainErrors(errors(), name) });
  const hasStoredLogin = !!route?.userName;
  const removesLogin = () => form().removeCredentials;
  const isWeakWithPassword = derived(() => {
    const { password, removeCredentials, tlsMode } = form();
    return (!!password || (hasStoredLogin && !removeCredentials)) && WEAK_MODES.includes(tlsMode);
  });
  const isForAll = derived(() => !form().sendingDomains.trim() && parseDomains(form().domains).includes('*'));
  const isIncomplete = () => !form().name.trim() || !form().host.trim() || !form().domains.trim();
  const [removeId, enabledId] = [`rm-${route?.id}`, `en-${route?.id ?? 'new'}`];

  return (
    <form
      class="stack"
      noValidate
      onSubmit={(e) => {
        e.preventDefault();
        local.set(problemsOf(route, form()));
        if (!Object.keys(local()).length) void save.run();
      }}
    >
      <div class="form-grid">
        <TextField label="Name" {...text('name')} maxLength={64} hint="Shown on each delivery that used this route." autocomplete="off" />
        <TextField
          label="Host"
          {...text('host')}
          placeholder="smtp.relay.example"
          hint="A host name, not an IP address: the engine looks the address up in DNS."
          autocomplete="off"
          spellcheck={false}
        />
        <TextField
          label="Port"
          {...text('port')}
          inputMode="numeric"
          placeholder={() => (form().tlsMode === 'implicit' ? '465' : '587')}
          autocomplete="off"
        />
        <SelectField
          label="TLS"
          value={() => form().tlsMode}
          choices={RELAY_TLS_MODES}
          onChange={(tlsMode) => set({ tlsMode })}
          error={() => errors().tlsMode}
          hint={() => RELAY_TLS_MODES.find((mode) => mode.value === form().tlsMode)?.hint}
        />
        <TextField
          label="Priority"
          {...text('priority')}
          inputMode="numeric"
          placeholder="100"
          hint="Lower numbers are tried first, after direct delivery."
          autocomplete="off"
        />
      </div>

      <div class="form-grid">
        <TextField
          label="User name"
          {...text('userName')}
          disabled={removesLogin}
          autocomplete="off"
          hint="Leave empty for a relay that does not need a login."
        />
        <TextField
          label="Password"
          type="password"
          {...text('password')}
          disabled={removesLogin}
          autocomplete="new-password"
          placeholder={route?.hasPassword ? 'unchanged' : ''}
          hint={route?.hasPassword ? 'A password is stored. It is never shown; type a new one to replace it.' : 'Stored encrypted. It is never shown again.'}
        />
      </div>
      {hasStoredLogin && (
        <div class="check-field">
          <input id={removeId} type="checkbox" checked={removesLogin} onChange={(e) => set({ removeCredentials: e.currentTarget.checked })} />
          <label for={removeId}>Remove the stored user name and password</label>
        </div>
      )}
      <Show when={isWeakWithPassword}>
        {() => (
          <Notice tone="warn">The relay certificate is not checked in this mode, so a password could be handed to an impostor. Use verify or implicit.</Notice>
        )}
      </Show>

      <DomainsField
        label="Recipient domains"
        {...domainsText('domains')}
        rows={4}
        hint="One per line. A route is only used for the domains it lists: a name, *.suffix for every subdomain at any depth (list the domain itself as well to cover it), or * for every domain."
      />
      <DomainsField
        label="Only for mail of these sending domains (optional)"
        {...domainsText('sendingDomains')}
        rows={2}
        hint="One per line. Mail of these domains to the recipient domains above then leaves only through this relay and waits when it does not answer; other mail never uses it."
      />
      <Show when={isForAll}>
        {() => <Notice tone="warn">* sends mail for every recipient domain through this relay whenever direct delivery cannot connect.</Notice>}
      </Show>

      <div class="check-field">
        <input id={enabledId} type="checkbox" checked={() => form().enabled} onChange={(e) => set({ enabled: e.currentTarget.checked })} />
        <label for={enabledId}>Enabled</label>
      </div>

      <Problem of={() => (isExplained() ? undefined : save.error())} />
      <div class="row end">
        {onCancel && <Button onClick={onCancel}>Cancel</Button>}
        <Button type="submit" variant="primary" busy={save.isBusy} disabled={isIncomplete}>
          {submitLabel}
        </Button>
      </div>
    </form>
  );
}

const COLUMNS = ['Name', 'Relay', 'TLS', 'Login', numeric('Priority'), 'Domains', 'Status', ACTIONS];

export default function RelayRoutes() {
  pageTitle('Relay routes');
  const list = loaded(() => api.relayRoutes());
  const editing = state<RelayRoute | null>(null);
  const isAdding = state(false);
  const deleting = state<RelayRoute | null>(null);
  const togglingId = state<string | null>(null);
  const message = state('');
  const done = (text: string) => {
    message.set(text);
    list.reload();
  };
  const close = () => editing.set(null);
  const toggle = action(async (r: RelayRoute) => {
    togglingId.set(r.id);
    await api.updateRelayRoute(r.id, { enabled: !r.enabled });
    done(`${r.name} is now ${r.enabled ? 'disabled' : 'enabled'}.`);
  });

  const row = (r: RelayRoute) => (
    <tr>
      <th scope="row">{r.name}</th>
      <td>
        <code>
          {r.host}:{r.port}
        </code>
      </td>
      <td>{r.tlsMode}</td>
      <td>{r.userName ? `${r.userName}${r.hasPassword ? ' (password set)' : ''}` : '-'}</td>
      <td class="num">{r.priority}</td>
      <td>
        <span class="row">
          {r.domains.map((d) => (
            <Chip>{d}</Chip>
          ))}
        </span>
        {r.sendingDomains.length > 0 && <div class="muted small">Only mail of {r.sendingDomains.join(', ')}</div>}
      </td>
      <td>
        <span class={`state ${r.enabled ? 'state-ok' : 'state-off'}`}>{r.enabled ? 'Enabled' : 'Disabled'}</span>
        {r.warnings.map((warning) => (
          <div class="muted small">{warning}</div>
        ))}
      </td>
      <td>
        <RowMenu
          about={`${r.name}`}
          actions={[
            { label: 'Edit', icon: 'pencil', onChoose: () => editing.set(r), name: `Edit ${r.name}` },
            { label: r.enabled ? 'Disable' : 'Enable', icon: r.enabled ? 'pause' : 'check', onChoose: () => void toggle.run(r), name: `${r.enabled ? 'Disable' : 'Enable'} ${r.name}` },
            { label: 'Delete', icon: 'trash', onChoose: () => deleting.set(r), name: `Delete ${r.name}`, isDanger: true },
          ]}
        />
      </td>
    </tr>
  );
  const empty = () => (
    <EmptyState icon="route" title="No relay routes">All mail is delivered directly. Add a route to use a relay for chosen domains.</EmptyState>
  );

  return (
    <>
      <PageHeader
        title="Relay routes"
        subtitle="Mail goes straight to the recipient's mail server on port 25. A relay is an opt-in fallback for the recipient domains it lists, for networks that block port 25. It changes the sending address of that mail (SPF, bounces)."
        actions={
          <Button variant="primary" icon="plus" onClick={() => isAdding.set(true)}>
            New relay route
          </Button>
        }
      />
      <DoneNote of={message} />
      <Problem of={toggle.error} />
      <WhenLoaded of={list}>
        {(routes) => (
          <Card>
            <Listed items={routes} empty={empty}>
              {() => (
                <Table caption="Relay routes" columns={COLUMNS}>
                  <Each of={routes} by={(route) => route.id}>
                    {(route) => () => row(route())}
                  </Each>
                </Table>
              )}
            </Listed>
          </Card>
        )}
      </WhenLoaded>

      <Show when={isAdding}>
        {() => (
          <Dialog title="New relay route" onClose={() => isAdding.set(false)} isWide>
            <RouteForm
              submitLabel="Add relay route"
              onCancel={() => isAdding.set(false)}
              onSaved={(r) => {
                isAdding.set(false);
                done(`Relay route ${r.name} added.`);
              }}
            />
          </Dialog>
        )}
      </Show>

      <p class="muted small">
        Changes reach the delivery engine of this server at once and other servers within 30 seconds. They apply to the next delivery attempt, including retries of mail already queued. Changing the host, port or TLS mode of a route with a login needs the password again.
      </p>
      <p class="muted small">
        TLS policies, MTA-STS and DANE apply to direct delivery only. Mail sent through a relay is only as protected as the connection to the relay and the relay's own onward delivery. A relay host that resolves to a loopback or reserved address is not used unless the server runs with Delivery:AllowPrivateMxAddresses.
      </p>

      {() => {
        const route = editing();
        if (!route) return null;
        const saved = (r: RelayRoute) => {
          close();
          done(`Relay route ${r.name} saved.`);
        };
        return (
          <Dialog title={`Edit ${route.name}`} onClose={close} isWide>
            <RouteForm route={route} submitLabel="Save" onCancel={close} onSaved={saved} />
          </Dialog>
        );
      }}
      <Confirmation
        about={deleting}
        title={(r) => `Delete ${r.name}?`}
        confirmLabel="Delete route"
        act={(r) => api.deleteRelayRoute(r.id)}
        onDone={(r) => done(`Relay route ${r.name} deleted.`)}
      >
        {(r) => <p>Mail for {r.domains.join(', ')} is no longer offered to this relay. The stored password is deleted with the route.</p>}
      </Confirmation>
    </>
  );
}
