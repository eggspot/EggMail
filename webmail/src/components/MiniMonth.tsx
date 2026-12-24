import { Each, derived, state, uniqueId } from 'eggmail-ui';
import type { Live } from 'eggmail-ui';
import type { FirstWeekday } from '../api/types';
import { useFormats, useText } from '../i18n';
import { daysOf, isSameDay, moved, weeksOf } from '../lib/calendarDays';
import { today } from '../lib/clock';
import { dayText } from '../lib/laterTimes';
import { IconButton } from './Button';

interface MiniMonthProps {
  chosen: Live<Date>;
  weekStartsOn: Live<FirstWeekday>;
  isMarked: (day: Date) => boolean;
  onChoose: (day: Date) => void;
}

export function MiniMonth({ chosen, weekStartsOn, isMarked, onChoose }: MiniMonthProps) {
  const { calendar: words } = useText();
  const { month, longDay, weekdayLetter } = useFormats();
  const titleId = uniqueId();
  const turned = state<{ from: string; month: Date } | null>(null);
  const shown = derived(() => {
    const own = turned();
    return own?.from === dayText(chosen()) ? own.month : chosen();
  });
  const turn = (step: 1 | -1) => turned.set({ from: dayText(chosen()), month: moved('month', shown(), step) });
  const weeks = derived(() => weeksOf(daysOf('month', shown(), weekStartsOn())));
  const looksOf = (day: Date) => {
    const isOutside = day.getMonth() !== shown().getMonth();
    const isToday = isSameDay(day, new Date(today()));
    return ['mini-day', isOutside && 'is-outside', isToday && 'is-today', isMarked(day) && 'is-marked'].filter(Boolean).join(' ');
  };
  return (
    <section class="mini-month" aria-labelledby={titleId}>
      <div class="mini-head">
        <strong id={titleId}>{() => month(shown())}</strong>
        <IconButton isSmall icon="chevron-left" label={words.monthBefore} onClick={() => turn(-1)} />
        <IconButton isSmall icon="chevron-right" label={words.monthAfter} onClick={() => turn(1)} />
      </div>
      <div class="mini-row" aria-hidden="true">
        <Each of={() => weeks()[0] ?? []} by={dayText}>
          {(day) => <span class="mini-weekday">{() => weekdayLetter(day())}</span>}
        </Each>
      </div>
      <Each of={weeks} by={(week) => dayText(week[0] as Date)}>
        {(week) => (
          <div class="mini-row">
            <Each of={week} by={dayText}>
              {(day) => (
                <button
                  type="button"
                  class={() => looksOf(day())}
                  aria-label={() => longDay(day())}
                  aria-current={() => (isSameDay(day(), new Date(today())) ? 'date' : undefined)}
                  aria-pressed={() => isMarked(day())}
                  onClick={() => onChoose(day())}
                >
                  {() => day().getDate()}
                </button>
              )}
            </Each>
          </div>
        )}
      </Each>
    </section>
  );
}
