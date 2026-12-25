import { Show, derived, loaded } from 'eggmail-ui';
import type { Live } from 'eggmail-ui';
import { personal } from '../../api/mail';
import type { Calendar, CalendarEntry, LabelColor } from '../../api/types';
import { Placeholder } from '../../components/Placeholder';
import { WhenLoaded } from '../../components/WhenLoaded';
import { useFormats, useText } from '../../i18n';
import { Agenda } from './Agenda';

interface FoundEventsProps {
  words: Live<string>;
  calendars: Live<Calendar[]>;
  changes: Live<number>;
  colorOf: (calendarId: string) => LabelColor;
  onOpen: (entry: CalendarEntry) => void;
}

export function FoundEvents({ words: asked, calendars, changes, colorOf, onOpen }: FoundEventsProps) {
  const { calendar: words, search } = useText();
  const { dayName } = useFormats();
  const found = loaded((stop) => {
    changes();
    return personal.findEntries(asked(), stop);
  });
  const now = new Date().toISOString();
  const dayOf = (entry: CalendarEntry) => dayName(new Date(entry.isAllDay ? `${entry.start}T00:00` : entry.startsAt));
  return (
    <div class="found-events">
      <WhenLoaded of={found} class="card-body">
        {(entries) => {
          const upcoming = derived(() => entries().filter(({ endsAt }) => endsAt > now));
          const past = derived(() => entries().filter(({ endsAt }) => endsAt <= now).reverse());
          const shared = { calendars, colorOf, dayOf, onOpen };
          return (
            <>
              <Show when={() => !entries().length}>{() => <Placeholder icon="search" title={search.none} text={words.noneFound} />}</Show>
              <Show when={() => upcoming().length > 0}>{() => <Agenda title={() => words.upcoming} entries={upcoming} {...shared} />}</Show>
              <Show when={() => past().length > 0}>{() => <Agenda title={() => words.past} entries={past} {...shared} />}</Show>
            </>
          );
        }}
      </WhenLoaded>
    </div>
  );
}
