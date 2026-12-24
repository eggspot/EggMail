import { describe, expect, it } from 'vitest';
import type { CalendarEntry, CalendarEvent } from '../src/api/types';
import { covers, daysOf, isLong, longEntriesIn, monthSlotsOf, moved, placedOn, startOfWeek, weekNumber } from '../src/lib/calendarDays';
import { clockChoices, forWholeSeries, isBackwards, timesAt, timesOf, withStart, writtenTimes } from '../src/lib/eventForm';
import { dayText, laterTimes, localTimeText } from '../src/lib/laterTimes';
import { readRepetition, writeRepetition } from '../src/lib/recurrence';
import { remindersIn } from '../src/state/reminders';

const THURSDAY = new Date(2026, 11, 24);

function entry(from: Date, minutes: number, change: Partial<CalendarEntry> = {}): CalendarEntry {
  const until = new Date(from.getTime() + minutes * 60_000);
  return {
    eventId: `e${from.getTime()}-${minutes}`,
    calendarId: 'c1',
    occurrence: null,
    summary: 'Call',
    location: null,
    startsAt: from.toISOString(),
    endsAt: until.toISOString(),
    start: from.toISOString(),
    end: until.toISOString(),
    isAllDay: false,
    isFree: false,
    isCancelled: false,
    isRepeating: false,
    reminders: [],
    hasAttendees: false,
    isOrganizer: true,
    myAnswer: null,
    isOwn: true,
    isPrivate: false,
    mayOpen: true,
    ...change,
  };
}
const at = (hour: number, minute = 0) => new Date(2026, 11, 24, hour, minute);

describe('days of the calendar', () => {
  it('begin the week on the day a person chose', () => {
    expect(dayText(startOfWeek(THURSDAY, 'monday'))).toBe('2026-12-21');
    expect(dayText(startOfWeek(THURSDAY, 'sunday'))).toBe('2026-12-20');
    expect(dayText(startOfWeek(THURSDAY, 'saturday'))).toBe('2026-12-19');
  });

  it('are whole weeks around a month', () => {
    const days = daysOf('month', THURSDAY, 'monday');
    expect(days).toHaveLength(35);
    expect(daysOf('month', new Date(2027, 4, 1), 'monday')).toHaveLength(42);
    expect(daysOf('month', new Date(2027, 1, 1), 'monday')).toHaveLength(28);
    expect(dayText(days[0] as Date)).toBe('2026-11-30');
    expect(daysOf('week', THURSDAY, 'monday')).toHaveLength(7);
    expect(daysOf('day', THURSDAY, 'monday')).toHaveLength(1);
  });

  it('move by what is shown, and never skip a short month', () => {
    expect(dayText(moved('month', new Date(2027, 0, 31), 1))).toBe('2027-02-01');
    expect(dayText(moved('week', THURSDAY, -1))).toBe('2026-12-17');
    expect(dayText(moved('day', THURSDAY, 1))).toBe('2026-12-25');
  });

  it('have the number of their week', () => {
    expect(weekNumber(THURSDAY)).toBe(52);
    expect(weekNumber(new Date(2027, 0, 1))).toBe(53);
    expect(weekNumber(new Date(2027, 0, 4))).toBe(1);
  });

  it('know which events they show', () => {
    const allDay = entry(at(0), 1440, { isAllDay: true, start: '2026-12-24', end: '2026-12-26' });
    expect(isLong(allDay)).toBe(true);
    expect([23, 24, 25, 26].map((day) => covers(allDay, new Date(2026, 11, day)))).toEqual([false, true, true, false]);
    const late = entry(at(23), 120);
    expect([24, 25].map((day) => covers(late, new Date(2026, 11, day)))).toEqual([true, true]);
    const untilMidnight = entry(at(23), 60);
    expect(covers(untilMidnight, new Date(2026, 11, 25))).toBe(false);
  });
});

