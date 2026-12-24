import type { CalendarEvent, EventBody } from '../api/types';
import { addDays } from './calendarDays';
import { dateOf } from './eventText';
import { clockText, dayText } from './laterTimes';

export interface EventTimes {
  isAllDay: boolean;
  startDay: string;
  startClock: string;
  endDay: string;
  endClock: string;
  timeZone: string;
}

export const ownTimeZone = () => Intl.DateTimeFormat().resolvedOptions().timeZone;

export function timesAt(start: Date, minutes: number): EventTimes {
  const end = new Date(start.getTime() + minutes * 60_000);
  return {
    isAllDay: false,
    startDay: dayText(start),
    startClock: clockText(start),
    endDay: dayText(end),
    endClock: clockText(end),
    timeZone: ownTimeZone(),
  };
}

export function timesOf(event: CalendarEvent): EventTimes {
  if (event.isAllDay) {
    const last = addDays(dateOf(event.end), -1);
    const clocks = { startClock: '09:00', endClock: '10:00' };
    return { isAllDay: true, startDay: event.start, endDay: dayText(last), ...clocks, timeZone: ownTimeZone() };
  }
  if (event.timeZone) {
    const [startDay = '', startClock = ''] = event.start.split('T');
    const [endDay = '', endClock = ''] = event.end.split('T');
    const { timeZone } = event;
    return { isAllDay: false, startDay, startClock: startClock.slice(0, 5), endDay, endClock: endClock.slice(0, 5), timeZone };
  }
  const start = new Date(event.startsAt);
  return timesAt(start, (new Date(event.endsAt).getTime() - start.getTime()) / 60_000);
}

export function isBackwards({ isAllDay, startDay, startClock, endDay, endClock }: EventTimes): boolean {
  return isAllDay ? endDay < startDay : `${endDay}T${endClock}` < `${startDay}T${startClock}`;
}

export function writtenTimes(times: EventTimes): Pick<EventBody, 'start' | 'end' | 'timeZone'> {
  const { isAllDay, startDay, startClock, endDay, endClock, timeZone } = times;
  if (isAllDay) return { start: startDay, end: dayText(addDays(dateOf(endDay), 1)) };
  return { start: `${startDay}T${startClock}`, end: `${endDay}T${endClock}`, timeZone };
}

const DAY_MS = 86_400_000;
const daysBetween = (from: string, to: string) => Math.round((dateOf(to).getTime() - dateOf(from).getTime()) / DAY_MS);

export function forWholeSeries(times: EventTimes, occurrence: EventTimes, first: EventTimes): EventTimes {
  const back = daysBetween(occurrence.startDay, first.startDay);
  const shift = (day: string) => dayText(addDays(dateOf(day), back));
  return { ...times, startDay: shift(times.startDay), endDay: shift(times.endDay) };
}
