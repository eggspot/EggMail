import { formatBytes, formatPercent } from '../lib/format';

const NEARLY_FULL = 0.9;

export function UsedStorage({ used, quota, of }: { used: number; quota: number | null; of: string }) {
  if (quota === null) return <span>{formatBytes(used)}, no limit</span>;
  const text = `${formatBytes(used)} of ${formatBytes(quota)} (${formatPercent(used, quota)})`;
  return (
    <div class="used-storage">
      <meter min={0} max={quota} high={quota * NEARLY_FULL} optimum={0} value={Math.min(used, quota)} aria-label={`Storage used by ${of}`}>
        {text}
      </meter>
      <span class="small">{text}</span>
    </div>
  );
}
