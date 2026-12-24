import { Each, Show, action, derived, loaded, state } from 'eggmail-ui';
import type { Live } from 'eggmail-ui';
import { api } from '../../api/endpoints';
import { fieldErrors } from '../../api/errorMessages';
import type { DashboardUser, Role, Tenant } from '../../api/types';
import { SelectField } from '../../components/SelectField';
import {
  Button,
  Card,
  Chip,
  Confirmation,
  Dialog,
  DoneNote,
  EmptyState,
  Listed,
  OneTimeSecret,
  PageHeader,
  Problem,
  StatusChip,
  Table,
  TextField,
  WhenLoaded,
} from '../../components/ui';
import { ExternalLoginsDialog } from '../../components/ExternalLoginsDialog';
import { formatDateTime } from '../../lib/format';
import { pageTitle } from '../../lib/hooks';
import { MAX_PASSWORD, MIN_PASSWORD, passwordProblem } from '../../lib/passwords';
import { ROLE_NAMES } from '../../lib/roles';
import { useApp } from '../../state/app';

const ROLES = (['tenant', 'member', 'admin'] as const).map((role) => ({ value: role, label: ROLE_NAMES[role] }));

interface RoleAndTenantProps {
  role: Live<Role>;
  tenantId: Live<string>;
  tenants: Live<Tenant[]>;
  onRole: (r: Role) => void;
  onTenant: (t: string) => void;
  errorOf: (field: string) => string | undefined;
}

function RoleAndTenant({ role, tenantId, tenants, onRole, onTenant, errorOf }: RoleAndTenantProps) {
  const belongsToTenant = derived(() => role() !== 'admin');
  const choices = () => [
    { value: '', label: 'Choose a tenant' },
    ...tenants()
      .filter((t) => t.status === 'active' || t.id === tenantId())
      .map((t) => ({ value: t.id, label: t.status === 'active' ? t.name : `${t.name} (suspended)` })),
  ];
  return (
    <>
      <SelectField
        label="Role"
        value={role}
        choices={ROLES}
        onChange={onRole}
        error={() => errorOf('role')}
        hint="Administrators manage the whole server. Tenant users manage one tenant. Mail users only read and write mail in the webmail."
      />
      <Show when={belongsToTenant}>
        {() => <SelectField label="Tenant" value={tenantId} choices={choices} onChange={onTenant} error={() => errorOf('tenantId')} />}
      </Show>
    </>
  );
}

const CREATE_FIELDS = ['userName', 'role', 'tenantId', 'password'];

function CreateUser({ tenants, onCreated }: { tenants: Live<Tenant[]>; onCreated: (u: DashboardUser) => void }) {
  const userName = state('');
  const role = state<Role>('tenant');
  const tenantId = state('');
  const password = state('');
  const clientErrors = state<Record<string, string>>({});
  const create = action(() =>
    api.createUser({
      userName: userName().trim(),
      role: role(),
      ...(role() !== 'admin' ? { tenantId: tenantId() } : {}),
      ...(password() ? { password: password() } : {}),
    }),
  );
  const serverErrors = derived(() => fieldErrors(create.error()));
  const errorOf = (field: string) => clientErrors()[field] ?? serverErrors()[field];
  const isExplained = derived(() => Object.keys(serverErrors()).some((field) => CREATE_FIELDS.includes(field)));

  const submit = async (e: Event) => {
    e.preventDefault();
    const found: Record<string, string> = {};
    if (!userName().trim()) found.userName = 'Enter a user name.';
    if (role() !== 'admin' && !tenantId()) found.tenantId = 'Choose the tenant this user belongs to.';
    const problem = password() && passwordProblem(password());
    if (problem) found.password = `${problem} Or leave it empty to have one generated.`;
    clientErrors.set(found);
    if (Object.keys(found).length) return;
    const created = await create.run();
    if (!created) return;
    userName.set('');
    password.set('');
    onCreated(created);
  };

  return (
    <Card title="Create a user">
      <form class="form-grid" onSubmit={submit} noValidate>
        <TextField
          label="User name"
          value={userName}
          onInput={userName.set}
          error={() => errorOf('userName')}
          autocomplete="off"
          maxLength={256}
          hint="Sign-in name. Not case sensitive."
        />
        <RoleAndTenant role={role} tenantId={tenantId} tenants={tenants} onRole={role.set} onTenant={tenantId.set} errorOf={errorOf} />
        <TextField
          label="Password (optional)"
          type="password"
          value={password}
          onInput={password.set}
          error={() => errorOf('password')}
          autocomplete="new-password"
          hint={`Leave empty to generate one; it is shown once. ${MIN_PASSWORD} to ${MAX_PASSWORD} characters.`}
        />
        <div>
          <Button type="submit" variant="primary" busy={create.isBusy}>
            Create user
          </Button>
        </div>
      </form>
      <Problem of={() => (isExplained() ? undefined : create.error())} />
    </Card>
  );
}

interface UserDialogProps {
  user: DashboardUser;
  onClose: () => void;
  onSaved: (u: DashboardUser) => void;
}