describe('events of several days', () => {
  const week = daysOf('week', THURSDAY, 'monday');
  const fair = entry(at(0), 1440, { eventId: 'fair', isAllDay: true, start: '2026-12-24', end: '2026-12-29' });
  const trip = entry(at(0), 1440, { eventId: 'trip', isAllDay: true, start: '2026-12-23', end: '2026-12-25' });

  it('keep one line through the week', () => {
    const placed = longEntriesIn(week, [fair, trip, entry(at(9), 60)]);
    expect(placed.map(({ entry: { eventId }, first, count, lane, beginsEarlier, endsLater }) => [eventId, first, count, lane, beginsEarlier, endsLater])).toEqual([
      ['trip', 2, 2, 0, false, false],
      ['fair', 3, 4, 1, false, true],
    ]);
  });

  it('are drawn in every day of a month they cover, before the others', () => {
    const slots = monthSlotsOf(week, [entry(at(9), 60, { eventId: 'call' }), fair, trip]);
    const shown = slots.map((day) => day.map((slot) => slot && `${slot.entry.eventId} ${slot.piece}`));
    expect(shown.slice(2, 5)).toEqual([['trip start'], ['trip end', 'fair start', 'call whole'], [null, 'fair middle']]);
    expect(slots[4]?.[1]?.isNamed).toBe(false);
  });
});

describe('events at the same time', () => {
  it('stand side by side, and others keep the whole width', () => {
    const placed = placedOn(THURSDAY, [entry(at(9), 60), entry(at(9, 30), 60), entry(at(10, 15), 30), entry(at(14), 60)]);
    expect(placed.map(({ from, lane, lanes }) => [from, lane, lanes])).toEqual([
      [540, 0, 2],
      [570, 1, 2],
      [615, 0, 2],
      [840, 0, 1],
    ]);
  });

  it('are cut at midnight and stay large enough to be seen', () => {
    const [late, short] = [entry(at(23), 180), entry(at(8), 0)];
    expect(placedOn(THURSDAY, [late])[0]).toMatchObject({ from: 1380, length: 60 });
    expect(placedOn(THURSDAY, [short])[0]).toMatchObject({ from: 480, length: 20 });
    expect(placedOn(new Date(2026, 11, 25), [late])[0]).toMatchObject({ from: 0, length: 120 });
  });
});

describe('repeating events', () => {
  const start = new Date(2026, 11, 24, 9);

  it('are recognized however the rule was written', () => {
    expect(readRepetition(null, start).repetition).toBe('never');
    expect(readRepetition('FREQ=WEEKLY;BYDAY=TH;WKST=MO', start).repetition).toBe('weekly');
    expect(readRepetition('FREQ=WEEKLY;BYDAY=FR,TH', start).repetition).toBe('custom');
    expect(readRepetition('INTERVAL=2;FREQ=WEEKLY', start).repetition).toBe('fortnightly');
    expect(readRepetition('FREQ=MONTHLY;BYMONTHDAY=24', start).repetition).toBe('monthly');
    expect(readRepetition('FREQ=WEEKLY;BYDAY=MO,TU,WE,TH,FR', start).repetition).toBe('weekdays');
  });

  it('end on the last day a person named', () => {
    const rule = writeRepetition({ repetition: 'weekly', until: '2027-01-31', isAllDay: false, known: null }) ?? '';
    expect(rule).toMatch(/^FREQ=WEEKLY;UNTIL=202701(?:31|30)T\d{6}Z$|^FREQ=WEEKLY;UNTIL=20270201T\d{6}Z$/);
    expect(readRepetition(rule, start)).toEqual({ repetition: 'weekly', until: '2027-01-31' });
    const allDay = writeRepetition({ repetition: 'daily', until: '2027-01-31', isAllDay: true, known: null });
    expect(allDay).toBe('FREQ=DAILY;UNTIL=20270131');
    expect(readRepetition(allDay ?? '', start).until).toBe('2027-01-31');
  });

  it('keep a rule this page cannot write', () => {
    const known = 'FREQ=MONTHLY;BYDAY=2TU';
    expect(writeRepetition({ repetition: 'custom', until: '', isAllDay: false, known })).toBe(known);
    expect(writeRepetition({ repetition: 'never', until: '', isAllDay: false, known })).toBeUndefined();
  });
});

