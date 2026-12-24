import { derived, state } from 'eggmail-ui';
import { company } from '../../api/company';
import { AuditTable } from '../../components/AuditTable';
import { SelectField } from '../../components/SelectField';
import { Card, EmptyState, PageHeader, PagedList } from '../../components/ui';
import { loadedPages, pageTitle } from '../../lib/hooks';
import { useApp } from '../../state/app';

export default function PlatformAudit() {
  pageTitle('Audit log of the server');
  const { tenants } = useApp();
  const tenantId = state('');
  const list = loadedPages((cursor) => company.platformAudit({ tenantId: tenantId() || undefined, cursor }));
  const choices = derived(() => [{ value: '', label: 'Everything' }, ...tenants().map(({ id, name }) => ({ value: id, label: name }))]);
  return (
    <>
      <PageHeader title="Audit log of the server" subtitle="Changes in every tenant and to the server itself." />
      <Card title="Entries">
        <div class="form-grid">
          <SelectField label="Tenant" value={tenantId} onChange={tenantId.set} choices={choices} />
        </div>
        <PagedList of={list} empty={() => <EmptyState title="Nothing yet" />}>
          {(items) => <AuditTable entries={items} />}
        </PagedList>
      </Card>
    </>
  );
}
