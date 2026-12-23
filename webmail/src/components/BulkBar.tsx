import { useText } from '../i18n';
import { useApp } from '../state/app';
import type { Row } from '../state/rows';
import { IconButton } from './Button';
import { MovePicker } from './MovePicker';

interface BulkBarProps {
  rows: Row[];
  isAll: boolean;
  isDraftList: boolean;
  onToggleAll: () => void;
  onDone: () => void;
}

export function BulkBar({ rows, isAll, isDraftList, onToggleAll, onDone }: BulkBarProps) {
  const { organizing } = useApp();
  const { actions, list } = useText();
  const hasUnread = rows.some((row) => row.unseenCount > 0);
  const mailboxIds = new Set(rows.map((row) => row.mailboxId));
  const folderIds = new Set(rows.map((row) => row.folderId));
  const [mailboxId] = mailboxIds;
  const [folderId] = folderIds;
  const after = (isMoved: boolean) => {
    if (isMoved) onDone();
  };
  return (
    <div class="bulk-bar" role="toolbar" aria-label={list.bulkActions}>
      <input type="checkbox" checked={isAll} aria-label={list.selectAll} onChange={onToggleAll} />
      <strong>{list.selected(rows.length)}</strong>
      {!isDraftList && (
        <IconButton icon="archive" label={actions.archive} onClick={() => after(organizing.archive(rows))} />
      )}
      <IconButton icon="trash" label={actions.delete} onClick={() => void organizing.delete(rows).then(after)} />
      {!isDraftList && (
        <IconButton
          icon={hasUnread ? 'mail-open' : 'mail'}
          label={hasUnread ? actions.read : actions.unread}
          onClick={() => {
            organizing.change(rows, { isSeen: hasUnread });
            onDone();
          }}
        />
      )}
      {!isDraftList && mailboxIds.size === 1 && mailboxId && (
        <MovePicker
          mailboxId={mailboxId}
          currentFolderId={folderIds.size === 1 ? (folderId ?? null) : null}
          align="end"
          onChoose={(folder) => after(organizing.move(rows, folder))}
        />
      )}
      <IconButton icon="close" label={list.clearSelection} onClick={onDone} />
    </div>
  );
}