describe('the start of an event', () => {
  it('moves its end along', () => {
    const times = timesAt(at(22, 30), 60);
    expect(withStart(times, { startClock: '23:30' })).toMatchObject({ startDay: '2026-12-24', endDay: '2026-12-25', endClock: '00:30' });
    expect(withStart(times, { startDay: '2026-12-31' })).toMatchObject({ endDay: '2026-12-31', endClock: '23:30' });
  });

  it('is chosen in quarters of an hour, and an odd time stays', () => {
    expect(clockChoices('09:00')).toHaveLength(96);
    expect(clockChoices('09:07').slice(36, 39)).toEqual(['09:00', '09:07', '09:15']);
  });
});

describe('the times of an event', () => {
  const event = { isAllDay: false, timeZone: 'Asia/Tokyo', start: '2026-12-24T09:00:00', end: '2026-12-24T10:30:00' } as CalendarEvent;

  it('stay in the zone the event has', () => {
    expect(timesOf(event)).toMatchObject({ startDay: '2026-12-24', startClock: '09:00', endClock: '10:30', timeZone: 'Asia/Tokyo' });
    expect(writtenTimes(timesOf(event))).toEqual({ start: '2026-12-24T09:00', end: '2026-12-24T10:30', timeZone: 'Asia/Tokyo' });
  });

  it('name the last day of an event of whole days, not the day after', () => {
    const times = timesOf({ ...event, isAllDay: true, timeZone: null, start: '2026-12-24', end: '2026-12-26' });
    expect(times).toMatchObject({ startDay: '2026-12-24', endDay: '2026-12-25' });
    expect(writtenTimes(times)).toEqual({ start: '2026-12-24', end: '2026-12-26' });
  });

  it('cannot end before they start', () => {
    const times = timesAt(at(9), 60);
    expect(isBackwards(times)).toBe(false);
    expect(isBackwards({ ...times, endClock: '08:00' })).toBe(true);
    expect(isBackwards({ ...times, isAllDay: true, endClock: '08:00' })).toBe(false);
  });

  it('move every day of a series by what was changed on one of them', () => {
    const [first, third] = [timesAt(new Date(2026, 11, 1, 9), 60), timesAt(new Date(2026, 11, 15, 9), 60)];
    const later = { ...third, startDay: '2026-12-16', endDay: '2026-12-16', startClock: '10:00', endClock: '11:00' };
    expect(forWholeSeries(later, third, first)).toMatchObject({ startDay: '2026-12-02', endDay: '2026-12-02', startClock: '10:00' });
  });
});

describe('times to come back to a message', () => {
  const choices = (now: Date) => laterTimes(now).map(({ choice, at: time }) => [choice, localTimeText(time)]);

  it('fit the time of the day and the week', () => {
    expect(choices(at(9))).toEqual([
      ['today', '2026-12-24T18:00'],
      ['tomorrow', '2026-12-25T08:00'],
      ['weekend', '2026-12-26T08:00'],
      ['monday', '2026-12-28T08:00'],
    ]);
    expect(choices(at(20)).map(([choice]) => choice)).toEqual(['tomorrow', 'weekend', 'monday']);
    expect(choices(new Date(2026, 11, 27, 9)).map(([choice]) => choice)).toEqual(['today', 'tomorrow']);
  });
});

describe('reminders', () => {
  it('are due once, and not for events a person declined', () => {
    const [now, soon] = [at(9).getTime(), at(9, 5).getTime()];
    const meeting = entry(at(9, 12), 30, { reminders: [10, 60] });
    expect(remindersIn([meeting], now, soon).map(({ at: time }) => time)).toEqual([at(9, 2).getTime()]);
    expect(remindersIn([{ ...meeting, myAnswer: 'declined' }], now, soon)).toEqual([]);
    expect(remindersIn([{ ...meeting, isCancelled: true }], now, soon)).toEqual([]);
  });
});
