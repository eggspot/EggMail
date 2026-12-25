import { Show, batch, derived, loaded, state } from 'eggmail-ui';
import type { Live } from 'eggmail-ui';
import { api } from '../api/endpoints';
import type { StatsRow } from '../api/types';
import { Counter } from '../components/Counter';
import { StackedBarChart } from '../components/charts/StackedBarChart';
import { Card, EmptyState, Field, Loading, Notice, PageHeader, Problem, TextField } from '../components/ui';
import { formatNumber, formatPercent } from '../lib/format';
import { pageTitle } from '../lib/hooks';
import { bucketRows, byRecipientDomain, mergeUnrolledDays, totalsOf } from '../lib/messages';
import type { DomainRow } from '../lib/messages';

type Granularity = 'hour' | 'day';
interface Preset {
  id: string;
  label: string;
  ms: number;
  granularity: Granularity;
}

const DAY = 86_400_000;
export const PRESETS: Preset[] = [
  { id: '24h', label: 'Last 24 hours', ms: DAY, granularity: 'hour' },
  { id: '7d', label: 'Last 7 days', ms: 7 * DAY, granularity: 'hour' },
  { id: '30d', label: 'Last 30 days', ms: 30 * DAY, granularity: 'day' },
  { id: '400d', label: 'Last 400 days', ms: 400 * DAY, granularity: 'day' },
];

type SortKey = 'domain' | 'accepted' | 'delivered' | 'deferred' | 'bounced' | 'complained' | 'rate';
const COLUMNS: { key: SortKey; label: string; num?: boolean }[] = [
  { key: 'domain', label: 'Recipient domain' },
  { key: 'accepted', label: 'Accepted', num: true },
  { key: 'delivered', label: 'Delivered', num: true },
  { key: 'deferred', label: 'Deferred', num: true },
  { key: 'bounced', label: 'Bounced', num: true },
  { key: 'complained', label: 'Complaints', num: true },
  { key: 'rate', label: 'Delivery rate', num: true },
];

const rateOf = (r: DomainRow) => (r.accepted ? r.delivered / r.accepted : 0);
function sortValue(r: DomainRow, key: SortKey): string | number {
  return key === 'domain' ? r.domain : key === 'rate' ? rateOf(r) : r[key];
}

export function sortDomainRows(rows: DomainRow[], key: SortKey, dir: 'asc' | 'desc'): DomainRow[] {
  const sign = dir === 'asc' ? 1 : -1;
  return [...rows].sort((a, b) => {
    const x = sortValue(a, key);
    const y = sortValue(b, key);
    const c = typeof x === 'string' ? x.localeCompare(y as string) : x - (y as number);
    return c * sign || a.domain.localeCompare(b.domain);
  });
}

interface Sorting {
  key: SortKey;
  dir: 'asc' | 'desc';
}

const HOURLY_KEPT_MS = 30 * DAY;
const DEFAULT_PRESET = PRESETS[1] as Preset;
const presetOf = (id: string) => PRESETS.find((preset) => preset.id === id) ?? DEFAULT_PRESET;

