import { Each, createRef, derived, every, onShown, state } from 'eggmail-ui';
import type { Live } from 'eggmail-ui';
import type { CalendarEntry, LabelColor } from '../../api/types';
import { useFormats, useText } from '../../i18n';
import { MINUTES_OF_DAY, covers, isLong, isSameDay, placedOn } from '../../lib/calendarDays';
import type { PlacedEntry } from '../../lib/calendarDays';
import { dayText } from '../../lib/laterTimes';
import { EntryButton } from './EntryButton';

const HOURS = Array.from({ length: 24 }, (_, hour) => hour);
const FIRST_SHOWN_HOUR = 7;
const HALF_HOUR = 30;
const MINUTE_MS = 60_000;

export interface GridProps {
  days: Live<Date[]>;
  entries: Live<CalendarEntry[]>;
  colorOf: (calendarId: string) => LabelColor;
  onOpen: (entry: CalendarEntry) => void;
  onCreate: (start: Date, isAllDay?: boolean) => void;
  onShowDay: (day: Date) => void;
}

const keyOf = ({ eventId, occurrence }: CalendarEntry) => `${eventId}/${occurrence ?? ''}`;

export function TimeGrid({ days, entries, colorOf, onOpen, onCreate, onShowDay }: GridProps) {
  const { calendar: words } = useText();
  const { clock, longDay, weekday } = useFormats();
  const scroller = createRef<HTMLDivElement>();
  const now = state(new Date());
  every(MINUTE_MS, () => now.set(new Date()));
  onShown(() => {
    const box = scroller.current;
    if (box) box.scrollTop = (box.scrollHeight * FIRST_SHOWN_HOUR) / HOURS.length;
  });
  const isToday = (day: Date) => isSameDay(day, now());
  return (
    <div class="time-grid" data-days={() => days().length}>
      <div class="time-head">
        <span class="time-label">{words.allDay}</span>
        <Each of={days} by={dayText}>
          {(day) => (
            <div class={() => `day-head${isToday(day()) ? ' is-today' : ''}`}>
              <button type="button" class="day-name" onClick={() => onShowDay(day())}>
                <span>{() => weekday(day())}</span> <strong>{() => day().getDate()}</strong>
              </button>
              <Each of={() => entries().filter((entry) => isLong(entry) && covers(entry, day()))} by={keyOf}>
                {(entry) => () => (
                  <EntryButton entry={entry()} color={colorOf(entry().calendarId)} class="day-entry" showsTime={false} onOpen={onOpen} />
                )}
              </Each>
              <button type="button" class="day-add" tabIndex={-1} aria-label={() => `${words.newEvent}: ${longDay(day())}`} onClick={() => onCreate(day(), true)} />
            </div>
          )}
        </Each>
      </div>
      <div class="time-body" ref={scroller}>
        <div class="time-hours" aria-hidden="true">
          {HOURS.map((hour) => (
            <span class="time-label">{hour > 0 && clock(new Date(2000, 0, 1, hour))}</span>
          ))}
        </div>
        <Each of={days} by={dayText}>
          {(day) => (
            <DayColumn
              day={day}
              now={now}
              placed={derived(() => placedOn(day(), entries()))}
              colorOf={colorOf}
              onOpen={onOpen}
              onCreate={onCreate}
            />
          )}
        </Each>
      </div>
    </div>
  );
}

interface DayColumnProps {
  day: Live<Date>;
  now: Live<Date>;
  placed: Live<PlacedEntry[]>;
  colorOf: (calendarId: string) => LabelColor;
  onOpen: (entry: CalendarEntry) => void;
  onCreate: (start: Date) => void;
}

function DayColumn({ day, now, placed, colorOf, onOpen, onCreate }: DayColumnProps) {
  const { longDay } = useFormats();
  const create = (event: MouseEvent & { currentTarget: HTMLElement }) => {
    const share = event.offsetY / (event.currentTarget.clientHeight || 1);
    const minute = Math.floor((share * MINUTES_OF_DAY) / HALF_HOUR) * HALF_HOUR;
    const start = day();
    onCreate(new Date(start.getFullYear(), start.getMonth(), start.getDate(), 0, minute));
  };
  return (
    <div class="day-column" role="group" aria-label={() => longDay(day())} onClick={create}>
      {() => isSameDay(day(), now()) && <NowLine now={now()} />}
      <Each of={placed} by={({ entry }) => keyOf(entry)}>
        {(each) => () => <TimeEntry placed={each()} color={colorOf(each().entry.calendarId)} onOpen={onOpen} />}
      </Each>
    </div>
  );
}

function NowLine({ now }: { now: Date }) {
  const line = createRef<HTMLSpanElement>();
  const drawn = <span class="now-line" ref={line} aria-hidden="true" />;
  line.current?.style.setProperty('--from', String(now.getHours() * 60 + now.getMinutes()));
  return drawn;
}

interface TimeEntryProps {
  placed: PlacedEntry;
  color: LabelColor;
  onOpen: (entry: CalendarEntry) => void;
}

function TimeEntry({ placed: { entry, from, length, lane, lanes }, color, onOpen }: TimeEntryProps) {
  const box = createRef<HTMLButtonElement>();
  const drawn = <EntryButton entry={entry} color={color} class="time-entry" showsTime box={box} onOpen={onOpen} />;
  for (const [name, value] of Object.entries({ from, length, lane, lanes })) {
    box.current?.style.setProperty(`--${name}`, String(value));
  }
  return drawn;
}
