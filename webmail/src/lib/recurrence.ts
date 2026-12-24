import { dayText } from './laterTimes';

export type Repetition = 'never' | 'daily' | 'weekdays' | 'weekly' | 'fortnightly' | 'monthly' | 'yearly' | 'custom';

export const REPETITIONS: Exclude<Repetition, 'custom'>[] = [
  'never', 'daily', 'weekdays', 'weekly', 'fortnightly', 'monthly', 'yearly',
];

const RULES: Record<Exclude<Repetition, 'never' | 'custom'>, string> = {
  daily: 'FREQ=DAILY',
  weekdays: 'FREQ=WEEKLY;BYDAY=MO,TU,WE,TH,FR',
  weekly: 'FREQ=WEEKLY',
  fortnightly: 'FREQ=WEEKLY;INTERVAL=2',
  monthly: 'FREQ=MONTHLY',
  yearly: 'FREQ=YEARLY',
};
const WEEKDAYS = ['SU', 'MO', 'TU', 'WE', 'TH', 'FR', 'SA'];
const LEFT_OUT = /^(?:UNTIL|WKST)=/;

function untilOf(rule: string): string {
  const [, year, month, day, time] = /UNTIL=(\d{4})(\d{2})(\d{2})(T\d{6}Z)?/.exec(rule) ?? [];
  if (!year) return '';
  if (!time) return `${year}-${month}-${day}`;
  const [hour, minute, second] = [time.slice(1, 3), time.slice(3, 5), time.slice(5, 7)];
  return dayText(new Date(`${year}-${month}-${day}T${hour}:${minute}:${second}Z`));
}

export function readRepetition(rule: string | null, start: Date): { repetition: Repetition; until: string } {
  if (!rule) return { repetition: 'never', until: '' };
  const own = [`BYDAY=${WEEKDAYS[start.getDay()]}`, `BYMONTHDAY=${start.getDate()}`, `BYMONTH=${start.getMonth() + 1}`, 'INTERVAL=1'];
  const parts = rule.split(';').filter((part) => !LEFT_OUT.test(part) && !own.includes(part));
  const plain = parts.sort().join(';');
  const known = Object.entries(RULES).find(([, text]) => text.split(';').sort().join(';') === plain);
  return { repetition: (known?.[0] as Repetition | undefined) ?? 'custom', until: untilOf(rule) };
}

function untilText(day: string, isAllDay: boolean): string {
  if (isAllDay) return day.replaceAll('-', '');
  return `${new Date(`${day}T23:59:59`).toISOString().slice(0, 19).replace(/[-:]/g, '')}Z`;
}

interface WantedRepetition {
  repetition: Repetition;
  until: string;
  isAllDay: boolean;
  known: string | null;
}

export function writeRepetition({ repetition, until, isAllDay, known }: WantedRepetition): string | undefined {
  if (repetition === 'never') return undefined;
  if (repetition === 'custom') return known ?? undefined;
  return until ? `${RULES[repetition]};UNTIL=${untilText(until, isAllDay)}` : RULES[repetition];
}
