import { useId } from 'preact/hooks';

export type Granularity = 'hour' | 'day';

export interface Series {
  key: string;
  name: string;
  tone: 'delivered' | 'deferred' | 'bounced' | 'other';
}

export interface Bar {
  period: string;
  values: number[];
}

const W = 640;
const H = 220;
const M = { top: 10, right: 8, bottom: 26 };
const AXIS_WIDTH = 44;

export function niceMax(max: number): number {
  if (max <= 0) return 1;
  const pow = 10 ** Math.floor(Math.log10(max));
  const f = max / pow;
  const nice = f <= 1 ? 1 : f <= 2 ? 2 : f <= 5 ? 5 : 10;
  return nice * pow;
}

function label(period: string, granularity: Granularity): string {
  const d = new Date(period);
  if (Number.isNaN(d.getTime())) return period;
  return granularity === 'hour'
    ? d.toLocaleTimeString(undefined, { hour: '2-digit', minute: '2-digit', hour12: false, timeZone: 'UTC' })
    : d.toLocaleDateString(undefined, { month: 'short', day: 'numeric', timeZone: 'UTC' });
}

function fullLabel(period: string, granularity: Granularity): string {
  const d = new Date(period);
  if (Number.isNaN(d.getTime())) return period;
  return granularity === 'hour'
    ? `${d.toLocaleString(undefined, { dateStyle: 'medium', timeStyle: 'short', timeZone: 'UTC' })} UTC`
    : d.toLocaleDateString(undefined, { dateStyle: 'medium', timeZone: 'UTC' });
}

const totalOf = (bar: Bar) => bar.values.reduce((sum, value) => sum + value, 0);

function Legend({ series }: { series: Series[] }) {
  return (
    <ul class="legend" aria-label="Legend">
      {series.map(({ key, name, tone }) => (
        <li key={key}>
          <span class={`swatch series-${tone}`} aria-hidden="true" />
          {name}
        </li>
      ))}
    </ul>
  );
}

export function BarChart({
  bars,
  series,
  granularity,
  title,
  summary,
  format,
  describe,
  scaleTo = niceMax,
  axisWidth = AXIS_WIDTH,
}: {
  bars: Bar[];
  series: Series[];
  granularity: Granularity;
  title: string;
  summary: string;
  format: (value: number) => string;
  describe: (values: number[]) => string;
  scaleTo?: (largest: number) => number;
  axisWidth?: number;
}) {
  const uid = useId();
  const max = scaleTo(Math.max(...bars.map(totalOf)));
  const plotW = W - axisWidth - M.right;
  const plotH = H - M.top - M.bottom;
  const base = M.top + plotH;
  const slot = plotW / bars.length;
  const barW = Math.max(1, slot * 0.78);
  const heightOf = (value: number) => (value / max) * plotH;
  const ticks = [0, 0.25, 0.5, 0.75, 1].map((share) => share * max);
  const labelEvery = Math.max(1, Math.ceil(bars.length / 8));

  return (
    <figure class="chart-figure">
      <svg class="chart" viewBox={`0 0 ${W} ${H}`} role="img" aria-labelledby={`${uid}-t`} data-testid="stacked-bar-chart">
        <title id={`${uid}-t`}>{summary}</title>
        {ticks.map((tick) => (
          <g key={tick}>
            <line class="grid-line" x1={axisWidth} x2={W - M.right} y1={base - heightOf(tick)} y2={base - heightOf(tick)} />
            <text x={axisWidth - 6} y={base - heightOf(tick) + 4} text-anchor="end">
              {format(tick)}
            </text>
          </g>
        ))}
        {bars.map((bar, i) => {
          const x = axisWidth + i * slot + (slot - barW) / 2;
          let top = base;
          return (
            <g key={bar.period} data-period={bar.period}>
              <title>{`${fullLabel(bar.period, granularity)}: ${describe(bar.values)}`}</title>
              {series.map(({ key, tone }, at) => {
                const height = heightOf(bar.values[at]);
                if (height <= 0) return null;
                top -= height;
                return <rect key={key} class={`series-${tone}`} x={x} y={top} width={barW} height={height} data-series={key} />;
              })}
              {i % labelEvery === 0 && (
                <text x={x + barW / 2} y={H - 8} text-anchor="middle">
                  {label(bar.period, granularity)}
                </text>
              )}
            </g>
          );
        })}
        <line class="axis-line" x1={axisWidth} x2={W - M.right} y1={base} y2={base} />
      </svg>
      {series.length > 1 && <Legend series={series} />}
      <details class="chart-data">
        <summary>Show data table</summary>
        <div class="table-wrap">
          <table>
            <caption class="sr-only">{title}</caption>
            <thead>
              <tr>
                <th scope="col">{granularity === 'hour' ? 'Hour (UTC)' : 'Day (UTC)'}</th>
                {series.map(({ key, name }) => (
                  <th key={key} scope="col" class="num">
                    {name}
                  </th>
                ))}
              </tr>
            </thead>
            <tbody>
              {bars.map((bar) => (
                <tr key={bar.period}>
                  <th scope="row">{fullLabel(bar.period, granularity)}</th>
                  {series.map(({ key }, at) => (
                    <td key={key} class="num">
                      {format(bar.values[at])}
                    </td>
                  ))}
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      </details>
    </figure>
  );
}
