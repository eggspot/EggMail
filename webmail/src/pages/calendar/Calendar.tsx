import { Show, derived, effect, loaded, state, untracked, useLocation } from 'eggmail-ui';
import type { Live } from 'eggmail-ui';
import { personal } from '../../api/mail';
import type { CalendarEntry, Mailbox } from '../../api/types';
import { ProblemBanner } from '../../components/Banner';
import { Button, IconButton } from '../../components/Button';
import { Icon } from '../../components/Icon';
import { Menu, MenuItem } from '../../components/Menu';
import { useFormats, useText } from '../../i18n';
import { addDays, covers, daysOf, isSameDay, moved, weekNumber } from '../../lib/calendarDays';
import type { CalendarView } from '../../lib/calendarDays';
import { today } from '../../lib/clock';
import { dateOf } from '../../lib/eventText';
import { pageTitle } from '../../lib/hooks';
import { dayText } from '../../lib/laterTimes';
import { observed } from '../../lib/observable';
import { CALENDAR_PATH } from '../../lib/places';
import { isPhone } from '../../lib/screen';
import { remember, remembered } from '../../lib/storage';
import { useApp, useShortcuts } from '../../state/app';
import { Agenda } from './Agenda';
import { openCalendarDialog } from './CalendarDialog';
import { CalendarRail } from './CalendarRail';
import { openEvent, openNewEvent } from './EventDialog';
import { FoundEvents } from './FoundEvents';
import { MonthGrid } from './MonthGrid';
import { TimeGrid } from './TimeGrid';

const VIEWS: CalendarView[] = ['day', 'week', 'month'];
const HIDDEN = 'eggmail.hiddenCalendars';
const LAST_HOUR = 23;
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

interface CalendarProps {
  mailbox: Live<Mailbox>;
  onLeave: () => void;
}

export default function Calendar({ mailbox, onLeave }: CalendarProps) {
  const app = useApp();
  const { calendar: words } = useText();
  const formats = useFormats();
  const { query, route } = useLocation();
  const weekStartsOn = observed(app.personal, ({ preferences }) => preferences.weekStartsOn);
  const view = derived(() => VIEWS.find((each) => each === query().show) ?? (isPhone() ? 'month' : 'week'));
  const now = derived(() => new Date(today()));
  const date = derived(() => {
    const asked = query().date ?? '';
    return DAY.test(asked) ? dateOf(asked) : now();
  });
  const searched = derived(() => query().q ?? '');
  const days = derived(() => daysOf(view(), date(), weekStartsOn()));
  const range = derived(() => {
    const [first, last] = [days()[0] ?? date(), days().at(-1) ?? date()];
    return [first.toISOString(), addDays(last, 1).toISOString()] as const;
  });
  const calendars = loaded(() => personal.calendars());
  const entries = loaded((stop) => personal.entries(...range(), stop));
  const changes = state(0);
  const { hidden, toggle } = hiddenCalendars();
  const known = derived(() => calendars.data() ?? []);
  const shown = derived(() => (entries.data() ?? []).filter((entry) => !hidden().includes(entry.calendarId)));
  const ofDay = derived(() => shown().filter((entry) => covers(entry, date())));
  const colorOf = (id: string) => known().find((each) => each.id === id)?.color ?? 'blue';
  const title = derived(() => {
    if (view() === 'day') return formats.longDay(date());
    return view() === 'month' ? formats.month(date()) : formats.week(days()[0] ?? date(), days().at(-1) ?? date());
  });
  const shortTitle = derived(() => {
    if (view() === 'day') return formats.shortDay(date());
    return view() === 'month' ? formats.shortMonth(date()) : formats.shortWeek(days()[0] ?? date(), days().at(-1) ?? date());
  });
  const weekText = derived(() => (view() === 'month' ? '' : words.week(weekNumber(days()[0] ?? date()))));
  pageTitle(() => `${words.title}, ${title()}`);

  const go = (wanted: Date, show: CalendarView = view()) => route(`${CALENDAR_PATH}?show=${show}&date=${dayText(wanted)}`, true);
  const reload = () => {
    entries.reload();
    calendars.reload();
    changes.update((count) => count + 1);
  };
  const context = { app, mailbox, calendars: known, reload };
  const create = (start: Date, isAllDay = false) => openNewEvent(context, start, isAllDay);
  const open = (entry: CalendarEntry) => openEvent(context, entry);
  const usualStart = () => {
    const isTodayShown = days().some((day) => day.getTime() === now().getTime());
    const isDayChosen = view() !== 'week' && !isTodayShown;
    const start = isDayChosen ? date() : isTodayShown ? new Date() : (days()[0] ?? date());
    return new Date(start.getFullYear(), start.getMonth(), start.getDate(), Math.min(new Date().getHours() + 1, LAST_HOUR));
  };
  const createSoon = () => create(usualStart());
  useShortcuts({ compose: createSoon });
  effect(() => {
    const guest = query().invite;
    if (!guest || !calendars.data()) return;
    untracked(() => {
      go(date());
      openNewEvent(context, usualStart(), false, [guest]);
    });
  });
  const grid = { days, entries: shown, colorOf, onOpen: open, onCreate: create, onShowDay: (day: Date) => go(day, 'day') };

  return (
    <>
      <CalendarRail
        calendars={known}
        isShown={(id) => !hidden().includes(id)}
        chosen={date}
        weekStartsOn={weekStartsOn}
        isMarked={(day) => (view() === 'month' ? isSameDay(day, date()) : days().some((each) => isSameDay(each, day)))}
        onToggle={toggle}
        onEdit={(calendar) => openCalendarDialog(context, calendar)}
        onChooseDay={(day) => go(day)}
        onCreate={createSoon}
        onLeave={onLeave}
      />
      <main class="cal">
        <Show
          when={() => searched() !== ''}
          otherwise={() => (
            <>
              <CalendarBar
                view={view}
                title={title}
                shortTitle={shortTitle}
                weekText={weekText}
                onToday={() => go(now())}
                onMove={(step) => go(moved(view(), date(), step))}
                onView={(each) => go(date(), each)}
              />
              <ProblemBanner error={() => entries.error() ?? calendars.error()} onRetry={reload} />
              {() => entries.isLoading() && <div class="loading-bar" role="progressbar" aria-label={words.loading} />}
              <Show when={() => view() === 'month'} otherwise={() => <TimeGrid {...grid} />}>
                {() => (
                  <>
                    <MonthGrid {...grid} chosen={date} onPick={(day) => go(day, 'month')} />
                    {isPhone() && <Agenda title={() => formats.longDay(date())} entries={ofDay} calendars={known} colorOf={colorOf} onOpen={open} />}
                  </>
                )}
              </Show>
            </>
          )}
        >
          {() => <FoundEvents words={searched} calendars={known} changes={changes} colorOf={colorOf} onOpen={open} />}
        </Show>
      </main>
      {isPhone() && (
        <button type="button" class="fab" aria-label={words.newEvent} onClick={createSoon}>
          <Icon name="plus" />
        </button>
      )}
    </>
  );
}

