import { Show, action, derived, effect, loaded, state, untracked } from 'eggmail-ui';
import type { Child, Live } from 'eggmail-ui';
import { api } from '../api/endpoints';
import { ApiError } from '../api/client';
import { friendlyMessage, isCode } from '../api/errorMessages';
import { Icon } from '../../../web-shared/components/Icon';
import { DnsHints, DnsRecordsTable, DomainStatusChip, ZoneFileBlock, recordProgress } from '../components/DnsRecordsTable';
import { DomainStateBanner } from '../components/DomainStateBanner';
import type { DkimKeyInfo, Domain, DomainRecords } from '../api/types';
import {
  Button,
  Card,
  Chip,
  CodeValue,
  Confirmation,
  CopyButton,
  EmptyState,
  ErrorNotice,
  KeyValue,
  Loading,
  Notice,
  PageHeader,
  Problem,
  Table,
} from '../components/ui';
import { formatDateTime, formatRelative } from '../lib/format';
import { cooldown, pageTitle, poll } from '../lib/hooks';
import { useApp } from '../state/app';

const VERIFY_COOLDOWN_SECONDS = 30;
const FOLLOW_MS = 30_000;

export default function DomainDetail({ id }: { id: string }) {
  const known = loaded(() => api.domain(id));
  pageTitle(() => known.data()?.name ?? 'Domain');
  const status = derived(() => known.data()?.status);

  poll(
    async () => {
      try {
        known.setData(await api.domain(id));
      } catch {
      }
    },
    FOLLOW_MS,
    derived(() => status() === 'pending' || status() === 'verifying'),
  );

  const waiting = () => (): Child => {
    const error = known.error();
    if (error === undefined) return <Loading />;
    if (!isCode(error, 'not_found')) return <ErrorNotice error={error} onRetry={known.reload} />;
    return (
      <EmptyState title="Domain not found" action={<a href="/domains">Back to domains</a>}>
        <p>This domain does not exist or was deleted.</p>
      </EmptyState>
    );
  };
  return (
    <Show when={known.data} otherwise={waiting}>
      {(domain) => <DomainPage domain={domain} problem={known.error} onReload={known.reload} onChanged={known.setData} />}
    </Show>
  );
}

interface DomainPageProps {
  domain: Live<Domain>;
  problem: Live<unknown>;
  onReload: () => void;
  onChanged: (domain: Domain) => void;
}