export default function Statistics() {
  pageTitle('Statistics');
  const preset = state(DEFAULT_PRESET);
  const wanted = state<Granularity>('hour');
  const domain = state('');
  const sort = state<Sorting>({ key: 'accepted', dir: 'desc' });
  const hourAllowed = derived(() => preset().ms <= HOURLY_KEPT_MS);
  const granularity = derived((): Granularity => (hourAllowed() ? wanted() : 'day'));

  const domains = loaded(() => api.domains());
  const domainNames = derived(() => domains.data()?.map((each) => each.name) ?? []);
  const hasDomains = derived(() => domainNames().length > 0);

  const stats = loaded(async () => {
    const [chosen, step, name, to] = [preset(), granularity(), domain(), Date.now()];
    const from = to - chosen.ms;
    const query = { from: new Date(from).toISOString(), to: new Date(to).toISOString(), granularity: step, domain: name || undefined };
    const rows = await api.stats(query);
    const shown = { rows, from, to, granularity: step, label: chosen.label, domain: name };
    if (step !== 'day') return shown;
    const recentFrom = Math.max(from, Math.floor(to / DAY) * DAY - DAY);
    const recent = await api.stats({ ...query, from: new Date(recentFrom).toISOString(), granularity: 'hour' });
    return { ...shown, rows: mergeUnrolledDays(rows, recent) };
  });
  const isWaiting = derived(() => stats.data() === undefined && stats.error() === undefined);
  const isRefreshing = derived(() => stats.isLoading() && stats.data() !== undefined);

  const pickPreset = (id: string) =>
    batch(() => {
      preset.set(presetOf(id));
      wanted.set(presetOf(id).granularity);
    });

  return (
    <>
      <PageHeader title="Statistics" subtitle="How much was sent, and what became of it." />
      <Card>
        <div class="form-grid cols-3">
          <Field label="Period">
            {({ id }) => (
              <select id={id} value={() => preset().id} onChange={(e) => pickPreset(e.currentTarget.value)}>
                {PRESETS.map((p) => (
                  <option value={p.id}>{p.label}</option>
                ))}
              </select>
            )}
          </Field>
          <Show
            when={hasDomains}
            otherwise={() => (
              <TextField label="Sending domain (optional)" value={domain} onInput={domain.set} placeholder="example.com" autocomplete="off" />
            )}
          >
            {() => (
              <Field label="Sending domain">
                {({ id }) => (
                  <select id={id} value={domain} onChange={(e) => domain.set(e.currentTarget.value)}>
                    <option value="">All domains</option>
                    {domainNames().map((name) => (
                      <option value={name}>{name}</option>
                    ))}
                  </select>
                )}
              </Field>
            )}
          </Show>
          <div class="field" role="radiogroup" aria-labelledby="granularity">
            <span class="label" id="granularity">
              Granularity
            </span>
            <div class="radio-row">
              {(['hour', 'day'] as const).map((g) => (
                <label class="check-field">
                  <input
                    type="radio"
                    name="granularity"
                    value={g}
                    checked={() => granularity() === g}
                    disabled={() => g === 'hour' && !hourAllowed()}
                    onChange={() => wanted.set(g)}
                  />
                  {g === 'hour' ? 'Hourly' : 'Daily'}
                </label>
              ))}
            </div>
            <div class="field-notes">{() => !hourAllowed() && <p class="hint">Hourly data is kept for 30 days, so this range is shown daily.</p>}</div>
          </div>
        </div>
      </Card>

      <Problem of={stats.error} onRetry={stats.reload} />
      {() => isWaiting() && <Loading label="Loading statistics" />}
      {() => {
        const shown = stats.data();
        if (!shown) return null;
        const { rows, from, to, granularity: step, label } = shown;
        return (
          <>
            <Totals rows={rows} />
            <Card title={step === 'hour' ? 'Messages per hour' : 'Messages per day'}>
              <StackedBarChart data={bucketRows(rows, step, from, to)} granularity={step} title={`Messages per ${step}, ${label.toLowerCase()}`} />
            </Card>
            <Card title="By recipient domain">
              <DomainRows rows={byRecipientDomain(rows)} sort={sort} onSort={sort.set} domain={shown.domain} />
            </Card>
          </>
        );
      }}
      {() => isRefreshing() && <Notice tone="info">Refreshing...</Notice>}
    </>
  );
}

function Totals({ rows }: { rows: StatsRow[] }) {
  const totals = totalsOf(rows);
  return (
    <section aria-label="Summary" class="stat-row">
      <Counter label="Accepted" value={formatNumber(totals.accepted)} />
      <Counter label="Delivered" value={formatNumber(totals.delivered)} hint={`${formatPercent(totals.delivered, totals.accepted)} of accepted`} />
      <Counter label="Deferred" value={formatNumber(totals.deferred)} />
      <Counter label="Bounced" value={formatNumber(totals.bounced)} />
      <Counter label="Complaints" value={formatNumber(totals.complained)} />
      <Counter label="Suppressed" value={formatNumber(totals.suppressed)} />
    </section>
  );
}

interface DomainRowsProps {
  rows: DomainRow[];
  sort: Live<Sorting>;
  onSort: (sort: Sorting) => void;
  domain: string;
}

function DomainRows({ rows, sort, onSort, domain }: DomainRowsProps) {
  if (!rows.length) {
    return (
      <EmptyState title="No traffic in this range">
        <p>Nothing was accepted in the selected period{domain ? ` for ${domain}` : ''}.</p>
      </EmptyState>
    );
  }
  const directionOf = (key: SortKey) => (sort().key === key ? sort().dir : null);
  const toggle = (key: SortKey) => {
    const first = key === 'domain' ? 'asc' : 'desc';
    const now = directionOf(key);
    onSort({ key, dir: now ? (now === 'asc' ? 'desc' : 'asc') : first });
  };
  return (
    <>
      <p class="muted small">Large recipient domains are listed individually; the rest are grouped by the server into buckets.</p>
      <div class="table-wrap">
        <table class="table">
          <caption class="sr-only">Statistics by recipient domain</caption>
          <thead>
            <tr>
              {COLUMNS.map(({ key, label, num }) => (
                <th
                  scope="col"
                  class={num ? 'num' : undefined}
                  aria-sort={() => ({ asc: 'ascending', desc: 'descending', none: 'none' })[directionOf(key) ?? 'none']}
                >
                  <button type="button" class="th-sort" onClick={() => toggle(key)}>
                    {label}
                    <span aria-hidden="true">{() => ({ asc: ' ▲', desc: ' ▼', none: '' })[directionOf(key) ?? 'none']}</span>
                  </button>
                </th>
              ))}
            </tr>
          </thead>
          <tbody>
            {() =>
              sortDomainRows(rows, sort().key, sort().dir).map((r) => (
                <tr>
                  <th scope="row">{r.domain}</th>
                  <td class="num">{formatNumber(r.accepted)}</td>
                  <td class="num">{formatNumber(r.delivered)}</td>
                  <td class="num">{formatNumber(r.deferred)}</td>
                  <td class="num">{formatNumber(r.bounced)}</td>
                  <td class="num">{formatNumber(r.complained)}</td>
                  <td class="num">{formatPercent(r.delivered, r.accepted)}</td>
                </tr>
              ))
            }
          </tbody>
        </table>
      </div>
    </>
  );
}
