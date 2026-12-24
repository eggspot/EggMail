export function Counter({ label, value, hint }: { label: string; value: string; hint?: string }) {
  return (
    <div class="card stat">
      <span class="stat-label">{label}</span>
      <span class="stat-value">{value}</span>
      {hint && <span class="stat-hint">{hint}</span>}
    </div>
  );
}