function DomainPage({ domain, problem, onReload, onChanged }: DomainPageProps) {
  const { capabilities } = useApp();
  const { id, name } = domain();
  const recordsVersion = derived(() => {
    const { lastCheckedAt, dkimKeys, dkim, status } = domain();
    return [lastCheckedAt, dkimKeys?.length, dkim?.selector, status].join();
  });
  const publishing = loaded(() => {
    recordsVersion();
    return api.domainRecords(id);
  });

  const wait = cooldown();
  const isWaiting = derived(() => wait.remaining() > 0);
  const announce = state('');
  const verifyNote = state<string | null>(null);
  let wasWaiting = false;
  effect(() => {
    if (!isWaiting() && wasWaiting) announce.set('You can check again.');
    wasWaiting = isWaiting();
  });

  const verify = action(async () => {
    try {
      onChanged(await api.verifyDomain(id));
      verifyNote.set(null);
      announce.set('DNS check finished.');
      wait.start(VERIFY_COOLDOWN_SECONDS);
    } catch (e) {
      if (!isCode(e, 'rate_limited')) throw e;
      wait.start((e as ApiError).retryAfter ?? VERIFY_COOLDOWN_SECONDS);
      verifyNote.set(friendlyMessage(e));
      announce.set('Checking is rate limited.');
    }
  });
  const receives = derived(() => capabilities()?.inbound?.enabled === true);

  return (
    <>
      <PageHeader
        title={name}
        parent={{ href: '/domains', label: 'Domains' }}
        mark={
          <>
            {() => <DomainStatusChip status={domain().status} />}
            {() => domain().sendingPaused && <Chip tone="bad">Sending paused</Chip>}
          </>
        }
        subtitle={() => {
          const { lastCheckedAt } = domain();
          return lastCheckedAt ? `Checked ${formatRelative(lastCheckedAt)}.` : 'Not checked yet.';
        }}
        actions={
          <Button variant="primary" icon="refresh" onClick={() => void verify.run()} busy={verify.isBusy} disabled={isWaiting}>
            {() => (isWaiting() ? `Check again in ${wait.remaining()} s` : 'Check DNS')}
          </Button>
        }
      />
      <span class="sr-only" role="status" aria-live="polite">
        {announce}
      </span>
      {() => verifyNote() && <Notice tone="warn">{verifyNote()}</Notice>}
      <Problem of={verify.error} />
      <Problem of={problem} onRetry={onReload} />

      {() => <DomainStateBanner domain={domain()} />}

      <Card title="Setup" id="setup">
        {() => <Readiness domain={domain()} />}
        {() => <Verification domain={domain()} />}
        <p class="hint">
          Publish the records below at your DNS provider, then choose Check DNS. One check every 30 seconds; EggMail also checks by itself. The recommended records
          never block sending, they improve delivery.
        </p>
      </Card>

      <div class="grid-cards">
        <Show when={receives}>
          {() => (
            <a class="card stat span-4" href={`/domains/${id}/inbound`}>
              <span class="stat-label">
                <Icon name="inbox" size="sm" /> Inbound mail
              </span>
              <span class="stat-hint">What happens to mail sent to {name}</span>
            </a>
          )}
        </Show>
        <a class="card stat span-4" href={`/domains/${id}/dmarc`}>
          <span class="stat-label">
            <Icon name="chart" size="sm" /> DMARC reports
          </span>
          <span class="stat-hint">Who sends mail with the name {name}</span>
        </a>
      </div>

      <Card title="DNS records">{() => <DnsRecordsTable records={domain().records} />}</Card>

      {() => {
        const records = publishing.data();
        return records && <Publishing records={records} />;
      }}
      <DnsHints />

      <DkimCard domain={domain} onChanged={onChanged} />
    </>
  );
}

function Readiness({ domain }: { domain: Domain }) {
  const progress = recordProgress(domain.records);
  return (
    <div class="readiness">
      <div class="readiness-state" data-testid="ready-state">
        {domain.readyToSend ? <Chip tone="ok">Ready to send</Chip> : <Chip tone="warn">Not ready to send</Chip>}
      </div>
      <p class="small" data-testid="record-progress">
        Required records: {progress.requiredOk} of {progress.requiredTotal} published.
        {progress.recommendedTotal > 0 && ` Recommended records: ${progress.recommendedOk} of ${progress.recommendedTotal} published.`}
      </p>
    </div>
  );
}

function Verification({ domain }: { domain: Domain }) {
  const { lastCheckedAt, nextCheckAt, lastError } = domain;
  const timeOf = (at: string) => `${formatDateTime(at)} (${formatRelative(at)})`;
  return (
    <KeyValue
      items={[
        ['Last checked', lastCheckedAt ? timeOf(lastCheckedAt) : 'Not checked yet'],
        ['Next check', nextCheckAt ? timeOf(nextCheckAt) : '-'],
        ['Last error', lastError ?? 'None'],
      ]}
    />
  );
}

function Publishing({ records: { zoneFile, mtaStsPolicy } }: { records: DomainRecords }) {
  return (
    <>
      <Card title="Zone file">
        <ZoneFileBlock text={zoneFile} />
      </Card>
      {mtaStsPolicy && (
        <Card title="MTA-STS policy file">
          <p>
            EggMail serves this file itself at <code data-testid="mta-sts-url">{mtaStsPolicy.url}</code>. The name <code>{mtaStsPolicy.host}</code> must point at this server
            (the MTA-STS host record above), and the HTTPS certificate the server presents must cover it.
          </p>
          <div class="row between">
            <span class="label">Served policy</span>
            <CopyButton text={mtaStsPolicy.content} what="MTA-STS policy" />
          </div>
          <pre class="zone-file" data-testid="mta-sts-policy" tabIndex={0}>
            {mtaStsPolicy.content}
          </pre>
        </Card>
      )}
    </>
  );
}

