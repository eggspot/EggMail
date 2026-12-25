import { uniqueId } from 'eggmail-ui';
import type { Child, HtmlAttributes, Live } from 'eggmail-ui';
import type { FirstWeekday } from '../../api/types';
import { Icon } from '../../components/Icon';
import type { IconName } from '../../components/Icon';
import { Menu } from '../../components/Menu';
import { MiniMonth } from '../../components/MiniMonth';
import { useFormats } from '../../i18n';
import { isSameDay } from '../../lib/calendarDays';
import { dateOf } from '../../lib/eventText';
import { dayText } from '../../lib/laterTimes';

export function IconRow({ icon, hint, children }: { icon: IconName; hint?: Child; children: Child }) {
  return (
    <div class="icon-row">
      <Icon name={icon} />
      <div class="icon-row-fields">{children}</div>
      {hint && <span class="hint">{hint}</span>}
    </div>
  );
}

interface DayPickerProps {
  label: string;
  value: Live<string>;
  weekStartsOn: Live<FirstWeekday>;
  onChoose: (day: string) => void;
}

export function DayPicker({ label, value, weekStartsOn, onChoose }: DayPickerProps) {
  const { dayName } = useFormats();
  const shown = () => dayName(dateOf(value()));
  return (
    <Menu
      label={label}
      role="dialog"
      trigger={(props) => (
        <button type="button" class="picker" aria-label={() => `${label}: ${shown()}`} {...props}>
          {shown}
        </button>
      )}
    >
      {(close) => (
        <MiniMonth
          chosen={() => dateOf(value())}
          weekStartsOn={weekStartsOn}
          isMarked={(day) => isSameDay(day, dateOf(value()))}
          onChoose={(day) => {
            close();
            onChoose(dayText(day));
          }}
        />
      )}
    </Menu>
  );
}

interface PlainSelectProps<T extends string> {
  label: string;
  value: Live<T>;
  options: Live<[T, string][]>;
  isWide?: boolean;
  onChoose: (value: T) => void;
}

export function PlainSelect<T extends string>({ label, value, options, isWide, onChoose }: PlainSelectProps<T>) {
  const chosen = () => {
    options();
    return value();
  };
  return (
    <select class={isWide ? 'select grow' : 'select'} aria-label={label} value={chosen} onChange={(event) => onChoose(event.currentTarget.value as T)}>
      {() => options().map(([option, text]) => <option value={option}>{text}</option>)}
    </select>
  );
}

interface PlainInputProps extends Omit<HtmlAttributes<HTMLInputElement>, 'label' | 'onInput' | 'class'> {
  label: string;
  class?: string;
  onChangeText: (text: string) => void;
}

export function PlainInput({ label, onChangeText, class: extra = 'grow', ...input }: PlainInputProps) {
  return <input type="text" autocomplete="off" {...input} class={`input ${extra}`} aria-label={label} onInput={(event) => onChangeText(event.currentTarget.value)} />;
}

export function PlainCheck({ label, isOn, onChange }: { label: string; isOn: Live<boolean>; onChange: (isOn: boolean) => void }) {
  const id = uniqueId();
  return (
    <span class="check-row">
      <input id={id} type="checkbox" checked={isOn} onChange={(event) => onChange(event.currentTarget.checked)} />
      <label for={id}>{label}</label>
    </span>
  );
}
