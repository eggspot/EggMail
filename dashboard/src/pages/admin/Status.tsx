import { action, loaded, state } from 'eggmail-ui';
import type { Child } from 'eggmail-ui';
import { api } from '../../api/endpoints';
import type { AdminStatus, MaintenanceStatus } from '../../api/types';
import { CertificateExpiry } from '../../components/CertificateExpiry';
import { PressureIndicators } from '../../components/PressureIndicators';
import {
  Button,
  Card,
  Chip,
  DoneNote,
  ErrorNotice,
  KeyValue,
  Loading,
  PageHeader,
  Problem,
  StatusChip,
  Table,
  numeric,
} from '../../components/ui';
import { formatDateTime, formatDuration, formatNumber, formatRelative } from '../../lib/format';
import { pageTitle, poll } from '../../lib/hooks';
import { stateLabel } from '../../lib/switchFlow';

const REFRESH_MS = 10_000;
const FOLLOW_MS = 2_000;

function formatUptime(seconds: number | undefined): string {
  if (seconds === undefined) return '-';
  const d = Math.floor(seconds / 86400);
  const h = Math.floor((seconds % 86400) / 3600);
  const m = Math.floor((seconds % 3600) / 60);
  return d ? `${d} d ${h} h` : h ? `${h} h ${m} min` : `${m} min`;
}

export default function Status() {
  pageTitle('Server status');
  const status = loaded(() => api.adminStatus());
  const job = loaded(() => api.maintenance());
  const outcome = state('');

  poll(status.reload, REFRESH_MS);
  poll(job.reload, FOLLOW_MS, () => job.data()?.running === true);
  const maintenance = action(async () => {
    outcome.set('');
    const started = await api.runMaintenance();
    outcome.set(started?.status === 'running' ? 'Maintenance is already running.' : 'Maintenance run started.');
    status.reload();
    job.reload();
  });

  return (
    <>
      <PageHeader
        title="Server status"
        subtitle="Refreshes every 10 seconds."
        actions={
          <>
            <Button onClick={status.reload}>Refresh</Button>
            <Button onClick={() => void maintenance.run()} busy={maintenance.isBusy}>
              Run maintenance now
            </Button>
          </>
        }
      />
      <DoneNote of={outcome} />
      <Problem of={maintenance.error} title="Maintenance could not be started" />
      {() => {
        const s = status.data();
        if (s) return <ServerParts s={s} />;
        return status.error() === undefined ? <Loading /> : <ErrorNotice error={status.error()} onRetry={status.reload} />;
      }}
      {() =>
        status.data() !== undefined && (
          <Card title="Maintenance">
            {() => {
              const known = job.data();
              if (known) return <Maintenance job={known} />;
              if (job.error() === undefined) return <Loading />;
              return <ErrorNotice error={job.error()} onRetry={job.reload} title="The maintenance report could not be loaded" />;
            }}
          </Card>
        )
      }
    </>
  );
}

function ServerParts({ s }: { s: AdminStatus }) {
  return (
    <>
      <Card title="Server">
        <KeyValue
          items={[
            ['Version', s.version],
            ['Storage backend (informational)', s.backend],
            ['History mode', s.historyMode],
            ['Uptime', formatUptime(s.uptimeSeconds)],
            [
              'Storage switch',
              <>
                <Chip tone={s.switch.state === 'none' ? 'neutral' : 'info'}>{stateLabel(s.switch.state)}</Chip> <a href="/admin/storage">Open the storage switch</a>
              </>,
            ],
          ]}
        />
      </Card>

      <Card title="Queue">
        <div class="grid-tight">
          <div class="stat">
            <div class="stat-value">{formatNumber(s.queue.depth)}</div>
            <div class="stat-label">Queued messages</div>
          </div>
          <div class="stat">
            <div class="stat-value">{formatNumber(s.queue.deferred)}</div>
            <div class="stat-label">Deferred</div>
          </div>
          <div class="stat">
            <div class="stat-value">{s.queue.oldestDueAt ? formatRelative(s.queue.oldestDueAt) : '-'}</div>
            <div class="stat-label">Oldest due</div>
          </div>
        </div>
      </Card>

      <Card title="Storage health">
        <p>
          <StatusChip status={s.storage.healthy ? 'ok' : 'failed'} label={s.storage.healthy ? 'healthy' : 'unhealthy'} /> {s.storage.detail}
        </p>
        {s.storage.warnings.length > 0 ? (
          <ul>
            {s.storage.warnings.map((w) => (
              <li>
                <Chip tone="warn">{w.code}</Chip> {w.message}
              </li>
            ))}
          </ul>
        ) : (
          <p class="muted">No storage warnings.</p>
        )}
      </Card>

      <Card title="Certificates">
        {s.certificates.length === 0 ? (
          <p class="muted">
            No certificates are loaded. <a href="/admin/certificates">Manage certificates</a>
          </p>
        ) : (
          <Table caption="Certificate expiry" columns={['Subject', 'Source', 'Not after', 'Expiry']}>
            {s.certificates.map((c) => (
              <tr>
                <th scope="row">{c.subject}</th>
                <td>{c.source}</td>
                <td>{formatDateTime(c.notAfter)}</td>
                <td>
                  <CertificateExpiry notAfter={c.notAfter} />
                </td>
              </tr>
            ))}
          </Table>
        )}
      </Card>

      <PressureIndicators pressure={s.pressure} />
    </>
  );
}

function Maintenance({ job }: { job: MaintenanceStatus }): Child {
  const { running, startedAt, finishedAt, error, reports } = job;
  if (running) {
    return (
      <p role="status">
        <Chip tone="info">running</Chip> Started {startedAt ? formatRelative(startedAt) : 'just now'}.
      </p>
    );
  }
  if (!finishedAt) {
    return <p class="muted">No maintenance run since the server started. Retention and cleanup jobs also run on their own schedule.</p>;
  }
  return (
    <>
      <p>
        {error ? <Chip tone="bad">failed</Chip> : <Chip tone="ok">finished</Chip>} Last run finished {formatDateTime(finishedAt)} ({formatRelative(finishedAt)}).
        {error && ` ${error}`}
      </p>
      {reports.length > 0 && (
        <Table caption="Maintenance jobs of the last run" columns={['Job', numeric('Rows affected'), numeric('Duration'), 'Detail']}>
          {reports.map((report) => (
            <tr>
              <th scope="row">{report.job}</th>
              <td class="num">{formatNumber(report.rowsAffected)}</td>
              <td class="num">{formatDuration(report.durationMs)}</td>
              <td class="wrap">{report.detail ?? '-'}</td>
            </tr>
          ))}
        </Table>
      )}
    </>
  );
}
