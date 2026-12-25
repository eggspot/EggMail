import { Each, Show, derived } from 'eggmail-ui';
import type { Live } from 'eggmail-ui';
import type { Calendar, CalendarEntry, LabelColor } from '../../api/types';
import { useText } from '../../i18n';
import { keyOf } from '../../lib/calendarDays';
import { looksOf, useEntryText } from './EntryButton';

interface AgendaProps {
  title: Live<string>;
  entries: Live<CalendarEntry[]>;
  calendars: Live<Calendar[]>;
  colorOf: (calendarId: string) => LabelColor;
  dayOf?: (entry: CalendarEntry) => string;
  onOpen: (entry: CalendarEntry) => void;
}

export function Agenda({ title, entries, calendars, colorOf, dayOf, onOpen }: AgendaProps) {
  const { calendar: words } = useText();
  const { titleOf, timeOf } = useEntryText();
  const isEmpty = derived(() => entries().length === 0);
  const calendarOf = ({ calendarId }: CalendarEntry) => calendars().find(({ id }) => id === calendarId)?.name || words.title;
  const row = (entry: CalendarEntry) => (
    <button type="button" class={`agenda-item ${looksOf(entry, colorOf(entry.calendarId))}`} disabled={!entry.mayOpen} onClick={() => onOpen(entry)}>
      <time>
        {dayOf && <span>{dayOf(entry)}</span>}
        {timeOf(entry)}
      </time>
      <span>
        {titleOf(entry)}
        <small>{[calendarOf(entry), entry.location].filter(Boolean).join(' · ')}</small>
      </span>
    </button>
  );
  return (
    <section class="agenda" aria-label={title}>
      <h2>{title}</h2>
      <Show when={isEmpty}>{() => <p class="agenda-empty">{words.nothing}</p>}</Show>
      <Each of={entries} by={keyOf}>
        {(entry) => () => row(entry())}
      </Each>
    </section>
  );
}
