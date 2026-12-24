import { ApiError, isNetworkError, mail } from '../api/mail';
import { Observable } from '../lib/observable';
import { randomId } from '../lib/shapes';
import type { MailStore } from './mail';
import type { OpenDraft } from './openDraft';
import type { Personal } from './personal';

export type OutgoingState = 'undoable' | 'waiting' | 'sending' | 'failed';

export interface Outgoing {
  key: string;
  draft: OpenDraft;
  state: OutgoingState;
  error: unknown;
  queuedAt: Date;
  idempotencyKey: string;
}

export class Outbox extends Observable {
  items: Outgoing[] = [];
  onFailed: (item: Outgoing) => void = () => undefined;
  private readonly timers = new Map<string, ReturnType<typeof setTimeout>>();

  constructor(
    private readonly store: MailStore,
    private readonly personal: Personal,
  ) {
    super();
  }

  get undoTime(): number {
    return this.personal.preferences.undoSeconds * 1000;
  }

  add(draft: OpenDraft): Outgoing {
    draft.leaveEditor();
    const item: Outgoing = {
      key: draft.key,
      draft,
      state: 'undoable',
      error: undefined,
      queuedAt: new Date(),
      idempotencyKey: randomId(),
    };
    this.items = [...this.items.filter((other) => other.key !== item.key), item];
    void draft.close();
    this.timers.set(item.key, setTimeout(() => void this.send(item.key), this.undoTime));
    this.changed();
    return item;
  }

  itemOfDraft(mailboxId: string, draftId: string): Outgoing | undefined {
    return this.items.find(({ draft }) => draft.mailboxId === mailboxId && draft.draftId === draftId);
  }

  takeBack(key: string): OpenDraft | null {
    const item = this.find(key);
    if (!item || item.state === 'sending') return null;
    this.remove(key);
    item.draft.reopen();
    return item.draft;
  }

  async moveToDrafts(key: string): Promise<void> {
    const draft = this.takeBack(key);
    if (!draft) return;
    draft.touch();
    await draft.close();
    void this.store.sync(draft.mailboxId);
  }

  async discard(key: string): Promise<void> {
    const draft = this.takeBack(key);
    await draft?.discard();
    if (draft) void this.store.sync(draft.mailboxId);
  }

  retry(key: string): void {
    void this.send(key);
  }

  sendWaiting(): void {
    for (const item of this.items) if (item.state === 'waiting') void this.send(item.key);
  }

  private find(key: string): Outgoing | undefined {
    return this.items.find((item) => item.key === key);
  }

  private remove(key: string): void {
    clearTimeout(this.timers.get(key));
    this.timers.delete(key);
    this.items = this.items.filter((item) => item.key !== key);
    this.changed();
  }

  private replace(key: string, change: Partial<Outgoing>): void {
    this.items = this.items.map((item) => (item.key === key ? { ...item, ...change } : item));
    this.changed();
  }

  private async send(key: string): Promise<void> {
    const item = this.find(key);
    if (!item || item.state === 'sending') return;
    clearTimeout(this.timers.get(key));
    if (!this.store.isOnline) return this.replace(key, { state: 'waiting' });
    this.replace(key, { state: 'sending', error: undefined });
    try {
      await this.hand(item);
      this.remove(key);
      item.draft.release();
      void this.store.sync(item.draft.mailboxId);
    } catch (error) {
      if (isNetworkError(error)) {
        this.replace(key, { state: 'waiting' });
        this.store.setOnline(false);
        return;
      }
      this.replace(key, { state: 'failed', error });
      this.onFailed({ ...item, error });
    }
  }

  private async hand({ draft, idempotencyKey }: Outgoing): Promise<void> {
    await draft.settled();
    const failed = draft.failedFile();
    if (failed) throw failed.error;
    if (draft.approvalId) {
      if (draft.saveState === 'failed' || !draft.draftId) throw draft.saveError;
      await mail.approve(draft.mailboxId, draft.approvalId, draft.draftId);
      return;
    }
    const message = { ...draft.message(), ...(draft.draftId ? { draftId: draft.draftId } : {}) };
    try {
      await mail.send(draft.mailboxId, message, idempotencyKey);
    } catch (error) {
      const isRepeated = error instanceof ApiError && error.code === 'idempotency_conflict';
      if (!isRepeated) throw error;
    }
  }

  hasUnsent(): boolean {
    return this.items.length > 0;
  }
}
