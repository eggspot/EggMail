import { createRef, listenTo, onShown, state, uniqueId } from 'eggmail-ui';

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

const USUAL_WIDTH = 720;
const LABEL_WIDTH = 72;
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
      {series.map(({ name, tone }) => (
        <li>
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
  const uid = uniqueId();
  const figure = createRef<HTMLElement>();
  const width = state(USUAL_WIDTH);
  const measure = () => width.set(figure.current?.clientWidth || USUAL_WIDTH);
  onShown(measure);
  listenTo(window, 'resize', measure);
  const max = scaleTo(Math.max(...bars.map(totalOf)));
  const draw = (fullWidth: number) => {
    const plotW = fullWidth - axisWidth - M.right;
    const plotH = H - M.top - M.bottom;
    const base = M.top + plotH;
    const slot = plotW / bars.length;
    const barW = Math.max(1, slot - Math.min(4, slot * 0.22));
    const heightOf = (value: number) => (value / max) * plotH;
    const ticks = [0, 0.5, 1].map((share) => share * max);
    const labelEvery = Math.max(1, Math.ceil((bars.length * LABEL_WIDTH) / plotW));
    return (
      <svg class="chart" viewBox={`0 0 ${fullWidth} ${H}`} role="img" aria-labelledby={`${uid}-t`} data-testid="stacked-bar-chart">
        <title id={`${uid}-t`}>{summary}</title>
        {ticks.map((tick) => (
          <g>
            <line class="chart-grid" x1={axisWidth} x2={fullWidth - M.right} y1={base - heightOf(tick)} y2={base - heightOf(tick)} />
            <text class="chart-text" x={axisWidth - 6} y={base - heightOf(tick) + 4} text-anchor="end">
              {format(tick)}
            </text>
          </g>
        ))}
        {bars.map((bar, i) => {
          const x = axisWidth + i * slot + (slot - barW) / 2;
          let top = base;
          return (
            <g data-period={bar.period}>
              <title>{`${fullLabel(bar.period, granularity)}: ${describe(bar.values)}`}</title>
              {series.map(({ key, tone }, at) => {
                const height = heightOf(bar.values[at]);
                if (height <= 0) return null;
                top -= height;
                return <rect class={`series-${tone}`} x={x} y={top} width={barW} height={height} data-series={key} />;
              })}
              {i % labelEvery === 0 && x + barW / 2 <= fullWidth - LABEL_WIDTH / 3 && (
                <text class="chart-text" x={x + barW / 2} y={H - 8} text-anchor="middle">
                  {label(bar.period, granularity)}
                </text>
              )}
            </g>
          );
        })}
        <line class="chart-base" x1={axisWidth} x2={fullWidth - M.right} y1={base} y2={base} />
      </svg>
    );
  };

  return (
    <figure class="chart-figure" ref={figure}>
      {() => draw(width())}
      {series.length > 1 && <Legend series={series} />}
      <details class="chart-data">
        <summary>Show data table</summary>
        <div class="table-wrap">
          <table class="table">
            <caption class="sr-only">{title}</caption>
            <thead>
              <tr>
                <th scope="col">{granularity === 'hour' ? 'Hour (UTC)' : 'Day (UTC)'}</th>
                {series.map(({ name }) => (
                  <th scope="col" class="num">
                    {name}
                  </th>
                ))}
              </tr>
            </thead>
            <tbody>
              {bars.map((bar) => (
                <tr>
                  <th scope="row">{fullLabel(bar.period, granularity)}</th>
                  {series.map((_, at) => (
                    <td class="num">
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
