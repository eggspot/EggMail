import { Each, createRef, derived, listenTo, onShown, state } from 'eggmail-ui';
import type { Live } from 'eggmail-ui';
import { useFormats, useText } from '../../i18n';
import { isLong, isSameDay, keyOf, monthSlotsOf, weeksOf } from '../../lib/calendarDays';
import type { MonthSlot } from '../../lib/calendarDays';
import { today } from '../../lib/clock';
import { dayText } from '../../lib/laterTimes';
import { isPhone } from '../../lib/screen';
import { EntryButton } from './EntryButton';
import type { GridProps } from './TimeGrid';

const USUALLY_FIT = 3;
const NUMBER_HEIGHT = 34;
const ENTRY_HEIGHT = 24;
const FIRST_HOUR = 9;

interface MonthGridProps extends GridProps {
  chosen: Live<Date>;
  onPick: (day: Date) => void;
}

function fittingEntries(weekCount: Live<number>) {
  const grid = createRef<HTMLDivElement>();
  const height = state(0);
  const measure = () => height.set(grid.current?.clientHeight ?? 0);
  onShown(measure);
  listenTo(window, 'resize', measure);
  const count = derived(() => {
    if (!height()) return USUALLY_FIT;
    return Math.max(1, Math.floor((height() / weekCount() - NUMBER_HEIGHT) / ENTRY_HEIGHT));
  });
  return { grid, count };
}

export function MonthGrid({ days, chosen, entries, colorOf, onOpen, onCreate, onShowDay, onPick }: MonthGridProps) {
  const { calendar: words } = useText();
  const { weekday, longDay } = useFormats();
  const weeks = derived(() => weeksOf(days()));
  const fit = fittingEntries(() => weeks().length);
  const slots = derived(() => new Map(weeks().flatMap((week) => monthSlotsOf(week, entries()).map((own, index) => [dayText(week[index] as Date), own]))));
  const looks = (day: Date) =>
    [
      'month-cell',
      day.getMonth() !== chosen().getMonth() && 'is-outside',
      isSameDay(day, new Date(today())) && 'is-today',
      isSameDay(day, chosen()) && 'is-picked',
    ]
      .filter(Boolean)
      .join(' ');
  const keyOfSlot = (slot: MonthSlot | null, index: number) => (slot ? keyOf(slot.entry) : `free-${index}`);
  return (
    <>
      <div class="month-head" aria-hidden="true">
        <Each of={() => days().slice(0, 7)} by={dayText}>
          {(day) => <span>{() => weekday(day())}</span>}
        </Each>
      </div>
      <div class="month-grid" ref={fit.grid}>
        <Each of={days} by={dayText}>
          {(day) => {
            const own = derived(() => slots().get(dayText(day())) ?? []);
            const shown = derived(() => (own().length > fit.count() ? own().slice(0, Math.max(1, fit.count() - 1)) : own()));
            const hiddenCount = derived(() => own().slice(shown().length).filter(Boolean).length);
            return (
              <div
                class={() => looks(day())}
                role="group"
                aria-label={() => longDay(day())}
                onClick={() => {
                  const start = day();
                  if (isPhone()) onPick(start);
                  else onCreate(new Date(start.getFullYear(), start.getMonth(), start.getDate(), FIRST_HOUR));
                }}
              >
                <button
                  type="button"
                  class="month-num"
                  aria-label={() => longDay(day())}
                  aria-current={() => (isSameDay(day(), new Date(today())) ? 'date' : undefined)}
                  onClick={(event) => {
                    event.stopPropagation();
                    if (isPhone()) onPick(day());
                    else onShowDay(day());
                  }}
                >
                  {() => day().getDate()}
                </button>
                <Each of={() => shown().map((slot, index) => ({ slot, key: keyOfSlot(slot, index) }))} by={({ key }) => key}>
                  {(each) => () => {
                    const { slot } = each();
                    if (!slot) return <span class="day-entry is-free" aria-hidden="true" />;
                    const { entry, piece, isNamed } = slot;
                    return (
                      <EntryButton
                        entry={entry}
                        color={colorOf(entry.calendarId)}
                        class="day-entry"
                        showsTime={!isLong(entry)}
                        piece={piece}
                        isNamed={isNamed}
                        onOpen={onOpen}
                      />
                    );
                  }}
                </Each>
                {() =>
                  hiddenCount() > 0 && (
                    <button
                      type="button"
                      class="more-entries"
                      aria-label={`${words.more(hiddenCount())}: ${longDay(day())}`}
                      onClick={(event) => {
                        event.stopPropagation();
                        onShowDay(day());
                      }}
                    >
                      {words.more(hiddenCount())}
                    </button>
                  )
                }
              </div>
            );
          }}
        </Each>
      </div>
    </>
  );
}
