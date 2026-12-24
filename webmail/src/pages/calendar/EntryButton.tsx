import { classes } from 'eggmail-ui';
import type { Ref } from 'eggmail-ui';
import type { CalendarEntry, LabelColor } from '../../api/types';
import { useFormats, useText } from '../../i18n';

interface EntryButtonProps {
  entry: CalendarEntry;
  color: LabelColor;
  class: string;
  showsTime: boolean;
  box?: Ref<HTMLButtonElement>;
  onOpen: (entry: CalendarEntry) => void;
}

export function EntryButton({ entry, color, class: kind, showsTime, box, onOpen }: EntryButtonProps) {
  const { calendar } = useText();
  const { clock } = useFormats();
  const title = entry.mayOpen ? entry.summary || calendar.noTitle : calendar.hidden;
  const time = entry.isAllDay ? calendar.allDay : `${clock(new Date(entry.startsAt))} – ${clock(new Date(entry.endsAt))}`;
  const looks = classes(
    kind,
    `color-${color}`,
    entry.isCancelled && 'is-cancelled',
    entry.myAnswer === 'declined' && 'is-cancelled',
    entry.myAnswer === 'waiting' && 'is-waiting',
    !entry.mayOpen && 'is-hidden-entry',
  );
  return (
    <button
      ref={box}
      type="button"
      class={looks}
      title={[title, time, entry.location].filter(Boolean).join('\n')}
      aria-label={`${title}, ${time}`}
      onClick={(event) => {
        event.stopPropagation();
        if (entry.mayOpen) onOpen(entry);
      }}
    >
      {showsTime && <span class="entry-time">{clock(new Date(entry.startsAt))}</span>}
      <strong>{title}</strong>
      {entry.location && kind === 'time-entry' && <span class="entry-place">{entry.location}</span>}
    </button>
  );
}
