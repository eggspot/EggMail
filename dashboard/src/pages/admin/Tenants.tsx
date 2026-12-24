import { Each, action, derived, loaded, state } from 'eggmail-ui';
import { api } from '../../api/endpoints';
import { fieldErrors } from '../../api/errorMessages';
import type { Tenant } from '../../api/types';
import {
  Button,
  Card,
  Confirmation,
  Dialog,
  DoneNote,
  EmptyState,
  Listed,
  PageHeader,
  Problem,
  StatusChip,
  Table,
  TextField,
  WhenLoaded,
} from '../../components/ui';
import { QuotaField } from '../../components/QuotaField';
import { formatBytes, formatDateTime } from '../../lib/format';
import { pageTitle } from '../../lib/hooks';
import { quotaText, readQuota } from '../../lib/quota';
import { useApp } from '../../state/app';

const QUOTA_HINT = 'What the mail in all its mailboxes may take together. Empty: no limit.';

function CreateTenant({ onCreated }: { onCreated: (t: Tenant) => void }) {
  const name = state('');
  const quota = state('');
  const quotaProblem = state<string | undefined>(undefined);
  const create = action(async () => {
    const created = await api.createTenant(name().trim(), readQuota(quota()).bytes ?? null);
    name.set('');
    quota.set('');
    onCreated(created);
  });
  const errors = derived(() => fieldErrors(create.error()));
  return (
    <Card title="Create a tenant">
      <form
        class="form-grid"
        onSubmit={(e) => {
          e.preventDefault();
          const { problem } = readQuota(quota());
          quotaProblem.set(problem);
          if (!problem) void create.run();
        }}
        noValidate
      >
        <TextField label="Name" value={name} onInput={name.set} error={() => errors().name} hint="Shown in the tenant picker." maxLength={80} />
        <QuotaField value={quota} onInput={quota.set} error={() => quotaProblem() ?? errors().quotaBytes} hint={QUOTA_HINT} />
        <div>
          <Button type="submit" variant="primary" busy={create.isBusy} disabled={() => !name().trim()}>
            Create tenant
          </Button>
        </div>
      </form>
      <Problem of={() => (errors().name || errors().quotaBytes ? undefined : create.error())} />
    </Card>
  );
}

interface TenantDialogProps {
  tenant: Tenant;
  onClose: () => void;
  onSaved: (t: Tenant) => void;
}

function RenameDialog({ tenant, onClose, onSaved }: TenantDialogProps) {
  const name = state(tenant.name);
  const save = action(async () => onSaved(await api.updateTenant(tenant.id, { name: name().trim() })));
  const problem = derived(() => fieldErrors(save.error()).name);
  const isUnchanged = () => !name().trim() || name().trim() === tenant.name;
  return (
    <Dialog title={`Rename ${tenant.name}`} onClose={onClose}>
      <form
        class="stack"
        onSubmit={(e) => {
          e.preventDefault();
          void save.run();
        }}
        noValidate
      >
        <TextField label="Name" value={name} onInput={name.set} error={problem} maxLength={80} />
        <Problem of={() => (problem() ? undefined : save.error())} />
        <div class="row end">
          <Button onClick={onClose}>Cancel</Button>
          <Button type="submit" variant="primary" busy={save.isBusy} disabled={isUnchanged}>
            Save
          </Button>
        </div>
      </form>
    </Dialog>
  );
}

function QuotaDialog({ tenant, onClose, onSaved }: TenantDialogProps) {
  const stored = quotaText(tenant.quotaBytes);
  const quota = state(stored);
  const entry = derived(() => readQuota(quota()));
  const save = action(async (quotaBytes: number | null) => onSaved(await api.updateTenant(tenant.id, { quotaBytes })));
  const refused = derived(() => fieldErrors(save.error()).quotaBytes);
  return (
    <Dialog title={`Storage limit of ${tenant.name}`} onClose={onClose}>
      <form
        class="stack"
        onSubmit={(e) => {
          e.preventDefault();
          const { bytes, problem } = entry();
          if (problem === undefined) void save.run(bytes ?? null);
        }}
        noValidate
      >
        <QuotaField value={quota} onInput={quota.set} error={() => entry().problem ?? refused()} hint={QUOTA_HINT} />
        <p class="muted small">A tenant above its limit keeps its mail but receives none until there is room again.</p>
        <Problem of={() => (refused() ? undefined : save.error())} />
        <div class="row end">
          <Button onClick={onClose}>Cancel</Button>
          <Button
            type="submit"
            variant="primary"
            busy={save.isBusy}
            disabled={() => quota().trim() === stored || entry().problem !== undefined}
          >
            Save
          </Button>
        </div>
      </form>
    </Dialog>
  );
}