interface CalendarBarProps {
  view: Live<CalendarView>;
  title: Live<string>;
  shortTitle: Live<string>;
  weekText: Live<string>;
  onToday: () => void;
  onMove: (step: 1 | -1) => void;
  onView: (view: CalendarView) => void;
}

function CalendarBar({ view, title, shortTitle, weekText, onToday, onMove, onView }: CalendarBarProps) {
  const { calendar: words } = useText();
  return (
    <header class="cal-bar">
      <Button onClick={onToday}>{words.today}</Button>
      <IconButton icon="chevron-left" label={words.earlier} onClick={() => onMove(-1)} />
      <IconButton icon="chevron-right" label={words.later} onClick={() => onMove(1)} />
      <h1 aria-live="polite">
        <span class="cal-title">{title}</span>
        <span class="only-phone" aria-hidden="true">
          {shortTitle}
        </span>
        <small>{weekText}</small>
      </h1>
      <div class="cal-bar-end">
        <div class="segmented only-desktop" role="group" aria-label={words.view}>
          {VIEWS.map((each) => (
            <button type="button" class="segment" aria-pressed={() => view() === each} onClick={() => onView(each)}>
              {words.views[each]}
            </button>
          ))}
        </div>
        <Menu
          label={words.view}
          align="end"
          trigger={(props) => (
            <button type="button" class="btn btn-secondary only-phone" aria-label={() => `${words.view}: ${words.views[view()]}`} {...props}>
              {() => words.views[view()]}
              <Icon name="chevron-down" size="sm" />
            </button>
          )}
        >
          {(close) =>
            VIEWS.map((each) => (
              <MenuItem
                label={words.views[each]}
                isChosen={() => view() === each}
                onChoose={() => {
                  close();
                  onView(each);
                }}
              />
            ))
          }
        </Menu>
      </div>
    </header>
  );
}
