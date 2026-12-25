import { Each, Show, derived, state } from 'eggmail-ui';
import type { Live } from 'eggmail-ui';
import { mail } from '../api/mail';
import type { Label, LabelColor } from '../api/types';
import { useText } from '../i18n';
import { problemText } from '../lib/errors';
import { plain } from '../lib/matches';
import { observed } from '../lib/observable';
import { settingsPath } from '../lib/places';
import { useApp } from '../state/app';
import type { Row } from '../state/rows';
import { IconButton } from './Button';
import { Menu, MenuItem, MenuLine, MenuLink } from './Menu';

export const LABEL_COLORS: LabelColor[] = ['blue', 'green', 'orange', 'purple', 'red', 'teal', 'yellow', 'pink', 'gray'];

interface LabelPickerProps {
  mailboxId: Live<string>;
  rows: Live<Row[]>;
  align?: 'start' | 'end';
  openRequest?: Live<number>;
}

export function LabelPicker({ mailboxId, rows, align, openRequest }: LabelPickerProps) {
  const { labels: words } = useText();
  return (
    <Menu
      label={words.apply}
      role="dialog"
      align={align}
      openRequest={openRequest}
      trigger={(props) => <IconButton icon="label" label={words.apply} {...props} />}
    >
      {() => <LabelChoices mailboxId={mailboxId} rows={rows} />}
    </Menu>
  );
}

function LabelChoices({ mailboxId, rows }: { mailboxId: Live<string>; rows: Live<Row[]> }) {
  const { labels, organizing, toasts } = useApp();
  const texts = useText();
  const { labels: words } = texts;
  const typed = state('');
  const all = observed(labels, () => labels.of(mailboxId()));
  const wanted = derived(() => plain(typed().trim()));
  const found = derived(() => all().filter(({ name }) => plain(name).includes(wanted())));
  const isNew = derived(() => wanted() !== '' && !all().some(({ name }) => plain(name) === wanted()));
  const isOn = (label: Label) => rows().length > 0 && rows().every((row) => row.keywords.includes(label.keyword));
  const toggle = (label: Label) => organizing.label(rows(), label, !isOn(label));
  const create = async () => {
    const id = mailboxId();
    const color = LABEL_COLORS[all().length % LABEL_COLORS.length] ?? 'gray';
    try {
      const label = await mail.createLabel(id, typed().trim(), color);
      labels.set(id, [...labels.of(id), label]);
      organizing.label(rows(), label, true);
      typed.set('');
    } catch (error) {
      toasts.show(problemText(error, texts));
    }
  };
  return (
    <>
      <input
        class="input"
        type="search"
        aria-label={words.find}
        placeholder={words.find}
        value={typed}
        onInput={(event) => typed.set(event.currentTarget.value)}
        onKeyDown={(event) => {
          if (event.key !== 'Enter' || event.isComposing) return;
          event.preventDefault();
          const [first] = found();
          if (first) toggle(first);
          else if (isNew()) void create();
        }}
      />
      <div class="menu-choices">
        <Each of={found} by={(label) => label.id}>
          {(label) => <MenuItem label={label().name} isChosen={() => isOn(label())} onChoose={() => toggle(label())} />}
        </Each>
        <Show when={isNew}>
          {() => <MenuItem icon="plus" label={words.createNamed(typed().trim())} onChoose={() => void create()} />}
        </Show>
      </div>
      <MenuLine />
      <MenuLink icon="settings" label={words.manage} href={settingsPath('labels')} />
    </>
  );
}