const isActive = (tenant: Tenant) => tenant.status === 'active';

export default function Tenants() {
  pageTitle('Tenants');
  const { setTenantId, tenantId, refreshTenants } = useApp();
  const list = loaded(() => api.tenants());
  const toggling = state<Tenant | null>(null);
  const renaming = state<Tenant | null>(null);
  const limiting = state<Tenant | null>(null);
  const message = state('');

  const done = (text: string, select?: string) => {
    message.set(text);
    list.reload();
    void refreshTenants(select).catch(() => {});
  };
  const row = (t: Tenant) => (
    <tr>
      <th scope="row">
        {t.name} {() => t.id === tenantId() && <span class="muted small">(selected)</span>}
      </th>
      <td>
        <code>{t.id}</code>
      </td>
      <td>
        <StatusChip status={t.status === 'suspended' ? 'deferred' : t.status} label={t.status} />
      </td>
      <td>{t.quotaBytes ? formatBytes(t.quotaBytes) : 'None'}</td>
      <td>{formatDateTime(t.createdAt)}</td>
      <td>
        <div class="row">
          <Button class="btn-small" onClick={() => setTenantId(t.id)} disabled={() => t.id === tenantId()} aria-label={`Act on ${t.name}`}>
            Act on
          </Button>
          <Button class="btn-small" onClick={() => renaming.set(t)} aria-label={`Rename ${t.name}`}>
            Rename
          </Button>
          <Button class="btn-small" onClick={() => limiting.set(t)} aria-label={`Storage limit of ${t.name}`}>
            Storage limit
          </Button>
          <Button
            class="btn-small"
            variant={isActive(t) ? 'danger' : 'default'}
            onClick={() => toggling.set(t)}
            aria-label={`${isActive(t) ? 'Suspend' : 'Activate'} ${t.name}`}
          >
            {isActive(t) ? 'Suspend' : 'Activate'}
          </Button>
        </div>
      </td>
    </tr>
  );

  return (
    <>
      <PageHeader title="Tenants" subtitle="Each tenant has its own domains, keys, webhooks and suppressions. Use the picker in the header to act on one." />
      <DoneNote of={message} />
      <WhenLoaded of={list}>
        {(tenants) => (
          <Card title="All tenants">
            <Listed items={tenants} empty={() => <EmptyState title="No tenants yet">Create the first tenant below.</EmptyState>}>
              {() => (
                <Table caption="Tenants" columns={['Name', 'Id', 'Status', 'Storage limit', 'Created', 'Actions']}>
                  <Each of={tenants} by={(tenant) => tenant.id}>
                    {(tenant) => () => row(tenant())}
                  </Each>
                </Table>
              )}
            </Listed>
          </Card>
        )}
      </WhenLoaded>

      <CreateTenant onCreated={(t) => done(`Tenant ${t.name} created.`, tenantId() ? undefined : t.id)} />

      <Confirmation
        about={toggling}
        title={(t) => (isActive(t) ? `Suspend ${t.name}?` : `Activate ${t.name}?`)}
        confirmLabel={(t) => (isActive(t) ? 'Suspend' : 'Activate')}
        danger={isActive}
        act={(t) => api.updateTenant(t.id, { status: isActive(t) ? 'suspended' : 'active' })}
        onDone={(t) => done(`${t.name} is now ${isActive(t) ? 'suspended' : 'active'}.`)}
      >
        {(t) => (
          <p>
            {isActive(t)
              ? 'A suspended tenant cannot send mail or use its API keys. Its data is kept and you can activate it again.'
              : 'The tenant can send mail and use its API keys again.'}
          </p>
        )}
      </Confirmation>
      {() => {
        const tenant = limiting();
        if (!tenant) return null;
        const saved = (t: Tenant) => {
          limiting.set(null);
          done(t.quotaBytes ? `${t.name} may use ${formatBytes(t.quotaBytes)} now.` : `${t.name} has no storage limit now.`);
        };
        return <QuotaDialog tenant={tenant} onClose={() => limiting.set(null)} onSaved={saved} />;
      }}
      {() => {
        const tenant = renaming();
        if (!tenant) return null;
        const saved = (t: Tenant) => {
          renaming.set(null);
          done(`Renamed to ${t.name}.`);
        };
        return <RenameDialog tenant={tenant} onClose={() => renaming.set(null)} onSaved={saved} />;
      }}
    </>
  );
}
