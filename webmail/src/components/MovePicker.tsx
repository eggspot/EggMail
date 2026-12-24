import { Each, Show, derived, state } from 'eggmail-ui';
import type { Live } from 'eggmail-ui';
import { mail } from '../api/mail';
import type { Folder } from '../api/types';
import { useText } from '../i18n';
import { problemText } from '../lib/errors';
import { plain } from '../lib/matches';
import { observed } from '../lib/observable';
import { ownFolders, STANDARD_ORDER } from '../lib/shapes';
import { useApp } from '../state/app';
import { IconButton } from './Button';
import { folderIcon, folderName } from './FolderIcon';
import { Menu, MenuItem } from './Menu';

interface FolderChoicesProps {
  mailboxId: Live<string>;
  currentFolderId: Live<string | null>;
  onChoose: (folder: Folder) => void;
}

interface MovePickerProps extends FolderChoicesProps {
  openRequest?: Live<number>;
  align?: 'start' | 'end';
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

function FolderChoices({ mailboxId, currentFolderId, onChoose }: FolderChoicesProps) {
  const { store, toasts } = useApp();
  const texts = useText();
  const typed = state('');
  const folders = observed(store, () => store.folders(mailboxId()) ?? []);
  const wanted = derived(() => plain(typed().trim()));
  const nameOf = (folder: Folder) => plain(folderName(folder, texts));
  const isPossible = (folder: Folder) =>
    folder.id !== currentFolderId() && folder.role !== 'drafts' && folder.role !== 'sent' && nameOf(folder).includes(wanted());
  const found = derived(() =>
    [
      ...ownFolders(folders()),
      ...STANDARD_ORDER.flatMap((role) => folders().filter((folder) => folder.role === role)),
    ].filter(isPossible),
  );
  const isNew = derived(() => wanted() !== '' && !folders().some((folder) => nameOf(folder) === wanted()));
  const isNothing = derived(() => !found().length && !isNew());

  const create = async () => {
    const id = mailboxId();
    try {
      const folder = await mail.createFolder(id, typed().trim());
      await store.loadFolders(id);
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
        onInput={(event) => typed.set(event.currentTarget.value)}
        onKeyDown={(event) => {
          if (event.key !== 'Enter' || event.isComposing) return;
          event.preventDefault();
          const [first] = found();
          if (first) onChoose(first);
          else if (isNew()) void create();
        }}
      />
      <div class="menu-choices">
        <Each of={found} by={(folder) => folder.id}>
          {(folder) => (
            <MenuItem icon={folderIcon(folder())} label={folderName(folder(), texts)} onChoose={() => onChoose(folder())} />
          )}
        </Each>
        <Show when={isNothing}>{() => <p class="muted small">{texts.actions.noFolder}</p>}</Show>
        {() =>
          isNew() && <MenuItem icon="plus" label={texts.actions.createFolder(typed().trim())} onChoose={() => void create()} />
        }
      </div>
    </>
  );
}
