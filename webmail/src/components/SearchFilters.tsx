import type { ComponentChildren } from 'preact';
import { useState } from 'preact/hooks';
import type { Mailbox } from '../api/types';
import { useText } from '../i18n';
import { useVersion } from '../lib/observable';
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
  mailbox: Mailbox;
  choice: SearchChoice;
  onChange: (change: Partial<SearchChoice>) => void;
}

function MenuChip({ label, icon, isOn, role, children }: {
  label: string;
  icon?: IconName;
  isOn: boolean;
  role?: 'menu' | 'dialog';
  children: (close: () => void) => ComponentChildren;
}) {
  return (
    <Menu
      label={label}
      role={role}
      trigger={({ buttonRef, ...rest }) => (
        <button type="button" class={`chip${isOn ? ' is-on' : ''}`} ref={buttonRef} {...rest}>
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

function ToggleChip({ label, icon, isOn, onToggle }: { label: string; icon?: IconName; isOn: boolean; onToggle: () => void }) {
  return (
    <button type="button" class={`chip${isOn ? ' is-on' : ''}`} aria-pressed={isOn} onClick={onToggle}>
      {icon && <Icon name={icon} size="sm" />}
      {label}
      {isOn && <Icon name="close" size="sm" />}
    </button>
  );
}

export function SearchFilters({ mailbox, choice, onChange }: SearchFiltersProps) {
  const { store } = useApp();
  const texts = useText();
  const { search } = texts;
  useVersion(store);
  const folders = store.folders(mailbox.id) ?? [];
  const folder = choice.folder ? folderNamed(folders, choice.folder) : undefined;
  const listed = [
    ...STANDARD_ORDER.flatMap((role) => folders.filter((each) => each.role === role)),
    ...ownFolders(folders),
  ];
  const chooseAnd = (close: () => void, change: Partial<SearchChoice>) => () => {
    close();
    onChange(change);
  };
  return (
    <div class="chips">
      {store.mailboxes.length > 1 && (
        <MenuChip label={choice.isOneMailbox ? search.thisMailbox(mailbox.address) : search.allMailboxes} isOn>
          {(close) => (
            <>
              <MenuItem
                label={search.allMailboxes}
                isChosen={!choice.isOneMailbox}
                onChoose={chooseAnd(close, { isOneMailbox: false, folder: folder?.role ? choice.folder : '' })}
              />
              <MenuItem
                label={search.thisMailbox(mailbox.address)}
                isChosen={choice.isOneMailbox}
                onChoose={chooseAnd(close, { isOneMailbox: true })}
              />
            </>
          )}
        </MenuChip>
      )}
      <MenuChip label={choice.from ? search.fromSomeone(choice.from) : search.from} isOn={choice.from !== ''} role="dialog">
        {(close) => <SenderForm from={choice.from} onSave={(from) => chooseAnd(close, { from })()} />}
      </MenuChip>
      <MenuChip label={folder ? folderName(folder, texts) : search.folder} isOn={!!folder || choice.isEverywhere}>
        {(close) => (
          <>
            <MenuItem
              label={search.anyFolder}
              isChosen={!choice.folder && !choice.isEverywhere}
              onChoose={chooseAnd(close, { folder: '', isEverywhere: false })}
            />
            <MenuItem
              label={search.anywhere}
              isChosen={!choice.folder && choice.isEverywhere}
              onChoose={chooseAnd(close, { folder: '', isEverywhere: true })}
            />
            {listed.map((each) => (
              <MenuItem
                key={each.id}
                icon={folderIcon(each)}
                label={folderName(each, texts)}
                isChosen={each === folder}
                onChoose={chooseAnd(close, {
                  folder: segmentOf(each),
                  isEverywhere: false,
                  ...(each.role ? {} : { isOneMailbox: true }),
                })}
              />
            ))}
          </>
        )}
      </MenuChip>
      <ToggleChip
        label={search.attachments}
        icon="clip"
        isOn={choice.hasFiles}
        onToggle={() => onChange({ hasFiles: !choice.hasFiles })}
      />
      <MenuChip label={choice.days ? search.lastDays(choice.days) : search.anyTime} icon="calendar" isOn={choice.days !== null}>
        {(close) =>
          [null, ...DAY_CHOICES].map((days) => (
            <MenuItem
              key={days}
              label={days ? search.lastDays(days) : search.anyTime}
              isChosen={choice.days === days}
              onChoose={chooseAnd(close, { days })}
            />
          ))
        }
      </MenuChip>
      <ToggleChip label={search.unread} isOn={choice.isUnread} onToggle={() => onChange({ isUnread: !choice.isUnread })} />
    </div>
  );
}

function SenderForm({ from, onSave }: { from: string; onSave: (from: string) => void }) {
  const texts = useText();
  const [typed, setTyped] = useState(from);
  return (
    <form
      class="menu-form"
      onSubmit={(event) => {
        event.preventDefault();
        onSave(typed.trim());
      }}
    >
      <input
        class="input"
        type="text"
        maxLength={200}
        aria-label={texts.search.fromLabel}
        placeholder={texts.search.fromLabel}
        value={typed}
        onInput={(event) => setTyped(event.currentTarget.value)}
      />
      <Button kind="primary" size="sm" type="submit">
        {texts.search.open}
      </Button>
    </form>
  );
}
