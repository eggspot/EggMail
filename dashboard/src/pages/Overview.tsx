import { derived, loaded, state } from 'eggmail-ui';
import { api } from '../api/endpoints';
import type { AdminStatus, RecentEvent } from '../api/types';
import { Counter } from '../components/Counter';
import { StackedBarChart } from '../components/charts/StackedBarChart';
import { isPoolPressure } from '../components/PressureIndicators';
import { Card, Chip, KeyValue, Loading, Notice, PageHeader, Problem, StatusChip, Table } from '../components/ui';
import { formatDateTime, formatNumber, formatPercent, formatRelative } from '../lib/format';
import { pageTitle, poll } from '../lib/hooks';
import { bucketRows, totalsOf } from '../lib/messages';
import { useApp } from '../state/app';

const DAY = 86_400_000;
const REFRESH_MS = 15_000;

function EventTable({ events }: { events: RecentEvent[] }) {
  if (!events.length) return <p class="muted">No events yet.</p>;
  const showsSending = events.some((e) => e.sendingDomain);
  const columns = ['Time', 'Event', 'Recipient domain', ...(showsSending ? ['Sending domain'] : [])];
  return (
    <Table caption="Recent delivery events, newest first" columns={columns}>
      {events.map((e) => (
        <tr>
          <td>
            <time dateTime={e.at} title={formatDateTime(e.at)}>
              {formatRelative(e.at)}
            </time>
          </td>
          <td>
            <StatusChip status={e.type} />
          </td>
          <td>{e.recipientDomain ?? '-'}</td>
          {showsSending && <td>{e.sendingDomain ?? '-'}</td>}
        </tr>
      ))}
    </Table>
  );
}

function RecentEvents() {
  const events = loaded(() => api.recentEvents(25));
  const updated = state<Date | null>(null);
  poll(() => {
    events.reload();
    updated.set(new Date());
  }, REFRESH_MS);
  const isWaiting = derived(() => events.data() === undefined && events.error() === undefined);
  return (
    <Card title="Recent events">
      <p class="muted small" aria-live="polite">
        The latest delivery events across your domains (no message content). Refreshes every 15 seconds
        {() => (updated() ? `; last refresh ${updated()?.toLocaleTimeString()}` : '')}.
      </p>
      <Problem of={events.error} onRetry={events.reload} />
      {() => isWaiting() && <Loading label="Loading recent events" />}
      {() => {
        updated();
        const list = events.data();
        return list && <EventTable events={list} />;
      }}
    </Card>
  );
}

function AdminPanel() {
  const status = loaded(() => api.adminStatus());
  return (
    <Card title="Server health" actions={<a href="/admin/status">Open status page</a>}>
      {() => {
        const known = status.data();
        if (known) return <ServerHealth s={known} />;
        if (status.error() === undefined) return <Loading label="Loading server status" />;
        return (
          <Notice tone="warn" title="Server status is unavailable">
            The admin status could not be loaded. The rest of this page is not affected.
          </Notice>
        );
      }}
    </Card>
  );
}

function ServerHealth({ s }: { s: AdminStatus }) {
  return (
    <>
      <KeyValue
        items={[
          ['Queue depth', formatNumber(s.queue.depth)],
          ['Deferred in queue', formatNumber(s.queue.deferred)],
          ['Oldest due', s.queue.oldestDueAt ? formatRelative(s.queue.oldestDueAt) : 'nothing waiting'],
          ['Storage', s.storage.healthy ? <Chip tone="ok">healthy</Chip> : <Chip tone="bad">unhealthy</Chip>],
          ['Backend (informational)', s.backend],
          ['Version', s.version],
        ]}
      />
      {s.storage.detail && <p class="muted small">{s.storage.detail}</p>}
      {s.pressure && (
        <div class="pressure" aria-label="Storage pressure indicators (advisory)">
          <h3>Storage pressure (advisory only)</h3>
          {isPoolPressure(s.pressure) ? (
            <>
              <KeyValue
                items={[
                  ['Samples with callers waiting for a connection', `${formatNumber(s.pressure.poolWaitingPercent ?? 0)}%`],
                  ['Connections in use', `${formatNumber(s.pressure.poolConnectionsInUse ?? 0)} / ${formatNumber(s.pressure.poolMaxSize ?? 0)}`],
                  ['Connection requests timed out', formatNumber(s.pressure.poolTimeouts ?? 0)],
                ]}
              />
              <p class="muted small">
                {s.pressure.advisory
                  ? 'The advisory thresholds are exceeded: requests are waiting for a free database connection. Consider a larger connection pool or more database capacity. '
                  : 'Below the advisory thresholds. '}
                EggMail changes nothing by itself.
              </p>
            </>
          ) : (
            <>
              <KeyValue
                items={[
                  ['Writer queue depth', formatNumber(s.pressure.writerQueueDepth ?? 0)],
                  ['Seconds over the queue threshold', formatNumber(s.pressure.writerQueueOverThresholdSeconds ?? 0)],
                  ['Commit latency p99', `${s.pressure.commitP99Ms ?? 0} ms`],
                ]}
              />
              <p class="muted small">
                {s.pressure.advisory
                  ? 'The advisory thresholds are exceeded. This is a hint that the storage backend may be becoming a constraint. '
                  : 'Below the advisory thresholds. '}
                EggMail never switches storage by itself; switching is always a manual, explicit action on the Storage switch page.
              </p>
            </>
          )}
        </div>
      )}
    </>
  );
}

export default function Overview() {
  pageTitle('Overview');
  const { isAdmin, capabilities } = useApp();
  const to = Date.now();
  const from = to - DAY;
  const stats = loaded(() =>
    api.stats({ from: new Date(from).toISOString(), to: new Date(to).toISOString(), granularity: 'hour' }),
  );
  const isWaiting = derived(() => stats.data() === undefined && stats.error() === undefined);
  const subtitle = derived(() => {
    const known = capabilities();
    if (!known) return 'Last 24 hours.';
    const history = known.history.mode === 'full' ? 'per-message' : 'statistics only';
    return `Last 24 hours. Storage backend: ${known.backend}, history: ${history}.`;
  });

  return (
    <>
      <PageHeader title="Overview" subtitle={subtitle} />
      <Problem of={stats.error} onRetry={stats.reload} />
      {() => isWaiting() && <Loading label="Loading statistics" />}
      {() => {
        const rows = stats.data();
        if (!rows) return null;
        const totals = totalsOf(rows);
        return (
          <>
            <section aria-label="Key counters" class="grid-tight stats-summary">
              <Counter label="Accepted" value={formatNumber(totals.accepted)} />
              <Counter label="Delivered" value={formatNumber(totals.delivered)} hint={`${formatPercent(totals.delivered, totals.accepted)} delivery rate`} />
              <Counter label="Deferred" value={formatNumber(totals.deferred)} hint={`${formatPercent(totals.deferred, totals.accepted)} of accepted`} />
              <Counter label="Bounced" value={formatNumber(totals.bounced)} hint={`${formatPercent(totals.bounced, totals.accepted)} bounce rate`} />
              <Counter label="Complaints" value={formatNumber(totals.complained)} />
              <Counter label="Suppressed" value={formatNumber(totals.suppressed)} />
            </section>
            <Card title="Last 24 hours" actions={<a href="/statistics">More statistics</a>}>
              <StackedBarChart data={bucketRows(rows, 'hour', from, to)} granularity="hour" title="Messages per hour, last 24 hours" />
            </Card>
          </>
        );
      }}
      {isAdmin() && <AdminPanel />}
      <RecentEvents />
    </>
  );
}
