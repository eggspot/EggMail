import type { Texts } from './en';

const MINUTE = 60_000;
const HOUR = 60 * MINUTE;
const DAY = 24 * HOUR;
const UNITS = ['B', 'KB', 'MB', 'GB', 'TB'];

export interface Formats {
  listTime: (iso: string) => string;
  messageTime: (iso: string) => string;
  fullTime: (iso: string) => string;
  moment: (iso: string) => string;
  clock: (date: Date) => string;
  longDay: (date: Date) => string;
  weekday: (date: Date) => string;
  month: (date: Date) => string;
  week: (first: Date, last: Date) => string;
  shortMonth: (date: Date) => string;
  shortWeek: (first: Date, last: Date) => string;
  shortDay: (date: Date) => string;
  dayName: (date: Date) => string;
  weekdayLetter: (date: Date) => string;
  day: (iso: string) => string;
  ago: (iso: string) => string;
  duration: (milliseconds: number) => string;
  bytes: (bytes: number) => string;
  number: (value: number) => string;
  percent: (share: number) => string;
  names: (names: string[]) => string;
}

function startOfDay(date: Date): number {
  return new Date(date.getFullYear(), date.getMonth(), date.getDate()).getTime();
}

function daysAgo(date: Date, now: Date): number {
  return Math.round((startOfDay(now) - startOfDay(date)) / DAY);
}

export function formatsOf(texts: Texts, clockNow: () => Date = () => new Date()): Formats {
  const { locale, shortestMonth } = texts;
  const time = new Intl.DateTimeFormat(locale, { hour: '2-digit', minute: '2-digit', hourCycle: 'h23' });
  const day = new Intl.DateTimeFormat(locale, { day: 'numeric', month: 'short' });
  const dayOfYear = new Intl.DateTimeFormat(locale, { day: 'numeric', month: 'short', year: 'numeric' });
  const full = new Intl.DateTimeFormat(locale, { dateStyle: 'full', timeStyle: 'short', hourCycle: 'h23' });
  const moment = new Intl.DateTimeFormat(locale, {
    weekday: 'short',
    day: 'numeric',
    month: 'short',
    hour: '2-digit',
    minute: '2-digit',
    hourCycle: 'h23',
  });
  const longDay = new Intl.DateTimeFormat(locale, { weekday: 'long', day: 'numeric', month: 'long', year: 'numeric' });
  const weekday = new Intl.DateTimeFormat(locale, { weekday: 'short' });
  const dayWithName = new Intl.DateTimeFormat(locale, { weekday: 'short', day: 'numeric', month: 'short', year: 'numeric' });
  const monthShort = new Intl.DateTimeFormat(locale, { month: shortestMonth, year: 'numeric' });
  const dayShort = new Intl.DateTimeFormat(locale, { weekday: 'short', day: 'numeric', month: shortestMonth });
  const dayShortest = new Intl.DateTimeFormat(locale, { day: 'numeric', month: shortestMonth });
  const letter = new Intl.DateTimeFormat(locale, { weekday: 'narrow' });
  const week = new Intl.DateTimeFormat(locale, { day: 'numeric', month: 'long', year: 'numeric' });
  const month = new Intl.DateTimeFormat(locale, { month: 'long', year: 'numeric' });
  const relative = new Intl.RelativeTimeFormat(locale, { numeric: 'auto' });
  const number = new Intl.NumberFormat(locale);
  const short = new Intl.NumberFormat(locale, { maximumFractionDigits: 1 });
  const percent = new Intl.NumberFormat(locale, { style: 'percent' });
  const list = new Intl.ListFormat(locale, { type: 'unit', style: 'short' });
  const unit = (name: 'minute' | 'hour') => new Intl.NumberFormat(locale, { style: 'unit', unit: name, unitDisplay: 'long' });

  const dayText = (date: Date, now: Date) => {
    if (daysAgo(date, now) === 1) return texts.yesterday;
    return (date.getFullYear() === now.getFullYear() ? day : dayOfYear).format(date);
  };

  return {
    listTime: (iso) => {
      const [date, now] = [new Date(iso), clockNow()];
      return daysAgo(date, now) === 0 ? time.format(date) : dayText(date, now);
    },
    messageTime: (iso) => {
      const [date, now] = [new Date(iso), clockNow()];
      return daysAgo(date, now) === 0 ? time.format(date) : `${dayText(date, now)}, ${time.format(date)}`;
    },
    fullTime: (iso) => full.format(new Date(iso)),
    moment: (iso) => moment.format(new Date(iso)),
    clock: (date) => time.format(date),
    longDay: (date) => longDay.format(date),
    weekday: (date) => weekday.format(date),
    month: (date) => month.format(date),
    week: (first, last) => week.formatRange(first, last),
    shortMonth: (date) => monthShort.format(date),
    shortWeek: (first, last) => {
      const isOneMonth = first.getMonth() === last.getMonth();
      return `${isOneMonth ? first.getDate() : dayShortest.format(first)} – ${dayShortest.format(last)}`;
    },
    shortDay: (date) => dayShort.format(date),
    dayName: (date) => dayWithName.format(date),
    weekdayLetter: (date) => letter.format(date),
    day: (iso) => {
      const [date, now] = [new Date(iso), clockNow()];
      return daysAgo(date, now) <= 1 ? relative.format(-daysAgo(date, now), 'day') : dayOfYear.format(date);
    },
    ago: (iso) => {
      const [date, now] = [new Date(iso), clockNow()];
      const passed = now.getTime() - date.getTime();
      if (Math.abs(passed) < HOUR) return relative.format(-Math.round(passed / MINUTE), 'minute');
      if (Math.abs(passed) < DAY) return relative.format(-Math.round(passed / HOUR), 'hour');
      if (Math.abs(passed) < 14 * DAY) return relative.format(-daysAgo(date, now), 'day');
      return dayOfYear.format(date);
    },
    duration: (milliseconds) => {
      const minutes = Math.max(1, Math.round(milliseconds / MINUTE));
      return minutes < 90 ? unit('minute').format(minutes) : unit('hour').format(Math.round(minutes / 60));
    },
    bytes: (bytes) => {
      let [value, step] = [Math.max(0, bytes), 0];
      while (value >= 1000 && step < UNITS.length - 1) [value, step] = [value / 1024, step + 1];
      return `${value >= 10 || step === 0 ? number.format(Math.round(value)) : short.format(value)} ${UNITS[step]}`;
    },
    number: (value) => number.format(value),
    percent: (share) => percent.format(Math.min(1, Math.max(0, share))),
    names: (names) => list.format(names),
  };
}