function EditDialog({ user, tenants, isSelf, onClose, onSaved }: UserDialogProps & { tenants: Live<Tenant[]>; isSelf: boolean }) {
  const role = state<Role>(user.role);
  const tenantId = state(user.tenantId ?? '');
  const hasNewRole = derived(() => role() !== user.role);
  const hasNewTenant = derived(() => role() !== 'admin' && tenantId() !== (user.tenantId ?? ''));
  const isChanged = derived(() => hasNewRole() || hasNewTenant());
  const save = action(async () =>
    onSaved(
      await api.updateUser(user.id, {
        ...(hasNewRole() ? { role: role() } : {}),
        ...(hasNewTenant() ? { tenantId: tenantId() } : {}),
      }),
    ),
  );
  const errors = derived(() => fieldErrors(save.error()));
  return (
    <Dialog title={`Change role of ${user.userName}`} onClose={onClose}>
      <form
        class="stack"
        onSubmit={(e) => {
          e.preventDefault();
          void save.run();
        }}
        noValidate
      >
        <RoleAndTenant
          role={role}
          tenantId={tenantId}
          tenants={tenants}
          onRole={role.set}
          onTenant={tenantId.set}
          errorOf={(field) => errors()[field]}
        />
        <p class="muted small">The user is signed out everywhere when the role or the tenant changes.</p>
        {() =>
          isSelf &&
          isChanged() && (
            <p>
              <strong>This is your own account.</strong> After this change you are signed out and, if you are no longer an administrator, cannot manage users.
            </p>
          )
        }
        <Problem of={() => (errors().role || errors().tenantId ? undefined : save.error())} />
        <div class="row end">
          <Button onClick={onClose}>Cancel</Button>
          <Button
            type="submit"
            variant="primary"
            busy={save.isBusy}
            disabled={() => !isChanged() || (role() !== 'admin' && !tenantId())}
          >
            Save
          </Button>
        </div>
      </form>
    </Dialog>
  );
}

function ResetDialog({ user, onClose, onSaved }: UserDialogProps) {
  const password = state('');
  const reset = action(async () => onSaved(await api.resetUserPassword(user.id, password() || undefined)));
  const refused = derived(() => fieldErrors(reset.error()).password);
  const problem = derived(() => (password() ? passwordProblem(password()) : undefined));
  return (
    <Dialog title={`Reset the password of ${user.userName}`} onClose={onClose}>
      <form
        class="stack"
        onSubmit={(e) => {
          e.preventDefault();
          if (!problem()) void reset.run();
        }}
        noValidate
      >
        <p>The user is signed out everywhere and must use the new password.</p>
        <TextField
          label="New password (optional)"
          type="password"
          value={password}
          onInput={password.set}
          error={() => refused() ?? problem()}
          autocomplete="new-password"
          hint="Leave empty to generate one; it is shown once."
        />
        <Problem of={() => (refused() ? undefined : reset.error())} />
        <div class="row end">
          <Button onClick={onClose}>Cancel</Button>
          <Button type="submit" variant="danger" busy={reset.isBusy} disabled={() => !!problem()}>
            Reset password
          </Button>
        </div>
      </form>
    </Dialog>
  );
}

interface Secret {
  key: number;
  title: string;
  value: string;
}

