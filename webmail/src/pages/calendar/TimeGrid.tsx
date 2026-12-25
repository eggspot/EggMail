import { Each, createRef, derived, effect, every, onShown, state } from 'eggmail-ui';
import type { Live } from 'eggmail-ui';
import type { CalendarEntry, LabelColor } from '../../api/types';
import { useFormats, useText } from '../../i18n';
import { MINUTES_OF_DAY, isSameDay, keyOf, longEntriesIn, placedOn } from '../../lib/calendarDays';
import type { LongEntry, PlacedEntry } from '../../lib/calendarDays';
import { dayText } from '../../lib/laterTimes';
import { EntryButton } from './EntryButton';

const HOURS = Array.from({ length: 24 }, (_, hour) => hour);
const FIRST_SHOWN_HOUR = 7;
const LABEL_ROOM = 12;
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

export function TimeGrid({ days, entries, colorOf, onOpen, onCreate, onShowDay }: GridProps) {
  const { calendar: words } = useText();
  const { clock, longDay, weekday } = useFormats();
  const scroller = createRef<HTMLDivElement>();
  const now = state(new Date());
  every(MINUTE_MS, () => now.set(new Date()));
  onShown(() => {
    const box = scroller.current;
    if (box) box.scrollTop = (box.scrollHeight * FIRST_SHOWN_HOUR) / HOURS.length - LABEL_ROOM;
  });
  const isToday = (day: Date) => isSameDay(day, now());
  const long = derived(() => longEntriesIn(days(), entries()));
  const laneCount = derived(() => Math.max(1, ...long().map(({ lane }) => lane + 1)));
  return (
    <div class="time-grid" data-days={() => days().length}>
      <div class="time-head">
        <div class="week-days">
          <span />
          <Each of={days} by={dayText}>
            {(day) => (
              <button type="button" class={() => `week-day${isToday(day()) ? ' is-today' : ''}`} aria-label={() => longDay(day())} onClick={() => onShowDay(day())}>
                <span>{() => weekday(day())}</span>
                <b>{() => day().getDate()}</b>
              </button>
            )}
          </Each>
        </div>
        <div class="week-allday">
          <span class="gutter-label">{words.allDay}</span>
          <Each of={days} by={dayText}>
            {(day, index) => (
              <AllDayCell label={() => `${words.newEvent}: ${longDay(day())}`} column={index} lanes={laneCount} onCreate={() => onCreate(day(), true)} />
            )}
          </Each>
          <Each of={long} by={({ entry }) => keyOf(entry)}>
            {(each) => () => <AllDayEntry placed={each()} color={colorOf(each().entry.calendarId)} onOpen={onOpen} />}
          </Each>
        </div>
      </div>
      <div class="time-body" ref={scroller}>
        <div class="time-hours" aria-hidden="true">
          {HOURS.map((hour) => (
            <span class="hour">{hour > 0 && clock(new Date(2000, 0, 1, hour))}</span>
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

interface AllDayCellProps {
  label: Live<string>;
  column: Live<number>;
  lanes: Live<number>;
  onCreate: () => void;
}

function AllDayCell({ label, column, lanes, onCreate }: AllDayCellProps) {
  const box = createRef<HTMLButtonElement>();
  const drawn = <button ref={box} type="button" class="allday-cell" tabIndex={-1} aria-label={label} onClick={onCreate} />;
  effect(() => box.current?.style.setProperty('grid-area', `1 / ${column() + 2} / span ${lanes()} / span 1`));
  return drawn;
}

function AllDayEntry({ placed, color, onOpen }: { placed: LongEntry; color: LabelColor; onOpen: (entry: CalendarEntry) => void }) {
  const { entry, first, count, lane, beginsEarlier, endsLater } = placed;
  const piece = beginsEarlier && endsLater ? 'middle' : beginsEarlier ? 'end' : endsLater ? 'start' : 'whole';
  const box = createRef<HTMLButtonElement>();
  const drawn = <EntryButton entry={entry} color={color} class="day-entry" showsTime={false} piece={piece} box={box} onOpen={onOpen} />;
  box.current?.style.setProperty('grid-area', `${lane + 1} / ${first + 2} / span 1 / span ${count}`);
  return drawn;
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
    <div class={() => `day-column${isSameDay(day(), now()) ? ' is-today' : ''}`} role="group" aria-label={() => longDay(day())} onClick={create}>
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
