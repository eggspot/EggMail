import { kept } from 'eggmail-ui';
import { Observable } from '../lib/observable';

export class MailboxLists<T> extends Observable {
  private readonly lists = new Map<string, T[]>();
  private readonly nothing: T[] = [];

  constructor(private readonly ask: (mailboxId: string) => Promise<T[]>) {
    super();
  }

  of(mailboxId: string): T[] {
    return this.lists.get(mailboxId) ?? this.nothing;
  }

  isLoaded(mailboxId: string): boolean {
    return this.lists.has(mailboxId);
  }

  set(mailboxId: string, items: T[]): void {
    this.lists.set(mailboxId, kept(this.lists.get(mailboxId), items));
    this.changed();
  }

  async load(mailboxId: string): Promise<void> {
    this.set(mailboxId, await this.ask(mailboxId));
  }

  async refresh(mailboxId: string): Promise<void> {
    await this.load(mailboxId).catch(() => undefined);
  }
}
