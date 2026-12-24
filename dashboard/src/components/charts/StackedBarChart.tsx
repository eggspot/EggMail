import { formatNumber } from '../../lib/format';
import { BarChart } from './BarChart';
import type { Granularity, Series } from './BarChart';

export interface ChartPoint {
  period: string;
  delivered: number;
  deferred: number;
  bounced: number;
}

const SERIES: Series[] = [
  { key: 'delivered', name: 'Delivered', tone: 'delivered' },
  { key: 'deferred', name: 'Deferred', tone: 'deferred' },
  { key: 'bounced', name: 'Bounced', tone: 'bounced' },
];

const describe = ([delivered, deferred, bounced]: number[]) =>
  `${formatNumber(delivered)} delivered, ${formatNumber(deferred)} deferred, ${formatNumber(bounced)} bounced`;

export function StackedBarChart({ data, granularity, title }: { data: ChartPoint[]; granularity: Granularity; title: string }) {
  const bars = data.map(({ period, delivered, deferred, bounced }) => ({ period, values: [delivered, deferred, bounced] }));
  const totals = SERIES.map((_, at) => bars.reduce((sum, bar) => sum + bar.values[at], 0));
  if (totals.every((total) => total === 0)) {
    return (
      <p class="muted" role="status">
        No messages in this period.
      </p>
    );
  }
  const periods = granularity === 'hour' ? 'hours' : 'days';
  return (
    <BarChart
      bars={bars}
      series={SERIES}
      granularity={granularity}
      title={title}
      summary={`${title}: ${describe(totals)} across ${data.length} ${periods}.`}
      format={(count) => formatNumber(Math.round(count))}
      describe={describe}
    />
  );
}
