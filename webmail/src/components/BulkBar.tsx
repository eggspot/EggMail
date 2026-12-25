import { Show, derived } from 'eggmail-ui';
import type { Live } from 'eggmail-ui';
import { useText } from '../i18n';
import { useApp } from '../state/app';
import type { Row } from '../state/rows';
import { IconButton } from './Button';
import { LabelPicker } from './LabelPicker';
import { LaterMenu } from './LaterMenu';
import { MovePicker } from './MovePicker';

interface BulkBarProps {
  rows: Live<Row[]>;
  isAll: Live<boolean>;
  isDraftList: Live<boolean>;
  onToggleAll: () => void;
  onDone: () => void;
}

function onlyOne(values: string[]): string | null {
  const [first] = values;
  return first !== undefined && values.every((value) => value === first) ? first : null;
}

export function BulkBar({ rows, isAll, isDraftList, onToggleAll, onDone }: BulkBarProps) {
  const { organizing } = useApp();
  const { actions, list, later } = useText();
  const hasUnread = derived(() => rows().some((row) => row.unseenCount > 0));
  const isMail = derived(() => !isDraftList());
  const mailboxId = derived(() => (isMail() ? onlyOne(rows().map((row) => row.mailboxId)) : null));
  const folderId = derived(() => onlyOne(rows().map((row) => row.folderId)));
  const after = (isMoved: boolean) => {
    if (isMoved) onDone();
  };
  return (
    <div class="bulk-bar" role="toolbar" aria-label={list.bulkActions}>
      <input type="checkbox" checked={isAll} aria-label={list.selectAll} onChange={onToggleAll} />
      <strong>{() => list.selected(rows().length)}</strong>
      <Show when={isMail}>
        {() => <IconButton icon="archive" label={actions.archive} onClick={() => after(organizing.archive(rows()))} />}
      </Show>
      <IconButton icon="trash" label={actions.delete} onClick={() => void organizing.delete(rows()).then(after)} />
      <Show when={isMail}>
        {() => (
          <IconButton
            icon={() => (hasUnread() ? 'mail-open' : 'mail')}
            label={() => (hasUnread() ? actions.read : actions.unread)}
            onClick={() => {
              organizing.change(rows(), { isSeen: hasUnread() });
              onDone();
            }}
          />
        )}
      </Show>
      <Show when={mailboxId}>
        {(id) => (
          <>
            <MovePicker
              mailboxId={id}
              currentFolderId={folderId}
              align="end"
              onChoose={(folder) => after(organizing.move(rows(), folder))}
            />
            <LabelPicker mailboxId={id} rows={rows} align="end" />
            <LaterMenu
              label={later.snooze}
              align="end"
              trigger={(props) => <IconButton icon="clock" label={later.snooze} {...props} />}
              onChoose={(until) => void organizing.snooze(rows(), until).then(after)}
            />
          </>
        )}
      </Show>
      <IconButton icon="close" label={list.clearSelection} onClick={onDone} />
    </div>
  );
}
