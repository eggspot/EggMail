import type { CalendarEvent } from '../api/types';
import type { Texts } from '../i18n';
import type { Formats } from '../i18n/formats';

const DAY_MS = 86_400_000;

export const dateOf = (day: string): Date => new Date(`${day.slice(0, 10)}T00:00:00`);

type Times = Pick<CalendarEvent, 'isAllDay' | 'start' | 'end' | 'startsAt' | 'endsAt'>;

export function eventTimeText({ isAllDay, start, end, startsAt, endsAt }: Times, formats: Formats, texts: Texts): string {
  if (isAllDay) {
    const [first, last] = [dateOf(start), new Date(dateOf(end).getTime() - DAY_MS / 2)];
    const isOneDay = first.toDateString() === last.toDateString();
    const days = isOneDay ? formats.longDay(first) : `${formats.longDay(first)} – ${formats.longDay(last)}`;
    return `${days}, ${texts.calendar.allDay}`;
  }
  const [from, until] = [new Date(startsAt), new Date(endsAt)];
  const isOneDay = from.toDateString() === until.toDateString();
  const ending = isOneDay ? formats.clock(until) : `${formats.longDay(until)}, ${formats.clock(until)}`;
  return `${formats.longDay(from)}, ${formats.clock(from)} – ${ending}`;
}
