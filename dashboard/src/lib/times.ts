export function startOfDay(day: string): string | undefined {
  return day ? new Date(`${day}T00:00:00`).toISOString() : undefined;
}

export function endOfDay(day: string): string | undefined {
  if (!day) return undefined;
  const next = new Date(`${day}T00:00:00`);
  next.setDate(next.getDate() + 1);
  return next.toISOString();
}

const DAY_MS = 86_400_000;

function midnightOf(at: Date): number {
  return new Date(at.getFullYear(), at.getMonth(), at.getDate()).getTime();
}

export function dayName(iso: string, now: Date = new Date()): string {
  const at = new Date(iso);
  const daysAgo = Math.round((midnightOf(now) - midnightOf(at)) / DAY_MS);
  const isOtherYear = at.getFullYear() !== now.getFullYear();
  const date = at.toLocaleDateString(undefined, { weekday: 'long', day: 'numeric', month: 'long', year: isOtherYear ? 'numeric' : undefined });
  const near = ['Today', 'Yesterday'][daysAgo];
  return near ? `${near}, ${date}` : date;
}

export function timeOfDay(iso: string): string {
  return new Date(iso).toLocaleTimeString(undefined, { hour: '2-digit', minute: '2-digit' });
}
