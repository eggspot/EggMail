export type LaterChoice = 'today' | 'tomorrow' | 'weekend' | 'monday';

const EVENING = 18;
const MORNING = 8;
const LATEST_FOR_TODAY = 16;
const SATURDAY = 6;
const MONDAY = 1;

function at(now: Date, days: number, hour: number): Date {
  return new Date(now.getFullYear(), now.getMonth(), now.getDate() + days, hour);
}

const daysUntil = (now: Date, weekday: number) => (weekday - now.getDay() + 7) % 7 || 7;

export function laterTimes(now: Date): { choice: LaterChoice; at: Date }[] {
  const times: { choice: LaterChoice; at: Date }[] = [];
  if (now.getHours() < LATEST_FOR_TODAY) times.push({ choice: 'today', at: at(now, 0, EVENING) });
  times.push({ choice: 'tomorrow', at: at(now, 1, MORNING) });
  if (now.getDay() > 0 && now.getDay() < SATURDAY - 1) times.push({ choice: 'weekend', at: at(now, daysUntil(now, SATURDAY), MORNING) });
  if (now.getDay() !== 0) times.push({ choice: 'monday', at: at(now, daysUntil(now, MONDAY), MORNING) });
  return times;
}

const padded = (value: number) => String(value).padStart(2, '0');

export function dayText(date: Date): string {
  return `${date.getFullYear()}-${padded(date.getMonth() + 1)}-${padded(date.getDate())}`;
}

export function clockText(date: Date): string {
  return `${padded(date.getHours())}:${padded(date.getMinutes())}`;
}

export function localTimeText(date: Date): string {
  return `${dayText(date)}T${clockText(date)}`;
}
