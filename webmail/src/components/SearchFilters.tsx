import { Each, Show, classes, derived, state, untracked } from 'eggmail-ui';
import type { Child, Live } from 'eggmail-ui';
import type { Mailbox } from '../api/types';
import { useText } from '../i18n';
import { observed } from '../lib/observable';
import { DAY_CHOICES } from '../lib/searchChoice';
import type { SearchChoice } from '../lib/searchChoice';
import { folderNamed, ownFolders, segmentOf, STANDARD_ORDER } from '../lib/shapes';
import { useApp } from '../state/app';
import { Button } from './Button';
import { folderIcon, folderName } from './FolderIcon';
import { Icon } from './Icon';
import type { IconName } from './Icon';
import { Menu, MenuItem } from './Menu';

interface SearchFiltersProps {
  mailbox: Live<Mailbox>;
  choice: Live<SearchChoice>;
  onChange: (change: Partial<SearchChoice>) => void;
}

function MenuChip({ name, label, icon, isOn, role, children }: {
  name: string;
  label: Live<string>;
  icon?: IconName;
  isOn: Live<boolean>;
  role?: 'menu' | 'dialog';
  children: (close: () => void) => Child;
}) {
  return (
    <Menu
      label={name}
      role={role}
      trigger={(props) => (
        <button type="button" class={classes('chip', () => isOn() && 'is-on')} {...props}>
          {icon && <Icon name={icon} size="sm" />}
          {label}
          <Icon name="chevron-down" size="sm" />
        </button>
      )}
    >
      {children}
    </Menu>
  );
}

function ToggleChip({ label, icon, isOn, onToggle }: {
  label: string;
  icon?: IconName;
  isOn: Live<boolean>;
  onToggle: () => void;
}) {
  return (
    <button type="button" class={classes('chip', () => isOn() && 'is-on')} aria-pressed={isOn} onClick={onToggle}>
      {icon && <Icon name={icon} size="sm" />}
      {label}
      {() => isOn() && <Icon name="close" size="sm" />}
    </button>
  );
}

export function SearchFilters({ mailbox, choice, onChange }: SearchFiltersProps) {
  const { store } = useApp();
  const texts = useText();
  const { search } = texts;
  const hasManyMailboxes = observed(store, ({ mailboxes }) => mailboxes.length > 1);
  const folders = observed(store, () => store.folders(mailbox().id) ?? []);
  const folder = derived(() => (choice().folder ? folderNamed(folders(), choice().folder) : undefined));
  const listed = derived(() => [
    ...STANDARD_ORDER.flatMap((role) => folders().filter((each) => each.role === role)),
    ...ownFolders(folders()),
  ]);
  const chooseAnd = (close: () => void, change: Partial<SearchChoice>) => () => {
    close();
    onChange(change);
  };
  const folderLabel = () => {
    const chosen = folder();
    return chosen ? folderName(chosen, texts) : search.folder;
  };
  const daysLabel = (days: number | null) => (days ? search.lastDays(days) : search.anyTime);
  return (
    <div class="chips">
      <Show when={hasManyMailboxes}>
        {() => (
          <MenuChip
            name={search.allMailboxes}
            label={() => (choice().isOneMailbox ? search.thisMailbox(mailbox().address) : search.allMailboxes)}
            isOn={() => true}
          >
            {(close) => (
              <>
                <MenuItem
                  label={search.allMailboxes}
                  isChosen={!choice().isOneMailbox}
                  onChoose={chooseAnd(close, { isOneMailbox: false, folder: folder()?.role ? choice().folder : '' })}
                />
                <MenuItem
                  label={search.thisMailbox(mailbox().address)}
                  isChosen={choice().isOneMailbox}
                  onChoose={chooseAnd(close, { isOneMailbox: true })}
                />
              </>
            )}
          </MenuChip>
        )}
      </Show>
      <MenuChip
        name={search.from}
        label={() => (choice().from ? search.fromSomeone(choice().from) : search.from)}
        isOn={() => choice().from !== ''}
        role="dialog"
      >
        {(close) => <SenderForm from={choice().from} onSave={(from) => chooseAnd(close, { from })()} />}
      </MenuChip>
      <MenuChip name={search.folder} label={folderLabel} isOn={() => folder() !== undefined || choice().isEverywhere}>
        {(close) => (
          <>
            <MenuItem
              label={search.anyFolder}
              isChosen={!choice().folder && !choice().isEverywhere}
              onChoose={chooseAnd(close, { folder: '', isEverywhere: false })}
            />
            <MenuItem
              label={search.anywhere}
              isChosen={!choice().folder && choice().isEverywhere}
              onChoose={chooseAnd(close, { folder: '', isEverywhere: true })}
            />
            <Each of={listed} by={(each) => each.id}>
              {(each) => (
                <MenuItem
                  icon={folderIcon(each())}
                  label={folderName(each(), texts)}
                  isChosen={() => each().id === folder()?.id}
                  onChoose={chooseAnd(close, {
                    folder: segmentOf(each()),
                    isEverywhere: false,
                    ...(each().role ? {} : { isOneMailbox: true }),
                  })}
                />
              )}
            </Each>
          </>
        )}
      </MenuChip>
      <ToggleChip
        label={search.attachments}
        icon="clip"
        isOn={() => choice().hasFiles}
        onToggle={() => onChange({ hasFiles: !choice().hasFiles })}
      />
      <MenuChip name={search.anyTime} label={() => daysLabel(choice().days)} icon="calendar" isOn={() => choice().days !== null}>
        {(close) =>
          [null, ...DAY_CHOICES].map((days) => (
            <MenuItem label={daysLabel(days)} isChosen={untracked(choice).days === days} onChoose={chooseAnd(close, { days })} />
          ))
        }
      </MenuChip>
      <ToggleChip label={search.unread} isOn={() => choice().isUnread} onToggle={() => onChange({ isUnread: !choice().isUnread })} />
    </div>
  );
}

function SenderForm({ from, onSave }: { from: string; onSave: (from: string) => void }) {
  const texts = useText();
  const typed = state(from);
  return (
    <form
      class="menu-form"
      onSubmit={(event) => {
        event.preventDefault();
        onSave(typed().trim());
      }}
    >
      <input
        class="input"
        type="text"
        maxLength={200}
        aria-label={texts.search.fromLabel}
        placeholder={texts.search.fromLabel}
        value={typed}
        onInput={(event) => typed.set(event.currentTarget.value)}
      />
      <Button kind="primary" size="sm" type="submit">
        {texts.search.open}
      </Button>
    </form>
  );
}