function keyState(key: DkimKeyInfo): Child {
  if (key.active) return <Chip tone="ok">Signing</Chip>;
  return key.retiredAt ? <Chip tone="neutral">Retired</Chip> : <Chip tone="info">Waiting for DNS</Chip>;
}

function DkimCard({ domain, onChanged }: { domain: Live<Domain>; onChanged: (domain: Domain) => void }) {
  const rotating = state<Domain | null>(null);
  const cancelling = state<Domain | null>(null);
  const hasPending = derived(() => domain().dkimKeys?.some((key) => !key.active && !key.retiredAt) ?? false);
  return (
    <Card
      title="DKIM key"
      actions={
        <>
          {() => hasPending() && <Button onClick={() => cancelling.set(untracked(domain))}>Cancel pending rotation</Button>}
          <Button onClick={() => rotating.set(domain())}>Rotate DKIM key</Button>
        </>
      }
    >
      {() => <DkimKeys domain={domain()} />}
      <Confirmation
        about={cancelling}
        title={() => 'Cancel the pending key rotation?'}
        confirmLabel="Cancel rotation"
        act={async ({ id }) => onChanged(await api.cancelDkimRotation(id))}
      >
        {() => (
          <p>The new key is deleted and its DNS record is no longer needed. The current key keeps signing. Selector names are never reused, so a later rotation uses a new name.</p>
        )}
      </Confirmation>
      <Confirmation
        about={rotating}
        title={() => 'Rotate the DKIM key?'}
        confirmLabel="Rotate key"
        danger={false}
        act={async ({ id }) => onChanged(await api.rotateDkim(id))}
      >
        {() => (
          <>
            <p>
              This publishes a new selector (N+1) with a new key. The current selector stays valid for at least 7 days so mail already signed keeps verifying.
            </p>
            <p>Add the new DNS record shown in the table before mail starts to be signed with the new selector. Selector names are never reused.</p>
          </>
        )}
      </Confirmation>
    </Card>
  );
}

function DkimKeys({ domain }: { domain: Domain }) {
  const keys = domain.dkimKeys?.length ? domain.dkimKeys : [domain.dkim];
  const signing = keys.find((key) => key.active) ?? domain.dkim;
  const pending = domain.dkimKeys?.filter((key) => !key.active && !key.retiredAt) ?? [];
  return (
    <>
      <KeyValue
        items={[
          ['Selector', <code>{signing.selector}</code>],
          ['Active', signing.active ? 'Yes' : 'No'],
          ['Created', formatDateTime(signing.createdAt)],
        ]}
      />
      {pending.length > 0 && (
        <Notice tone="info" title="Key rotation pending">
          <p>
            The new selector {pending.map((key) => key.selector).join(', ')} is published as advice but does not sign yet: the current key keeps signing until the new record is found in DNS. You can cancel the
            rotation while it is pending; the unused key is deleted.
          </p>
        </Notice>
      )}
      <div class="stack">
        <span class="label">Public key (RSA-2048)</span>
        <CodeValue text={signing.publicKey} what="DKIM public key" testId="dkim-public-key" />
      </div>
      {keys.length > 1 && (
        <Table caption="All DKIM keys of this domain" columns={['Selector', 'State', 'Created', 'Retired']}>
          {keys.map((key) => (
            <tr>
              <th scope="row">
                <code>{key.selector}</code>
              </th>
              <td>{keyState(key)}</td>
              <td>{formatDateTime(key.createdAt)}</td>
              <td>{key.retiredAt ? formatDateTime(key.retiredAt) : '-'}</td>
            </tr>
          ))}
        </Table>
      )}
    </>
  );
}
