import { Each, derived } from 'eggmail-ui';
import type { Live } from 'eggmail-ui';
import { useFormats, useText } from '../../i18n';
import { covers, isLong, isSameDay } from '../../lib/calendarDays';
import { today } from '../../lib/clock';
import { dayText } from '../../lib/laterTimes';
import { EntryButton } from './EntryButton';
import type { GridProps } from './TimeGrid';

const MOST_IN_A_DAY = 3;
const FIRST_HOUR = 9;

export function MonthGrid({ days, month, entries, colorOf, onOpen, onCreate, onShowDay }: GridProps & { month: Live<number> }) {
  const { calendar: words } = useText();
  const { weekday, longDay } = useFormats();
  const isToday = (day: Date) => isSameDay(day, new Date(today()));
  return (
    <div class="month-grid">
      <Each of={() => days().slice(0, 7)} by={dayText}>
        {(day) => <span class="month-weekday">{() => weekday(day())}</span>}
      </Each>
      <Each of={days} by={dayText}>
        {(day) => {
          const own = derived(() => entries().filter((entry) => covers(entry, day())));
          const hiddenCount = derived(() => Math.max(0, own().length - MOST_IN_A_DAY));
          return (
            <div
              class={() => `month-day${isToday(day()) ? ' is-today' : ''}${day().getMonth() === month() ? '' : ' is-other'}`}
              role="group"
              aria-label={() => longDay(day())}
              onClick={() => {
                const start = day();
                onCreate(new Date(start.getFullYear(), start.getMonth(), start.getDate(), FIRST_HOUR));
              }}
            >
              <button
                type="button"
                class="day-name"
                aria-label={() => longDay(day())}
                onClick={(event) => {
                  event.stopPropagation();
                  onShowDay(day());
                }}
              >
                {() => day().getDate()}
              </button>
              <Each of={() => own().slice(0, MOST_IN_A_DAY)} by={({ eventId, occurrence }) => `${eventId}/${occurrence ?? ''}`}>
                {(entry) => () => (
                  <EntryButton entry={entry()} color={colorOf(entry().calendarId)} class="day-entry" showsTime={!isLong(entry())} onOpen={onOpen} />
                )}
              </Each>
              {() =>
                hiddenCount() > 0 && (
                  <button
                    type="button"
                    class="btn-link small"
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
  );
}
