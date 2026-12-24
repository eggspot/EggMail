import { api } from '../api/endpoints';
import type { DailyUsage, DomainUsage } from '../api/types';
import { MailboxStatusChip } from './Mailboxes';
import { Counter } from '../components/Counter';
import { UsedStorage } from '../components/UsedStorage';
import { BarChart } from '../components/charts/BarChart';
import type { Series } from '../components/charts/BarChart';
import { Card, EmptyState, ErrorNotice, LoadMore, Loading, PageHeader } from '../components/ui';
import { formatBytes, formatNumber, niceBytes } from '../lib/format';
import { useApi, useDocumentTitle, usePages } from '../lib/hooks';

const SERIES: Series[] = [{ key: 'total', name: 'Storage used', tone: 'other' }];
const SIZES_WIDTH = 68;

function UsageOverTime({ days }: { days: DailyUsage[] }) {
  if (!days.length) return <p class="muted">The first figure appears after the first full day (UTC).</p>;
  const latest = days[days.length - 1];
  return (
    <BarChart
      bars={days.map(({ day, totalBytes }) => ({ period: day, values: [totalBytes] }))}
      series={SERIES}
      granularity="day"
      title="Storage used at the end of each day"
      summary={`Storage used at the end of each day: ${formatBytes(latest.totalBytes)} on ${latest.day}, ${formatBytes(days[0].totalBytes)} on ${days[0].day}.`}
      format={formatBytes}
      describe={([bytes]) => formatBytes(bytes)}
      scaleTo={niceBytes}
      axisWidth={SIZES_WIDTH}
    />
  );
}

function DomainTable({ domains }: { domains: DomainUsage[] }) {
  return (
    <div class="table-wrap">
      <table>
        <caption class="sr-only">Storage used by domain</caption>
        <thead>
          <tr>
            <th scope="col">Domain</th>
            <th scope="col" class="num">
              Mailboxes
            </th>
            <th scope="col" class="num">
              Mail in mailboxes
            </th>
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
          {domains.map((usage) => (
            <tr key={usage.domainId ?? 'none'}>
              <th scope="row">{usage.domain ?? <span class="muted">Deleted domains</span>}</th>
              <td class="num">{formatNumber(usage.mailboxCount)}</td>
              <td class="num">{formatBytes(usage.mailboxBytes)}</td>
              <td class="num">{formatBytes(usage.inboundBytes)}</td>
              <td class="num">{formatBytes(usage.historyBytes)}</td>
              <td class="num">{formatBytes(usage.totalBytes)}</td>
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}

function MailboxesCard() {
  const list = usePages((cursor) => api.usageOfMailboxes(cursor), []);
  return (
    <Card title="By mailbox">
      {list.loading && !list.items && <Loading />}
      {list.error !== undefined && <ErrorNotice error={list.error} onRetry={list.reload} />}
      {list.items?.length === 0 && <EmptyState title="No mailboxes yet" action={<a href="/mailboxes">Open the mailboxes page</a>} />}
      {!!list.items?.length && (
        <div class="table-wrap">
          <table>
            <caption class="sr-only">Storage used by mailbox</caption>
            <thead>
              <tr>
                <th scope="col">Mailbox</th>
                <th scope="col">Status</th>
                <th scope="col" class="num">
                  Messages
                </th>
                <th scope="col">Used</th>
              </tr>
            </thead>
            <tbody>
              {list.items.map((usage) => (
                <tr key={usage.mailboxId}>
                  <th scope="row">
                    <a href={`/mailboxes/${usage.mailboxId}`}>{usage.address}</a>
                  </th>
                  <td>
                    <MailboxStatusChip status={usage.status} />
                  </td>
                  <td class="num">{formatNumber(usage.messageCount)}</td>
                  <td>
                    <UsedStorage used={usage.usedBytes} quota={usage.quotaBytes} of={usage.address} />
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
      {list.more.error !== undefined && <ErrorNotice error={list.more.error} />}
      <LoadMore hasMore={list.hasMore} busy={list.more.busy} onClick={() => void list.more.run()} />
    </Card>
  );
}

export default function Usage(_props: Record<string, unknown>) {
  useDocumentTitle('Storage use');
  const usage = useApi(() => api.usage(), []);
  const daily = useApi(() => api.dailyUsage(), []);
  return (
    <>
      <PageHeader title="Storage use" subtitle="What the mail of this tenant takes. Database indexes and backups are not counted." />
      {usage.loading && !usage.data && <Loading />}
      {usage.error !== undefined && <ErrorNotice error={usage.error} onRetry={usage.reload} />}
      {usage.data && (
        <>
          <section aria-label="Summary" class="grid-tight stats-summary">
            <Counter label="Together" value={formatBytes(usage.data.totalBytes)} />
            <Counter label="Mail in mailboxes" value={formatBytes(usage.data.mailboxBytes)} />
            <Counter label="Received mail of routes" value={formatBytes(usage.data.inboundBytes)} />
            <Counter label="Message history" value={formatBytes(usage.data.historyBytes)} hint="Counted once an hour" />
            <Counter label="Mailboxes" value={formatNumber(usage.data.mailboxCount)} />
            <Counter label="Messages in mailboxes" value={formatNumber(usage.data.messageCount)} />
          </section>
          <Card title="Limit of this tenant">
            <UsedStorage used={usage.data.mailboxBytes} quota={usage.data.quotaBytes} of="all mailboxes" />
            <p class="muted small">The limit covers the mail in all mailboxes together. Only an administrator can change it.</p>
          </Card>
        </>
      )}
      <Card title="Last 30 days">
        {daily.loading && !daily.data && <Loading />}
        {daily.error !== undefined && <ErrorNotice error={daily.error} onRetry={daily.reload} />}
        {daily.data && <UsageOverTime days={daily.data} />}
      </Card>
      {!!usage.data?.domains.length && (
        <Card title="By domain">
          <DomainTable domains={usage.data.domains} />
        </Card>
      )}
      <MailboxesCard />
    </>
  );
}
