import { effect, onEnd } from 'eggmail-ui';
import { personal } from '../api/mail';
import type { CalendarEntry } from '../api/types';
import { formatsOf } from '../i18n/formats';
import type { App } from './app';

const LOOK_AGAIN_MS = 300_000;
const AHEAD_MS = 2 * 86_400_000;
const SHOWN_MS = 60_000;

export interface DueReminder {
  key: string;
  at: number;
  entry: CalendarEntry;
}

export function remindersIn(entries: CalendarEntry[], from: number, until: number): DueReminder[] {
  return entries
    .filter((entry) => entry.isOwn && !entry.isCancelled && entry.myAnswer !== 'declined')
    .flatMap((entry) =>
      entry.reminders.map((minutes) => ({
        key: `${entry.eventId}/${entry.occurrence ?? ''}/${minutes}`,
        at: new Date(entry.startsAt).getTime() - minutes * 60_000,
        entry,
      })),
    )
    .filter(({ at }) => at > from && at <= until);
}

export function remindOfEvents({ toasts, language }: App): void {
  const timers = new Map<string, ReturnType<typeof setTimeout>>();
  const tell = ({ key, entry }: DueReminder) => {
    timers.delete(key);
    const { calendar } = language.texts;
    const text = calendar.reminder(entry.summary || calendar.noTitle, formatsOf(language.texts).clock(new Date(entry.startsAt)));
    toasts.show(text, undefined, SHOWN_MS);
    if (!document.hasFocus() && 'Notification' in window && Notification.permission === 'granted') new Notification(text, { tag: key });
  };
  const look = async () => {
    const now = Date.now();
    const range = [now, now + AHEAD_MS].map((time) => new Date(time).toISOString()) as [string, string];
    const entries = await personal.entries(...range).catch(() => null);
    if (!entries) return;
    for (const timer of timers.values()) clearTimeout(timer);
    timers.clear();
    for (const due of remindersIn(entries, now, now + LOOK_AGAIN_MS)) {
      timers.set(due.key, setTimeout(() => tell(due), due.at - now));
    }
  };
  effect(() => {
    void look();
    const watch = setInterval(() => void look(), LOOK_AGAIN_MS);
    onEnd(() => {
      clearInterval(watch);
      for (const timer of timers.values()) clearTimeout(timer);
    });
  });
}
