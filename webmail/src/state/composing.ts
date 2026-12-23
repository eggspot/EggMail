import { mail } from '../api/mail';
import type { Approval, Mailbox, Message } from '../api/types';
import type { LanguageChoice } from '../i18n';
import { formatsOf } from '../i18n/formats';
import { problemText } from '../lib/errors';
import { Observable } from '../lib/observable';
import type { Dialogs } from './dialogs';
import { startAgain, startAnswer, startFromDraft, startFromLink, startNew } from './drafting';
import type { AnswerMode } from './drafting';
import type { MailStore } from './mail';
import { OpenDraft } from './openDraft';
import type { DraftStart } from './openDraft';
import type { Outbox, Outgoing } from './outbox';
import { UNDO_MS } from './outbox';
import type { Toasts } from './toasts';

export type ComposerSize = 'window' | 'minimized' | 'full';

export class Composing extends Observable {
  draft: OpenDraft | null = null;
  size: ComposerSize = 'window';
  private starts = 0;

  constructor(
    private readonly store: MailStore,
    private readonly outbox: Outbox,
    private readonly toasts: Toasts,
    private readonly dialogs: Dialogs,
    private readonly language: LanguageChoice,
  ) {
    super();
    outbox.onFailed = (item) => this.tellFailure(item);
  }

  private get texts() {
    return this.language.texts;
  }

  private async begin(start: Promise<DraftStart>): Promise<void> {
    const round = ++this.starts;
    try {
      const ready = await start;
      if (round === this.starts) this.show(new OpenDraft(ready));
    } catch (error) {
      this.toasts.show(problemText(error, this.texts));
    }
  }

  startNew(mailbox: Mailbox): Promise<void> {
    return this.begin(startNew(mailbox));
  }

  startFromLink(mailbox: Mailbox, link: string): Promise<void> {
    return this.begin(startFromLink(mailbox, link));
  }

  startAnswer(mailbox: Mailbox, message: Message, mode: AnswerMode): Promise<void> {
    const { fullTime } = formatsOf(this.texts);
    return this.begin(startAnswer(mailbox, message, mode, { texts: this.texts.quote, dateOf: fullTime }));
  }

  startAgain(mailbox: Mailbox, message: Message): Promise<void> {
    return this.begin(startAgain(mailbox, message));
  }

  async openDraft(mailbox: Mailbox, draftId: string): Promise<void> {
    if (this.draft?.draftId === draftId) return this.resize('window');
    const outgoing = this.outbox.itemOfDraft(mailbox.id, draftId);
    if (outgoing) return this.takeBack(outgoing.key);
    const isOfDraft = (approval: Approval) => approval.draftId === draftId;
    const approval = this.store.approvals(mailbox.id)?.find(isOfDraft);
    await this.begin(mail.message(mailbox.id, draftId).then((draft) => startFromDraft(mailbox, draft, approval?.id ?? null)));
  }

  show(draft: OpenDraft): void {
    const previous = this.draft;
    this.draft = draft;
    this.size = 'window';
    this.changed();
    if (previous && previous !== draft) void this.putAway(previous);
  }

  resize(size: ComposerSize): void {
    this.size = size;
    this.changed();
  }

  private leave(): OpenDraft | null {
    const { draft } = this;
    draft?.leaveEditor();
    this.draft = null;
    this.changed();
    return draft;
  }

  private async putAway(draft: OpenDraft): Promise<void> {
    await draft.close();
    if (draft.saveState === 'failed') {
      const reopen = () => {
        draft.reopen();
        this.show(draft);
      };
      this.toasts.show(this.texts.composer.saveFailed, { label: this.texts.composer.restore, run: reopen });
      return;
    }
    void this.store.sync(draft.mailboxId);
  }

  async closeAndKeep(): Promise<void> {
    const draft = this.leave();
    if (!draft) return;
    if (draft.isWorthKeeping) this.toasts.show(this.texts.composer.kept);
    await this.putAway(draft);
  }

  async discard(): Promise<void> {
    const draft = this.leave();
    if (!draft) return;
    try {
      await draft.discard();
      if (draft.approvalId) this.store.forgetApproval(draft.mailboxId, draft.approvalId);
      this.toasts.show(this.texts.composer.discarded);
    } catch (error) {
      this.toasts.show(problemText(error, this.texts));
    }
    void this.store.sync(draft.mailboxId);
  }

  send(): void {
    const draft = this.leave();
    if (!draft) return;
    const item = this.outbox.add(draft);
    const { outgoing, undo } = this.texts;
    const text = this.store.isOnline ? outgoing.sent : outgoing.waiting;
    this.toasts.show(text, { label: undo, run: () => this.takeBack(item.key) }, UNDO_MS);
  }

  takeBack(key: string): void {
    const draft = this.outbox.takeBack(key);
    if (draft) this.show(draft);
  }

  private tellFailure(item: Outgoing): void {
    const { outgoing, list } = this.texts;
    const subject = item.draft.fields.subject || list.noSubject;
    const reason = problemText(item.error, this.texts);
    const action = { label: outgoing.editAgain, run: () => this.takeBack(item.key) };
    this.toasts.show(`${outgoing.failed(subject)} ${reason}`, action, 2 * UNDO_MS);
  }

  hasUnsentWork(): boolean {
    return (this.draft?.hasUnsavedWork ?? false) || (this.draft?.isUploading ?? false) || this.outbox.hasUnsent();
  }

  async discardOutgoing(key: string): Promise<void> {
    const { composer, outgoing, list } = this.texts;
    const item = this.outbox.items.find((other) => other.key === key);
    if (!item) return;
    const text = item.draft.fields.subject || list.noSubject;
    const isYes = await this.dialogs.confirm({ title: composer.discard, text, action: outgoing.delete, isDanger: true });
    if (isYes) await this.outbox.discard(key).catch((error: unknown) => this.toasts.show(problemText(error, this.texts)));
  }
}
