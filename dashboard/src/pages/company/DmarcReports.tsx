import { Each, derived, loaded, state } from 'eggmail-ui';
import { company } from '../../api/company';
import type { DmarcReport, DmarcSource } from '../../api/companyTypes';
import { api } from '../../api/endpoints';
import { SelectField } from '../../components/SelectField';
import type { Tone } from '../../components/ui';
import { ACTIONS, Button, Card, Chip, Dialog, EmptyState, Listed, Notice, PageHeader, Table, WhenLoaded, numeric } from '../../components/ui';
import { formatDateTime, formatNumber, formatPercent } from '../../lib/format';
import { pageTitle } from '../../lib/hooks';

const PERIODS = [
  { value: '7', label: 'the last 7 days' },
  { value: '30', label: 'the last 30 days' },
  { value: '90', label: 'the last 90 days' },
  { value: '400', label: 'everything kept' },
];

const toneOf = ({ passed, messageCount }: DmarcSource): Tone => (passed === messageCount ? 'ok' : passed === 0 ? 'bad' : 'warn');

function Rows({ domainId, report, onClose }: { domainId: string; report: DmarcReport; onClose: () => void }) {
  const rows = loaded(() => company.dmarcRows(domainId, report.id));
  return (
    <Dialog title={`Report of ${report.reporter}`} onClose={onClose} isWide>
      <WhenLoaded of={rows}>
        {(list) => (
          <Table caption="Rows of the report" columns={['Sent from', numeric('Messages'), 'DKIM', 'SPF', 'What happened', 'Shown sender']}>
            <Each of={list} by={(row) => `${row.source} ${row.headerFrom} ${row.disposition} ${row.dkim} ${row.spf}`}>
              {(row) => (
                <tr>
                  <td>{() => row().source}</td>
                  <td class="num">{() => formatNumber(row().messageCount)}</td>
                  <td>{() => <Chip tone={row().dkim === 'pass' ? 'ok' : 'bad'}>{row().dkim}</Chip>}</td>
                  <td>{() => <Chip tone={row().spf === 'pass' ? 'ok' : 'bad'}>{row().spf}</Chip>}</td>
                  <td>{() => ({ none: 'delivered', quarantine: 'put into spam', reject: 'refused' })[row().disposition] ?? row().disposition}</td>
                  <td>{() => row().headerFrom}</td>
                </tr>
              )}
            </Each>
          </Table>
        )}
      </WhenLoaded>
      <div class="row end">
        <Button onClick={onClose}>Close</Button>
      </div>
    </Dialog>
  );
}

export default function DmarcReports({ id }: { id: string }) {
  const domain = loaded(() => api.domain(id));
  pageTitle(() => `DMARC reports of ${domain.data()?.name ?? 'a domain'}`);
  const days = state('30');
  const summary = loaded(() => company.dmarcSummary(id, Number(days())));
  const open = state<DmarcReport | null>(null);
  const sources = derived(() => summary.data()?.sources);
  const reports = derived(() => summary.data()?.reports);
  return (
    <>
      <PageHeader
        title="DMARC reports"
        parent={{ href: `/domains/${id}`, label: 'Domain' }}
        subtitle={() => <>Who sends mail with the name <a href={`/domains/${id}`}>{domain.data()?.name ?? '…'}</a>, as other mail servers saw it.</>}
      />
      <Card title="Senders">
        <div class="toolbar">
          <SelectField label="Shown" value={days} onChange={days.set} choices={PERIODS} />
        </div>
        <WhenLoaded of={summary}>
          {(known) => (
            <>
              {() =>
                known().messageCount > 0 && (
                  <p>
                    {formatNumber(known().messageCount)} messages, {formatPercent(known().passed, known().messageCount)} proved to come from this
                    domain, {formatNumber(known().refused)} were refused or put into spam.
                  </p>
                )
              }
              <Listed
                items={sources}
                empty={() => (
                  <Notice title="No reports yet">
                    {() => (
                      <>
                        Other servers send them once a day to the address in the DMARC record. Reports are read here when they go to{' '}
                        <code>{known().reportAddress}</code>.
                      </>
                    )}
                  </Notice>
                )}
              >
                {() => (
                  <Table caption="Senders" columns={['Sent from', numeric('Messages'), 'Proved', numeric('Refused or spam')]}>
                    <Each of={() => sources() ?? []} by={(source) => source.source}>
                      {(source) => (
                        <tr>
                          <th scope="row">{() => source().source}</th>
                          <td class="num">{() => formatNumber(source().messageCount)}</td>
                          <td>{() => <Chip tone={toneOf(source())}>{formatPercent(source().passed, source().messageCount)}</Chip>}</td>
                          <td class="num">{() => formatNumber(source().refused)}</td>
                        </tr>
                      )}
                    </Each>
                  </Table>
                )}
              </Listed>
              <p class="muted small">
                An address you do not know with 0% proved is somebody using your name, or a service of yours that does not sign yet. When every
                service proves itself, set the policy in the DMARC record to quarantine or reject.
              </p>
            </>
          )}
        </WhenLoaded>
      </Card>
      <Card title="Reports">
        <Listed items={reports} empty={() => <EmptyState icon="chart" title="None in this time" />}>
          {() => (
            <Table caption="Reports" columns={['From', 'Covers', 'Arrived', ACTIONS]}>
              <Each of={() => reports() ?? []} by={(report) => report.id}>
                {(report) => (
                  <tr>
                    <th scope="row">{() => report().reporter}</th>
                    <td>{() => `${formatDateTime(report().beginsAt)} to ${formatDateTime(report().endsAt)}`}</td>
                    <td>{() => formatDateTime(report().receivedAt)}</td>
                    <td>
                      <Button variant="ghost" onClick={() => open.set(report())} aria-label={() => `Open the report of ${report().reporter}`}>
                        Open
                      </Button>
                    </td>
                  </tr>
                )}
              </Each>
            </Table>
          )}
        </Listed>
      </Card>
      {() => {
        const report = open();
        return report && <Rows domainId={id} report={report} onClose={() => open.set(null)} />;
      }}
    </>
  );
}
