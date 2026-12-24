import type { CalendarEntry, FirstWeekday } from '../api/types';
import { dateOf } from './eventText';
import { dayText } from './laterTimes';

export type CalendarView = 'day' | 'week' | 'month';

export const MINUTES_OF_DAY = 1440;
const SHORTEST_SHOWN = 20;
const DAY_MS = 86_400_000;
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
  const afterMonth = new Date(first.getFullYear(), first.getMonth() + 1, 1);
  const weekCount = view === 'week' ? 1 : Math.ceil(daysBetween(start, afterMonth) / 7);
  return Array.from({ length: 7 * weekCount }, (_, index) => addDays(start, index));
}

function daysBetween(from: Date, to: Date): number {
  return Math.round((to.getTime() - from.getTime()) / DAY_MS);
}

export function weekNumber(date: Date): number {
  const thursday = addDays(date, 3 - ((date.getDay() + 6) % 7));
  return 1 + Math.floor(daysBetween(new Date(thursday.getFullYear(), 0, 1), thursday) / 7);
}

export function weeksOf(days: Date[]): Date[][] {
  return Array.from({ length: Math.ceil(days.length / 7) }, (_, index) => days.slice(index * 7, index * 7 + 7));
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

export interface LongEntry {
  entry: CalendarEntry;
  first: number;
  count: number;
  lane: number;
  beginsEarlier: boolean;
  endsLater: boolean;
}

export function longEntriesIn(days: Date[], entries: CalendarEntry[]): LongEntry[] {
  const [firstDay, lastDay] = [days[0], days.at(-1)];
  if (!firstDay || !lastDay) return [];
  const found = entries.filter(isLong).flatMap((entry): LongEntry[] => {
    const covered = days.flatMap((day, index) => (covers(entry, day) ? [index] : []));
    const [first, last] = [covered[0], covered.at(-1)];
    if (first === undefined || last === undefined) return [];
    const [beginsEarlier, endsLater] = [covers(entry, addDays(firstDay, -1)), covers(entry, addDays(lastDay, 1))];
    return [{ entry, first, count: last - first + 1, lane: 0, beginsEarlier, endsLater }];
  });
  found.sort((a, b) => a.first - b.first || b.count - a.count);
  const freeFrom: number[] = [];
  for (const each of found) {
    const free = freeFrom.findIndex((day) => day <= each.first);
    each.lane = free < 0 ? freeFrom.length : free;
    freeFrom[each.lane] = each.first + each.count;
  }
  return found;
}

export type Piece = 'whole' | 'start' | 'middle' | 'end';

export interface MonthSlot {
  entry: CalendarEntry;
  piece: Piece;
  isNamed: boolean;
}

export function monthSlotsOf(week: Date[], entries: CalendarEntry[]): (MonthSlot | null)[][] {
  const long = longEntriesIn(week, entries);
  return week.map((day, index) => {
    const slots: (MonthSlot | null)[] = [];
    for (const { entry, first, count, lane, beginsEarlier, endsLater } of long) {
      if (index < first || index >= first + count) continue;
      while (slots.length < lane) slots.push(null);
      const isFirst = index === first && !beginsEarlier;
      const isLast = index === first + count - 1 && !endsLater;
      const piece = isFirst && isLast ? 'whole' : isFirst ? 'start' : isLast ? 'end' : 'middle';
      slots[lane] = { entry, piece, isNamed: index === first };
    }
    const timed = entries.filter((entry) => !isLong(entry) && covers(entry, day)).sort((a, b) => a.startsAt.localeCompare(b.startsAt));
    return [...slots, ...timed.map((entry): MonthSlot => ({ entry, piece: 'whole', isNamed: true }))];
  });
}

export const keyOf = ({ eventId, occurrence }: CalendarEntry) => `${eventId}/${occurrence ?? ''}`;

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
