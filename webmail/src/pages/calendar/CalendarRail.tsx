import { Each, Show, derived } from 'eggmail-ui';
import type { Child, Live } from 'eggmail-ui';
import type { Calendar, FirstWeekday } from '../../api/types';
import { IconButton } from '../../components/Button';
import { Icon } from '../../components/Icon';
import { MiniMonth } from '../../components/MiniMonth';
import { PersonalRail } from '../../components/PersonalRail';
import { useText } from '../../i18n';

interface CalendarRailProps {
  calendars: Live<Calendar[]>;
  isShown: (id: string) => boolean;
  chosen: Live<Date>;
  weekStartsOn: Live<FirstWeekday>;
  isMarked: (day: Date) => boolean;
  onToggle: (id: string) => void;
  onEdit: (calendar?: Calendar) => void;
  onChooseDay: (day: Date) => void;
  onCreate: () => void;
  onLeave: () => void;
}

export function CalendarRail(props: CalendarRailProps) {
  const { calendars, isShown, chosen, weekStartsOn, isMarked, onToggle, onEdit, onChooseDay, onCreate, onLeave } = props;
  const { calendar: words } = useText();
  const own = derived(() => calendars().filter(({ access }) => access === 'own'));
  const shared = derived(() => calendars().filter(({ access }) => access !== 'own'));
  const hasShared = derived(() => shared().length > 0);
  const listOf = (listed: Live<Calendar[]>): Child => (
    <Each of={listed} by={(each) => each.id}>
      {(each) => <CalendarItem calendar={each} isShown={() => isShown(each().id)} onToggle={() => onToggle(each().id)} onEdit={() => onEdit(each())} />}
    </Each>
  );
  return (
    <PersonalRail label={words.calendars} create={words.newEvent} onCreate={onCreate} onLeave={onLeave}>
      <MiniMonth chosen={chosen} weekStartsOn={weekStartsOn} isMarked={isMarked} onChoose={onChooseDay} />
      <div class="rail-group">
        <h2 class="rail-title">{words.own}</h2>
        {listOf(own)}
        <button type="button" class="nav-item" onClick={() => onEdit()}>
          <Icon name="plus" />
          <span class="nav-label">{words.newCalendar}</span>
        </button>
      </div>
      <Show when={hasShared}>
        {() => (
          <div class="rail-group">
            <h2 class="rail-title">{words.shared}</h2>
            {listOf(shared)}
          </div>
        )}
      </Show>
    </PersonalRail>
  );
}

interface CalendarItemProps {
  calendar: Live<Calendar>;
  isShown: Live<boolean>;
  onToggle: () => void;
  onEdit: () => void;
}

function CalendarItem({ calendar, isShown, onToggle, onEdit }: CalendarItemProps) {
  const { calendar: words } = useText();
  const name = () => calendar().name || words.title;
  return (
    <div class={() => `cal-item color-${calendar().color}`}>
      <label title={name}>
        <input type="checkbox" class="swatch" checked={isShown} onChange={onToggle} />
        <span class="cal-name">
          <span>{name}</span>
          {() => calendar().owner && <small>{words.from(calendar().owner ?? '')}</small>}
        </span>
      </label>
      <IconButton
        isSmall
        icon="more"
        aria-haspopup="dialog"
        label={() => (calendar().access === 'own' ? words.editCalendar(calendar().name) : words.aboutCalendar(calendar().name))}
        onClick={onEdit}
      />
    </div>
  );
}
