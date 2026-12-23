import { useState } from 'preact/hooks';
import { mail } from '../api/mail';
import type { Folder } from '../api/types';
import { useText } from '../i18n';
import { problemText } from '../lib/errors';
import { useVersion } from '../lib/observable';
import { plain } from '../lib/matches';
import { ownFolders, STANDARD_ORDER } from '../lib/shapes';
import { useApp } from '../state/app';
import { IconButton } from './Button';
import { folderIcon, folderName } from './FolderIcon';
import { Menu, MenuItem } from './Menu';

interface MovePickerProps {
  mailboxId: string;
  currentFolderId: string | null;
  openRequest?: number;
  align?: 'start' | 'end';
  onChoose: (folder: Folder) => void;
}

export function MovePicker({ mailboxId, currentFolderId, openRequest, align, onChoose }: MovePickerProps) {
  const texts = useText();
  return (
    <Menu
      label={texts.actions.move}
      role="dialog"
      align={align}
      openRequest={openRequest}
      trigger={(props) => <IconButton icon="move" label={texts.actions.move} {...props} />}
    >
      {(close) => (
        <FolderChoices
          mailboxId={mailboxId}
          currentFolderId={currentFolderId}
          onChoose={(folder) => {
            close();
            onChoose(folder);
          }}
        />
      )}
    </Menu>
  );
}

function FolderChoices({ mailboxId, currentFolderId, onChoose }: Pick<MovePickerProps, 'mailboxId' | 'currentFolderId' | 'onChoose'>) {
  const { store, toasts } = useApp();
  const texts = useText();
  const [typed, setTyped] = useState('');
  useVersion(store);
  const folders = store.folders(mailboxId) ?? [];
  const isPossible = (folder: Folder) => folder.id !== currentFolderId && folder.role !== 'drafts' && folder.role !== 'sent';
  const ordered = [
    ...ownFolders(folders),
    ...STANDARD_ORDER.flatMap((role) => folders.filter((folder) => folder.role === role)),
  ].filter(isPossible);
  const wanted = plain(typed.trim());
  const found = ordered.filter((folder) => plain(folderName(folder, texts)).includes(wanted));
  const isNew = wanted !== '' && !folders.some((folder) => plain(folderName(folder, texts)) === wanted);

  const create = async () => {
    try {
      const folder = await mail.createFolder(mailboxId, typed.trim());
      await store.loadFolders(mailboxId);
      onChoose(folder);
    } catch (error) {
      toasts.show(problemText(error, texts));
    }
  };

  return (
    <>
      <input
        class="input"
        type="search"
        aria-label={texts.actions.findFolder}
        placeholder={texts.actions.findFolder}
        value={typed}
        onInput={(event) => setTyped(event.currentTarget.value)}
        onKeyDown={(event) => {
          if (event.key !== 'Enter' || event.isComposing) return;
          event.preventDefault();
          if (found[0]) onChoose(found[0]);
          else if (isNew) void create();
        }}
      />
      <div class="menu-choices">
        {found.map((folder) => (
          <MenuItem key={folder.id} icon={folderIcon(folder)} label={folderName(folder, texts)} onChoose={() => onChoose(folder)} />
        ))}
        {!found.length && !isNew && <p class="muted small">{texts.actions.noFolder}</p>}
        {isNew && <MenuItem icon="plus" label={texts.actions.createFolder(typed.trim())} onChoose={() => void create()} />}
      </div>
    </>
  );
}
