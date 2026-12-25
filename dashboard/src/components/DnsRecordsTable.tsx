import type { DnsRecord, DomainStatus, RecordStatus } from '../api/types';
import { Chip, CodeValue, CopyButton, Notice, Table } from './ui';
import type { Tone } from './ui';

const RECORD_LABEL: Record<RecordStatus, string> = { ok: 'OK', missing: 'Missing', invalid: 'Invalid', mismatch: 'Mismatch', pending: 'Pending' };
const RECORD_TONE: Record<RecordStatus, Tone> = { ok: 'ok', missing: 'bad', invalid: 'bad', mismatch: 'bad', pending: 'info' };
const RECORD_HELP: Record<RecordStatus, string> = {
  ok: 'Found in DNS as expected.',
  missing: 'Nothing of this kind was found at this name.',
  invalid: 'A record exists but it is malformed, or there are several where only one is allowed.',
  mismatch: 'A record exists but it does not have the expected value.',
  pending: 'Not looked up yet.',
};
export const PURPOSE_LABEL: Record<string, string> = {
  dkim: 'DKIM',
  dkim_ed25519: 'DKIM (Ed25519)',
  return_path: 'Return-path',
  spf: 'SPF',
  dmarc: 'DMARC',
  bounce_mx: 'Bounce MX',
  tls_rpt: 'TLS-RPT',
  mta_sts: 'MTA-STS',
  mta_sts_host: 'MTA-STS host',
  ptr: 'Reverse DNS',
  inbound_mx: 'Inbound MX',
  imaps_srv: 'Mail apps (IMAP)',
  autodiscover_srv: 'Outlook setup',
  caldavs_srv: 'Calendars',
  carddavs_srv: 'Contacts',
  submissions_srv: 'Mail apps (sending)',
};

const PURPOSE_ABOUT: Record<string, string> = {
  dkim: 'The signature on every message',
  dkim_ed25519: 'A second, shorter signature',
  return_path: 'Where failed mail comes back',
  spf: 'Which servers may send for you',
  dmarc: 'What others do with mail that fails',
  bounce_mx: 'Where failed mail comes back',
  tls_rpt: 'Reports about failed encryption',
  mta_sts: 'Others must use encryption',
  mta_sts_host: 'Where others read that rule',
  ptr: 'The name of the sending address',
  inbound_mx: 'Where mail for you arrives',
  imaps_srv: 'Mail apps find this server',
  autodiscover_srv: 'Outlook finds this server',
  caldavs_srv: 'Calendar apps find this server',
  carddavs_srv: 'Contact apps find this server',
  submissions_srv: 'Mail apps find where to send',
};

export function RecordStatusChip({ status }: { status: RecordStatus }) {
  return (
    <Chip tone={RECORD_TONE[status] ?? 'neutral'} title={RECORD_HELP[status]}>
      {RECORD_LABEL[status] ?? status}
    </Chip>
  );
}

const DOMAIN_LABEL: Record<DomainStatus, string> = {
  pending: 'Pending',
  verifying: 'Verifying',
  verified: 'Verified',
  temporary_failure: 'Temporary failure',
  failed: 'Failed',
};
const DOMAIN_TONE: Record<DomainStatus, Tone> = { pending: 'info', verifying: 'info', verified: 'ok', temporary_failure: 'warn', failed: 'bad' };

export function DomainStatusChip({ status }: { status: DomainStatus }) {
  return <Chip tone={DOMAIN_TONE[status] ?? 'neutral'}>{DOMAIN_LABEL[status] ?? status}</Chip>;
}

const BROKEN: RecordStatus[] = ['invalid', 'missing', 'mismatch'];

const COLUMNS = ['Record', 'Type', 'Name', 'Value', 'Status'];

