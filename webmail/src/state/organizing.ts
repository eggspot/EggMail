import { mail } from '../api/mail';
import type { Folder, FolderRole, MailChange, MessageSummary } from '../api/types';
import type { LanguageChoice } from '../i18n';
import { problemText } from '../lib/errors';
import { folderWithRole, grouped } from '../lib/shapes';
import type { Dialogs } from './dialogs';
import type { EditHandle, MailStore } from './mail';
import type { Row } from './rows';
import type { Toasts } from './toasts';

export class Organizing {
  constructor(
    private readonly store: MailStore,
    private readonly toasts: Toasts,
    private readonly dialogs: Dialogs,
    private readonly language: LanguageChoice,
  ) {
    store.onEditRefused = (error) => toasts.show(problemText(error, language.texts));
  }

  private get texts() {
    return this.language.texts;
  }

  private folderOf(row: { mailboxId: string; folderId: string }): Folder | undefined {
    return this.store.folders(row.mailboxId)?.find((folder) => folder.id === row.folderId);
  }

  isDiscarded(row: { mailboxId: string; folderId: string }): boolean {
    const role = this.folderOf(row)?.role;
    return role === 'trash' || role === 'spam';
  }

  private offerUndo(text: string, edits: EditHandle[]): void {
    const run = () => void Promise.all(edits.map((edit) => edit.undo()));
    this.toasts.show(text, { label: this.texts.undo, run });
  }

  private moveToRole(rows: Row[], role: FolderRole, tell: (count: number) => string): boolean {
    const edits: EditHandle[] = [];
    let count = 0;
    for (const [mailboxId, group] of grouped(rows, (row) => row.mailboxId)) {
      const folder = folderWithRole(this.store.folders(mailboxId) ?? [], role);
      const moved = group.filter((row) => row.folderId !== folder?.id);
      if (!folder || !moved.length) continue;
      edits.push(this.store.editRows(moved, { moveToFolderId: folder.id }));
      count += moved.length;
    }
    if (edits.length) this.offerUndo(tell(count), edits);
    return edits.length > 0;
  }

  archive(rows: Row[]): boolean {
    return this.moveToRole(rows, 'archive', this.texts.actions.done.archive);
  }

  reportSpam(rows: Row[]): boolean {
    return this.moveToRole(rows, 'spam', this.texts.actions.done.spam);
  }

  moveToInbox(rows: Row[]): boolean {
    const { actions, folderNames } = this.texts;
    return this.moveToRole(rows, 'inbox', (count) => actions.done.move(count, folderNames.inbox));
  }

  move(rows: Row[], folder: Folder): boolean {
    const moved = rows.filter((row) => row.folderId !== folder.id);
    if (!moved.length) return false;
    const { actions, folderNames } = this.texts;
    const name = folder.role ? folderNames[folder.role] : folder.name;
    this.offerUndo(actions.done.move(moved.length, name), [this.store.editRows(moved, { moveToFolderId: folder.id })]);
    return true;
  }

  async delete(rows: Row[]): Promise<boolean> {
    const isForGood = rows.length > 0 && rows.every((row) => this.isDiscarded(row));
    if (!isForGood) return this.moveToRole(rows, 'trash', this.texts.actions.done.delete);
    const { actions } = this.texts;
    const question = { title: actions.foreverTitle, text: actions.foreverText(rows.length), action: actions.deleteForever };
    if (!(await this.dialogs.confirm({ ...question, isDanger: true }))) return false;
    this.store.editRows(rows, {}, true);
    this.toasts.show(actions.done.forever(rows.length));
    return true;
  }

  change(rows: Row[], change: MailChange): void {
    if (rows.length) this.store.editRows(rows, change);
  }

  deleteMessage(mailboxId: string, message: MessageSummary): void {
    const trash = folderWithRole(this.store.folders(mailboxId) ?? [], 'trash');
    if (!trash || message.folderId === trash.id) return;
    const edit = this.store.editMessages(mailboxId, [message], { moveToFolderId: trash.id });
    this.offerUndo(this.texts.actions.done.delete(1), [edit]);
  }

  async empty(mailboxId: string, folder: Folder): Promise<void> {
    const { folder: words, folderNames } = this.texts;
    const name = folder.role ? folderNames[folder.role] : folder.name;
    const action = folder.role === 'spam' ? words.emptySpam : words.emptyTrash;
    const question = { title: words.emptyTitle(name), text: words.emptyText(folder.messageCount), action, isDanger: true };
    if (!(await this.dialogs.confirm(question))) return;
    let deleted = 0;
    try {
      for (let hasMore = true; hasMore; ) {
        const answer = await mail.emptyFolder(mailboxId, folder.id);
        deleted += answer.deleted;
        hasMore = answer.hasMore && answer.deleted > 0;
      }
      this.toasts.show(words.emptied(deleted));
    } catch (error) {
      this.toasts.show(problemText(error, this.texts));
    }
    void this.store.sync(mailboxId);
  }

  async deleteFolder(mailboxId: string, folder: Folder): Promise<boolean> {
    const { folder: words } = this.texts;
    const question = { title: words.delete, text: words.deleteText(folder.name), action: words.delete, isDanger: true };
    if (!(await this.dialogs.confirm(question))) return false;
    try {
      await mail.deleteFolder(mailboxId, folder.id);
    } catch (error) {
      this.toasts.show(problemText(error, this.texts));
      return false;
    }
    void this.store.sync(mailboxId);
    return true;
  }
}
