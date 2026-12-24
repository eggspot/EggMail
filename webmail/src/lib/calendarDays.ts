import type { CalendarEntry, FirstWeekday } from '../api/types';
import { dateOf } from './eventText';
import { dayText } from './laterTimes';

export type CalendarView = 'day' | 'week' | 'month';

export const MINUTES_OF_DAY = 1440;
const SHORTEST_SHOWN = 20;
const WEEKS_SHOWN = 6;
const FIRST_DAYS: Record<FirstWeekday, number> = { sunday: 0, monday: 1, saturday: 6 };

export function addDays(date: Date, days: number): Date {
  return new Date(date.getFullYear(), date.getMonth(), date.getDate() + days);
}

export function startOfWeek(date: Date, weekStartsOn: FirstWeekday): Date {
  return addDays(date, -((date.getDay() - FIRST_DAYS[weekStartsOn] + 7) % 7));
}

export function daysOf(view: CalendarView, date: Date, weekStartsOn: FirstWeekday): Date[] {
  if (view === 'day') return [addDays(date, 0)];
  const first = view === 'week' ? date : new Date(date.getFullYear(), date.getMonth(), 1);
  const start = startOfWeek(first, weekStartsOn);
  return Array.from({ length: view === 'week' ? 7 : 7 * WEEKS_SHOWN }, (_, index) => addDays(start, index));
}

export function moved(view: CalendarView, date: Date, step: 1 | -1): Date {
  if (view === 'month') return new Date(date.getFullYear(), date.getMonth() + step, 1);
  return addDays(date, step * (view === 'week' ? 7 : 1));
}

export function isLong(entry: CalendarEntry): boolean {
  return entry.isAllDay || new Date(entry.endsAt).getTime() - new Date(entry.startsAt).getTime() >= MINUTES_OF_DAY * 60_000;
}

export function covers(entry: CalendarEntry, day: Date): boolean {
  const [from, until] = [day.getTime(), addDays(day, 1).getTime()];
  if (entry.isAllDay) return dateOf(entry.start).getTime() < until && dateOf(entry.end).getTime() > from;
  const [start, end] = [new Date(entry.startsAt).getTime(), new Date(entry.endsAt).getTime()];
  return start < until && (end > from || (start === end && start >= from));
}

export interface PlacedEntry {
  entry: CalendarEntry;
  from: number;
  length: number;
  lane: number;
  lanes: number;
}

export function placedOn(day: Date, entries: CalendarEntry[]): PlacedEntry[] {
  const minuteOf = (iso: string) => (new Date(iso).getTime() - day.getTime()) / 60_000;
  const placed = entries
    .filter((entry) => !isLong(entry) && covers(entry, day))
    .map((entry): PlacedEntry => {
      const from = Math.max(0, minuteOf(entry.startsAt));
      const until = Math.min(MINUTES_OF_DAY, Math.max(minuteOf(entry.endsAt), from + SHORTEST_SHOWN));
      return { entry, from, length: until - from, lane: 0, lanes: 1 };
    })
    .sort((a, b) => a.from - b.from || b.length - a.length);
  let group: PlacedEntry[] = [];
  let groupEnd = 0;
  const close = () => {
    const lanes = Math.max(0, ...group.map(({ lane }) => lane)) + 1;
    for (const each of group) each.lanes = lanes;
    group = [];
  };
  for (const each of placed) {
    if (each.from >= groupEnd) close();
    const taken = new Set(group.filter((other) => other.from + other.length > each.from).map(({ lane }) => lane));
    while (taken.has(each.lane)) each.lane += 1;
    group.push(each);
    groupEnd = Math.max(groupEnd, each.from + each.length);
  }
  close();
  return placed;
}

export const isSameDay = (one: Date, other: Date) => dayText(one) === dayText(other);
