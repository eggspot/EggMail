import { Each, Show, derived, loaded, state, useLocation } from 'eggmail-ui';
import type { Live } from 'eggmail-ui';
import { personal } from '../../api/mail';
import type { Calendar as OwnCalendar, CalendarEntry, Mailbox } from '../../api/types';
import { ProblemBanner } from '../../components/Banner';
import { Button, IconButton } from '../../components/Button';
import { useFormats, useText } from '../../i18n';
import { addDays, daysOf, moved } from '../../lib/calendarDays';
import type { CalendarView } from '../../lib/calendarDays';
import { today } from '../../lib/clock';
import { dateOf } from '../../lib/eventText';
import { pageTitle } from '../../lib/hooks';
import { dayText } from '../../lib/laterTimes';
import { observed } from '../../lib/observable';
import { CALENDAR_PATH } from '../../lib/places';
import { remember, remembered } from '../../lib/storage';
import { useApp } from '../../state/app';
import { isPhone } from '../Mail';
import { openCalendarDialog } from './CalendarDialog';
import { openEvent, openNewEvent } from './EventDialog';
import { MonthGrid } from './MonthGrid';
import { TimeGrid } from './TimeGrid';

const VIEWS: CalendarView[] = ['day', 'week', 'month'];
const HIDDEN = 'eggmail.hiddenCalendars';
const DAY = /^\d{4}-\d{2}-\d{2}$/;

function hiddenCalendars() {
  const hidden = state<string[]>((remembered(HIDDEN) ?? '').split(',').filter(Boolean));
  return {
    hidden,
    toggle: (id: string) => {
      hidden.update((ids) => (ids.includes(id) ? ids.filter((other) => other !== id) : [...ids, id]));
      remember(HIDDEN, hidden().join() || null);
    },
  };
}

export default function Calendar({ mailbox }: { mailbox: Live<Mailbox> }) {
  const app = useApp();
  const { calendar: words } = useText();
  const formats = useFormats();
  const { query, route } = useLocation();
  const weekStartsOn = observed(app.personal, ({ preferences }) => preferences.weekStartsOn);
  const view = derived(() => VIEWS.find((each) => each === query().show) ?? (isPhone() ? 'day' : 'week'));
  const now = derived(() => new Date(today()));
  const date = derived(() => {
    const asked = query().date ?? '';
    return DAY.test(asked) ? dateOf(asked) : now();
  });
  const days = derived(() => daysOf(view(), date(), weekStartsOn()));
  const range = derived(() => {
    const [first, last] = [days()[0] ?? date(), days().at(-1) ?? date()];
    return [first.toISOString(), addDays(last, 1).toISOString()] as const;
  });
  const calendars = loaded(() => personal.calendars());
  const entries = loaded((stop) => personal.entries(...range(), stop));
  const { hidden, toggle } = hiddenCalendars();
  const known = derived(() => calendars.data() ?? []);
  const shown = derived(() => (entries.data() ?? []).filter((entry) => !hidden().includes(entry.calendarId)));
  const colorOf = (id: string) => known().find((each) => each.id === id)?.color ?? 'blue';
  const title = derived(() => (view() === 'day' ? formats.longDay(date()) : formats.month(date())));
  pageTitle(() => `${words.title}, ${title()}`);

  const go = (wanted: Date, show: CalendarView = view()) => route(`${CALENDAR_PATH}?show=${show}&date=${dayText(wanted)}`, true);
  const reload = () => {
    entries.reload();
    calendars.reload();
  };
  const context = { app, mailbox, calendars: known, reload };
  const create = (start: Date, isAllDay = false) => openNewEvent(context, start, isAllDay);
  const open = (entry: CalendarEntry) => openEvent(context, entry);
  const createToday = () => {
    const start = days().some((day) => day.getTime() === now().getTime()) ? new Date() : (days()[0] ?? date());
    create(new Date(start.getFullYear(), start.getMonth(), start.getDate(), new Date().getHours() + 1));
  };

  return (
    <main class="calendar-main">
      <header class="calendar-bar">
        <Button onClick={() => go(now())}>{words.today}</Button>
        <IconButton icon="chevron-left" label={words.earlier} onClick={() => go(moved(view(), date(), -1))} />
        <IconButton icon="chevron-right" label={words.later} onClick={() => go(moved(view(), date(), 1))} />
        <h1 class="truncate" aria-live="polite">
          {title}
        </h1>
        <div class="tabs" role="tablist" aria-label={words.view}>
          {VIEWS.map((each) => (
            <button
              type="button"
              role="tab"
              class={() => `tab${view() === each ? ' is-active' : ''}`}
              aria-selected={() => view() === each}
              onClick={() => go(date(), each)}
            >
              {words.views[each]}
            </button>
          ))}
        </div>
        <Button kind="primary" icon="plus" onClick={createToday}>
          {words.newEvent}
        </Button>
      </header>
      <ul class="calendar-list" aria-label={words.calendars}>
        <Each of={known} by={(each) => each.id}>
          {(each) => (
            <CalendarChip
              calendar={each}
              isShown={() => !hidden().includes(each().id)}
              onToggle={() => toggle(each().id)}
              onEdit={() => openCalendarDialog(context, each())}
            />
          )}
        </Each>
        <li>
          <IconButton isSmall icon="plus" label={words.newCalendar} onClick={() => openCalendarDialog(context)} />
        </li>
      </ul>
      <ProblemBanner error={() => entries.error() ?? calendars.error()} onRetry={reload} />
      {() => entries.isLoading() && <div class="loading-bar" role="progressbar" aria-label={words.loading} />}
      <Show
        when={() => view() === 'month'}
        otherwise={() => <TimeGrid days={days} entries={shown} colorOf={colorOf} onOpen={open} onCreate={create} onShowDay={(day) => go(day, 'day')} />}
      >
        {() => (
          <MonthGrid
            days={days}
            month={() => date().getMonth()}
            entries={shown}
            colorOf={colorOf}
            onOpen={open}
            onCreate={create}
            onShowDay={(day) => go(day, 'day')}
          />
        )}
      </Show>
    </main>
  );
}

interface CalendarChipProps {
  calendar: Live<OwnCalendar>;
  isShown: Live<boolean>;
  onToggle: () => void;
  onEdit: () => void;
}

function CalendarChip({ calendar, isShown, onToggle, onEdit }: CalendarChipProps) {
  const { calendar: words } = useText();
  return (
    <li class="calendar-chip">
      <label class={() => `tag color-${calendar().color}`}>
        <input type="checkbox" checked={isShown} onChange={onToggle} />
        {() => calendar().name || words.title}
        {() => calendar().owner && <span class="chip-owner">{calendar().owner}</span>}
      </label>
      <IconButton
        isSmall
        icon={calendar().access === 'own' ? 'pencil' : 'info'}
        label={() => (calendar().access === 'own' ? words.editCalendar(calendar().name) : words.aboutCalendar(calendar().name))}
        onClick={onEdit}
      />
    </li>
  );
}
