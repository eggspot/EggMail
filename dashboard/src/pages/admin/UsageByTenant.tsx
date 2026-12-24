import { api } from '../../api/endpoints';
import { UsedStorage } from '../../components/UsedStorage';
import { Card, EmptyState, ErrorNotice, LoadMore, Loading, PageHeader } from '../../components/ui';
import { formatBytes, formatNumber } from '../../lib/format';
import { useDocumentTitle, usePages } from '../../lib/hooks';

export default function UsageByTenant(_props: Record<string, unknown>) {
  useDocumentTitle('Storage by tenant');
  const list = usePages((cursor) => api.usageOfTenants(cursor), []);
  return (
    <>
      <PageHeader title="Storage by tenant" subtitle="What the mail of every tenant takes. Set a limit on the Tenants page." />
      {list.loading && !list.items && <Loading />}
      {list.error !== undefined && <ErrorNotice error={list.error} onRetry={list.reload} />}
      {list.items && (
        <Card title="All tenants">
          {list.items.length === 0 && <EmptyState title="No tenants yet" action={<a href="/admin/tenants">Open the tenants page</a>} />}
          {list.items.length > 0 && (
            <div class="table-wrap">
              <table>
                <caption class="sr-only">Storage used by tenant</caption>
                <thead>
                  <tr>
                    <th scope="col">Tenant</th>
                    <th scope="col" class="num">
                      Mailboxes
                    </th>
                    <th scope="col">Mail in mailboxes</th>
                    <th scope="col" class="num">
                      Received mail of routes
                    </th>
                    <th scope="col" class="num">
                      Message history
                    </th>
                    <th scope="col" class="num">
                      Together
                    </th>
                  </tr>
                </thead>
                <tbody>
                  {list.items.map((usage) => (
                    <tr key={usage.tenantId}>
                      <th scope="row">{usage.name}</th>
                      <td class="num">{formatNumber(usage.mailboxCount)}</td>
                      <td>
                        <UsedStorage used={usage.mailboxBytes} quota={usage.quotaBytes} of={usage.name} />
                      </td>
                      <td class="num">{formatBytes(usage.inboundBytes)}</td>
                      <td class="num">{formatBytes(usage.historyBytes)}</td>
                      <td class="num">{formatBytes(usage.totalBytes)}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}
          {list.more.error !== undefined && <ErrorNotice error={list.more.error} />}
          <LoadMore hasMore={list.hasMore} busy={list.more.busy} onClick={() => void list.more.run()} />
        </Card>
      )}
    </>
  );
}
