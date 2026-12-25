import { Each, derived, loaded } from 'eggmail-ui';
import { api } from '../api/endpoints';
import type { DailyUsage, DomainUsage, TenantUsage } from '../api/types';
import { MailboxStatusChip } from './Mailboxes';
import { Counter } from '../components/Counter';
import { UsedStorage } from '../components/UsedStorage';
import { BarChart } from '../components/charts/BarChart';
import type { Series } from '../components/charts/BarChart';
import { Card, EmptyState, PageHeader, PagedList, Table, WhenLoaded, numeric } from '../components/ui';
import { formatBytes, formatNumber, niceBytes } from '../lib/format';
import { loadedPages, pageTitle } from '../lib/hooks';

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

const DOMAIN_COLUMNS = [
  'Domain',
  ...['Mailboxes', 'Mail in mailboxes', 'Received mail of routes', 'Message history', 'Together'].map(numeric),
];

function DomainTable({ domains }: { domains: DomainUsage[] }) {
  return (
    <Table caption="Storage used by domain" columns={DOMAIN_COLUMNS}>
      {domains.map((usage) => (
        <tr>
          <th scope="row">{usage.domain ?? <span class="muted">Deleted domains</span>}</th>
          <td class="num">{formatNumber(usage.mailboxCount)}</td>
          <td class="num">{formatBytes(usage.mailboxBytes)}</td>
          <td class="num">{formatBytes(usage.inboundBytes)}</td>
          <td class="num">{formatBytes(usage.historyBytes)}</td>
          <td class="num">{formatBytes(usage.totalBytes)}</td>
        </tr>
      ))}
    </Table>
  );
}

function MailboxesCard() {
  const list = loadedPages((cursor) => api.usageOfMailboxes(cursor));
  const empty = () => <EmptyState icon="mailbox" title="No mailboxes yet" action={<a href="/mailboxes">Open the mailboxes page</a>} />;
  return (
    <Card title="By mailbox">
      <PagedList of={list} empty={empty}>
        {(items) => (
          <Table caption="Storage used by mailbox" columns={['Mailbox', 'Status', numeric('Messages'), 'Used']}>
            <Each of={items} by={(usage) => usage.mailboxId}>
              {(shown) => () => {
                const usage = shown();
                return (
                  <tr>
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
                );
              }}
            </Each>
          </Table>
        )}
      </PagedList>
    </Card>
  );
}

function Summary({ usage }: { usage: TenantUsage }) {
  return (
    <>
      <section aria-label="Summary" class="stat-row">
        <Counter label="Together" value={formatBytes(usage.totalBytes)} />
        <Counter label="Mail in mailboxes" value={formatBytes(usage.mailboxBytes)} />
        <Counter label="Received mail of routes" value={formatBytes(usage.inboundBytes)} />
        <Counter label="Message history" value={formatBytes(usage.historyBytes)} hint="Counted once an hour" />
        <Counter label="Mailboxes" value={formatNumber(usage.mailboxCount)} />
        <Counter label="Messages in mailboxes" value={formatNumber(usage.messageCount)} />
      </section>
      <Card title="Limit of the company">
        <UsedStorage used={usage.mailboxBytes} quota={usage.quotaBytes} of="all mailboxes" />
        <p class="muted small">The limit covers the mail in all mailboxes together. Only the operator of the server can change it.</p>
      </Card>
    </>
  );
}

export default function Usage() {
  pageTitle('Storage use');
  const usage = loaded(() => api.usage());
  const daily = loaded(() => api.dailyUsage());
  const domains = derived(() => usage.data()?.domains ?? []);
  return (
    <>
      <PageHeader title="Storage use" subtitle="What the mail of the company takes. Database indexes and backups are not counted." />
      <WhenLoaded of={usage}>{(figures) => () => <Summary usage={figures()} />}</WhenLoaded>
      <Card title="Last 30 days">
        <WhenLoaded of={daily}>{(days) => () => <UsageOverTime days={days()} />}</WhenLoaded>
      </Card>
      {() =>
        domains().length > 0 && (
          <Card title="By domain">
            <DomainTable domains={domains()} />
          </Card>
        )
      }
      <MailboxesCard />
    </>
  );
}