function RecordRow({ record }: { record: DnsRecord }) {
  const label = PURPOSE_LABEL[record.purpose] ?? record.purpose;
  return (
    <tr>
      <th scope="row" class="cell-main align-top">
        <span class="cell-stack">
          <span class="cell-title">{label}</span>
          <span class="cell-sub">{PURPOSE_ABOUT[record.purpose]}</span>
        </span>
      </th>
      <td class="cell-minor align-top">
        <span class="cell-stack">
          <Chip>{record.type}</Chip>
          <span class="cell-sub">TTL {String(record.ttl)}</span>
        </span>
      </td>
      <td class="cell-line align-top" data-label={`${record.type} name`}>
        <CodeValue text={record.host} what={`${label} host`} testId="dns-host" />
      </td>
      <td class="cell-line align-top" data-label="Value">
        <div class="stack-tight">
          <CodeValue text={record.value} what={`${label} value`} testId="dns-value" />
          {BROKEN.includes(record.status) && (
            <span class="code-note" data-testid="dns-found">
              Found now: {record.found ?? 'nothing'}
            </span>
          )}
          {record.expected && record.expected !== record.value && <span class="code-note">Expected: {record.expected}</span>}
          {record.note && <span class="hint">{record.note}</span>}
        </div>
      </td>
      <td class="cell-aside align-top">
        <span class="cell-stack">
          <RecordStatusChip status={record.status} />
          <span class="cell-sub" data-testid="dns-level">
            {record.required ? 'Required' : 'Recommended'}
          </span>
        </span>
      </td>
    </tr>
  );
}

export function DnsRecordsTable({ records }: { records: DnsRecord[] }) {
  return (
    <Table caption="DNS records to publish" class="dns-records" columns={COLUMNS}>
      {records.map((record) => (
        <RecordRow record={record} />
      ))}
    </Table>
  );
}

export function recordProgress(records: DnsRecord[]) {
  const required = records.filter((r) => r.required);
  const recommended = records.filter((r) => !r.required && r.publishable);
  return {
    requiredOk: required.filter((r) => r.status === 'ok').length,
    requiredTotal: required.length,
    recommendedOk: recommended.filter((r) => r.status === 'ok').length,
    recommendedTotal: recommended.length,
  };
}

export function ZoneFileBlock({ text }: { text: string }) {
  return (
    <div class="stack">
      <div class="row between">
        <span class="label">Zone file (all records, ready to paste or import)</span>
        <CopyButton text={text} what="zone file" />
      </div>
      <pre class="zone-file" data-testid="zone-file" tabIndex={0}>
        {text}
      </pre>
    </div>
  );
}

export function DnsHints() {
  return (
    <Notice tone="info" title="Tips for publishing these records">
      <ul class="dns-hints">
        <li>
          The DKIM host must keep its leading-underscore label exactly: <code>&lt;selector&gt;._domainkey.&lt;domain&gt;</code>. Some DNS panels strip or reject
          underscores, and many append the zone name automatically. If yours does, enter only the part before your domain, then check the published name.
        </li>
        <li>
          The DKIM value is a long TXT value (an RSA-2048 public key is more than 255 characters). Providers split it into several quoted strings; paste the whole value
          as one piece and do not add spaces. The verifier joins the strings back together.
        </li>
        <li>
          The return-path record is a CNAME to the bounce domain; it makes bounces reach EggMail. If it is missing, the shared bounce domain is used. The bounce MX
          belongs to the bounce domain, so it is published once by whoever runs EggMail, not once per domain.
        </li>
        <li>SPF is recommended: keep a single SPF record per domain and merge the mechanism into it if you already have one (two SPF records break SPF).</li>
        <li>DMARC, TLS-RPT and MTA-STS are recommended and never block sending. DMARC starts in monitoring mode (<code>p=none</code>) and sends reports to the address in <code>rua</code>.</li>
        <li>The reverse DNS (PTR) of the sending IP cannot be set in your domain's zone: ask whoever owns the IP address (usually your hosting provider).</li>
      </ul>
    </Notice>
  );
}
