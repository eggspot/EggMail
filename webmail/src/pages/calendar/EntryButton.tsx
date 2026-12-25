import { classes } from 'eggmail-ui';
import type { Ref } from 'eggmail-ui';
import type { CalendarEntry, LabelColor } from '../../api/types';
import { useFormats, useText } from '../../i18n';
import type { Piece } from '../../lib/calendarDays';

const MINUTE_MS = 60_000;
const SHORT_MINUTES = 40;

interface EntryButtonProps {
  entry: CalendarEntry;
  color: LabelColor;
  class: 'time-entry' | 'day-entry';
  showsTime: boolean;
  piece?: Piece;
  isNamed?: boolean;
  box?: Ref<HTMLButtonElement>;
  onOpen: (entry: CalendarEntry) => void;
}

export function useEntryText() {
  const { calendar } = useText();
  const { clock } = useFormats();
  return {
    titleOf: (entry: CalendarEntry) => (entry.mayOpen ? entry.summary || calendar.noTitle : calendar.hidden),
    timeOf: (entry: CalendarEntry) => (entry.isAllDay ? calendar.allDay : `${clock(new Date(entry.startsAt))} – ${clock(new Date(entry.endsAt))}`),
  };
}

export function looksOf(entry: CalendarEntry, color: LabelColor) {
  return classes(
    `color-${color}`,
    entry.isCancelled && 'is-cancelled',
    entry.myAnswer === 'declined' && 'is-cancelled',
    entry.myAnswer === 'waiting' && 'is-waiting',
    !entry.mayOpen && 'is-hidden-entry',
  )();
}

export function EntryButton({ entry, color, class: kind, showsTime, piece = 'whole', isNamed = true, box, onOpen }: EntryButtonProps) {
  const { clock } = useFormats();
  const { titleOf, timeOf } = useEntryText();
  const [title, time] = [titleOf(entry), timeOf(entry)];
  const isTimeEntry = kind === 'time-entry';
  const minutes = (new Date(entry.endsAt).getTime() - new Date(entry.startsAt).getTime()) / MINUTE_MS;
  const isShort = isTimeEntry && minutes < SHORT_MINUTES;
  const shownTime = isTimeEntry && !isShort ? time : clock(new Date(entry.startsAt));
  return (
    <button
      ref={box}
      type="button"
      class={classes(kind, looksOf(entry, color), piece !== 'whole' && `is-${piece}`, isShort && 'is-short')}
      title={[title, time, entry.location].filter(Boolean).join('\n')}
      aria-label={`${title}, ${time}`}
      onClick={(event) => {
        event.stopPropagation();
        if (entry.mayOpen) onOpen(entry);
      }}
    >
      {showsTime && <time>{shownTime}</time>}
      {isNamed && <b>{title}</b>}
      {entry.location && isTimeEntry && !isShort && <span class="entry-place">{entry.location}</span>}
    </button>
  );
}
