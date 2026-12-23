import { useState } from 'preact/hooks';
import { mail } from '../api/mail';
import type { Folder } from '../api/types';
import { useText } from '../i18n';
import { problemText } from '../lib/errors';
import { useAction } from '../lib/hooks';
import { useApp } from '../state/app';
import type { App } from '../state/app';
import { Button } from './Button';
import { DialogHead } from './DialogView';
import { Field } from './Field';

interface FolderDialogProps {
  mailboxId: string;
  folder?: Folder;
  onSaved?: (folder: Folder) => void;
}

export function FolderDialog({ mailboxId, folder, onSaved, close }: FolderDialogProps & { close: () => void }) {
  const { store } = useApp();
  const texts = useText();
  const [name, setName] = useState(folder?.name ?? '');
  const save = useAction(async () => {
    const wanted = name.trim();
    const saved = folder ? await mail.renameFolder(mailboxId, folder.id, wanted) : await mail.createFolder(mailboxId, wanted);
    await store.loadFolders(mailboxId);
    close();
    onSaved?.(saved);
  });
  const title = folder ? texts.folder.rename : texts.folder.create;
  return (
    <form
      onSubmit={(event) => {
        event.preventDefault();
        if (name.trim()) void save.run();
      }}
    >
      <DialogHead title={title} onClose={close} />
      <Field
        label={texts.folder.name}
        hint={texts.folder.nameHint}
        problem={save.error ? problemText(save.error, texts) : undefined}
        value={name}
        onChangeText={setName}
        maxLength={200}
        autofocus
      />
      <div class="button-row button-row-end">
        <Button onClick={close}>{texts.cancel}</Button>
        <Button kind="primary" type="submit" disabled={!name.trim()} isBusy={save.isBusy}>
          {texts.save}
        </Button>
      </div>
    </form>
  );
}

export function openFolderDialog({ dialogs, language }: App, props: FolderDialogProps): void {
  const { folder } = language.texts;
  dialogs.show(props.folder ? folder.rename : folder.create, (close) => <FolderDialog {...props} close={close} />);
}