export default function Users() {
  pageTitle('Users');
  const { me, capabilities } = useApp();
  const external = capabilities()?.externalSignIn;
  const list = loaded(() => api.users());
  const tenantList = loaded(() => api.tenants());
  const tenants = derived(() => tenantList.data() ?? []);
  const message = state('');
  const secrets = state<Secret[]>([]);
  const toggling = state<DashboardUser | null>(null);
  const editing = state<DashboardUser | null>(null);
  const linking = state<DashboardUser | null>(null);
  const resetting = state<DashboardUser | null>(null);
  const removing = state<DashboardUser | null>(null);
  let secretsMade = 0;

  const isSelf = (u: DashboardUser) => u.userName === me()?.user;
  const tenantName = (id?: string | null) => (id ? (tenants().find((t) => t.id === id)?.name ?? id) : '');
  const done = (text: string) => {
    message.set(text);
    list.reload();
  };
  const showSecret = (title: string, value: string | undefined) => {
    if (!value) return;
    secretsMade += 1;
    const secret = { key: secretsMade, title, value };
    secrets.update((all) => [...all, secret]);
  };

  const row = (u: DashboardUser) => (
    <tr>
      <th scope="row">
        {u.userName} {isSelf(u) && <span class="muted small">(you)</span>}
      </th>
      <td>
        <Chip tone={u.role === 'admin' ? 'info' : 'neutral'}>{ROLE_NAMES[u.role].toLowerCase()}</Chip>
      </td>
      <td>{u.role !== 'admin' ? () => tenantName(u.tenantId) : <span class="muted">All tenants</span>}</td>
      <td>
        <StatusChip status={u.enabled ? 'active' : 'deferred'} label={u.enabled ? 'enabled' : 'disabled'} />
      </td>
      <td>{formatDateTime(u.createdAt)}</td>
      <td>
        <div class="row">
          <Button class="btn-small" onClick={() => editing.set(u)} aria-label={`Change role of ${u.userName}`}>
            Role
          </Button>
          {external && (
            <Button class="btn-small" onClick={() => linking.set(u)} aria-label={`${external.displayName} account of ${u.userName}`}>
              {external.displayName}
            </Button>
          )}
          <Button class="btn-small" onClick={() => resetting.set(u)} disabled={isSelf(u)} aria-label={`Reset password of ${u.userName}`}>
            Reset password
          </Button>
          <Button
            class="btn-small"
            variant={u.enabled ? 'danger' : 'default'}
            onClick={() => toggling.set(u)}
            aria-label={`${u.enabled ? 'Disable' : 'Enable'} ${u.userName}`}
          >
            {u.enabled ? 'Disable' : 'Enable'}
          </Button>
          <Button class="btn-small" variant="danger" onClick={() => removing.set(u)} aria-label={`Delete ${u.userName}`}>
            Delete
          </Button>
        </div>
      </td>
    </tr>
  );

  return (
    <>
      <PageHeader title="Users" subtitle="People who sign in to this dashboard or to the webmail. Changes apply at once; a disabled or reset user is signed out everywhere." />
      <DoneNote of={message} />
      <Each of={secrets} by={(secret) => secret.key}>
        {(secret) => {
          const { key, title, value } = secret();
          return (
            <OneTimeSecret
              title={title}
              secret={value}
              hint="Give it to the user over a safe channel. Only a hash is stored on the server."
              onDone={() => secrets.update((all) => all.filter((each) => each.key !== key))}
            />
          );
        }}
      </Each>
      <WhenLoaded of={list}>
        {(users) => (
          <Card title="All users">
            <Listed items={users} empty={() => <EmptyState title="No users">Create the first user below.</EmptyState>}>
              {() => (
                <Table caption="Dashboard users" columns={['User', 'Role', 'Tenant', 'Status', 'Created', 'Actions']}>
                  <Each of={users} by={(user) => user.id}>
                    {(user) => () => row(user())}
                  </Each>
                </Table>
              )}
            </Listed>
          </Card>
        )}
      </WhenLoaded>

      <CreateUser
        tenants={tenants}
        onCreated={(u) => {
          showSecret(`Password for "${u.userName}"`, u.password);
          done(`User ${u.userName} created.`);
        }}
      />

      <Confirmation
        about={toggling}
        title={(u) => (u.enabled ? `Disable ${u.userName}?` : `Enable ${u.userName}?`)}
        confirmLabel={(u) => (u.enabled ? 'Disable' : 'Enable')}
        danger={(u) => u.enabled}
        act={(u) => api.updateUser(u.id, { enabled: !u.enabled })}
        onDone={(u) => done(u.enabled ? `${u.userName} is disabled and was signed out everywhere.` : `${u.userName} can sign in again.`)}
      >
        {(u) => (
          <>
            {isSelf(u) && u.enabled && (
              <p>
                <strong>This is your own account.</strong> You will be signed out at once.
              </p>
            )}
            <p>
              {u.enabled
                ? 'The user is signed out everywhere and cannot sign in until you enable the account again. The last enabled administrator cannot be disabled.'
                : 'The user can sign in again with the current password.'}
            </p>
          </>
        )}
      </Confirmation>
      <Confirmation
        about={removing}
        title={(u) => `Delete ${u.userName}?`}
        confirmLabel="Delete user"
        act={(u) => api.deleteUser(u.id)}
        onDone={(u) => done(`${u.userName} was deleted.`)}
      >
        {(u) => (
          <>
            {isSelf(u) && (
              <p>
                <strong>This is your own account.</strong> You will be signed out and cannot sign in again.
              </p>
            )}
            <p>The account and its sessions are removed. This cannot be undone. The last enabled administrator cannot be deleted.</p>
          </>
        )}
      </Confirmation>
      {() => {
        const user = editing();
        if (!user) return null;
        const saved = (u: DashboardUser) => {
          editing.set(null);
          const what = u.role === 'admin' ? 'an administrator' : `a ${ROLE_NAMES[u.role].toLowerCase()} of ${tenantName(u.tenantId)}`;
          done(`${u.userName} is now ${what}.`);
        };
        return <EditDialog user={user} isSelf={isSelf(user)} tenants={tenants} onClose={() => editing.set(null)} onSaved={saved} />;
      }}
      {() => {
        const user = linking();
        if (!user || !external) return null;
        const { provider, displayName } = external;
        return <ExternalLoginsDialog user={user} provider={provider} providerName={displayName} onClose={() => linking.set(null)} />;
      }}
      {() => {
        const user = resetting();
        if (!user) return null;
        const saved = (u: DashboardUser) => {
          resetting.set(null);
          showSecret(`New password for "${u.userName}"`, u.password);
          done(`The password of ${u.userName} was reset and the user was signed out everywhere.`);
        };
        return <ResetDialog user={user} onClose={() => resetting.set(null)} onSaved={saved} />;
      }}
    </>
  );
}
