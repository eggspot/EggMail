import { Each } from 'eggmail-ui';
import { api } from '../../api/endpoints';
import { UsedStorage } from '../../components/UsedStorage';
import { Card, EmptyState, PageHeader, PagedList, Table, numeric } from '../../components/ui';
import { formatBytes, formatNumber } from '../../lib/format';
import { loadedPages, pageTitle } from '../../lib/hooks';

const COLUMNS = [
  'Tenant',
  numeric('Mailboxes'),
  'Mail in mailboxes',
  numeric('Received mail of routes'),
  numeric('Message history'),
  numeric('Together'),
];

export default function UsageByTenant() {
  pageTitle('Storage by tenant');
  const list = loadedPages((cursor) => api.usageOfTenants(cursor));
  const empty = () => <EmptyState title="No tenants yet" action={<a href="/admin/tenants">Open the tenants page</a>} />;
  return (
    <>
      <PageHeader title="Storage by tenant" subtitle="What the mail of every tenant takes. Set a limit on the Tenants page." />
      <Card title="All tenants">
        <PagedList of={list} empty={empty}>
          {(items) => (
            <Table caption="Storage used by tenant" columns={COLUMNS}>
              <Each of={items} by={(usage) => usage.tenantId}>
                {(shown) => () => {
                  const usage = shown();
                  return (
                    <tr>
                      <th scope="row">{usage.name}</th>
                      <td class="num">{formatNumber(usage.mailboxCount)}</td>
                      <td>
                        <UsedStorage used={usage.mailboxBytes} quota={usage.quotaBytes} of={usage.name} />
                      </td>
                      <td class="num">{formatBytes(usage.inboundBytes)}</td>
                      <td class="num">{formatBytes(usage.historyBytes)}</td>
                      <td class="num">{formatBytes(usage.totalBytes)}</td>
                    </tr>
                  );
                }}
              </Each>
            </Table>
          )}
        </PagedList>
      </Card>
    </>
  );
}
