import { TokenEventSource } from '../../../web-shared/eventStream';
import { surroundings } from '../../../web-shared/surroundings';
import { ApiError, mail, session } from '../api/mail';
import type { MailStore } from './mail';

const FIRST_PAUSE_MS = 2_000;
const LONGEST_PAUSE_MS = 60_000;
const OFFLINE_CHECK_MS = 10_000;

interface Announcement {
  mailboxes: { id: string; changeSequence: number }[];
}

export class LiveUpdates {
  private source: EventSource | TokenEventSource | null = null;
  private pause = FIRST_PAUSE_MS;
  private timer: ReturnType<typeof setTimeout> | undefined;
  private checks: ReturnType<typeof setInterval> | undefined;
  private isStopped = false;

  constructor(private readonly store: MailStore) {}

  start(): void {
    window.addEventListener('online', this.check);
    window.addEventListener('offline', this.leave);
    document.addEventListener('visibilitychange', this.look);
    this.checks = setInterval(() => {
      if (!this.store.isOnline) this.check();
    }, OFFLINE_CHECK_MS);
    this.connect();
  }

  stop(): void {
    this.isStopped = true;
    window.removeEventListener('online', this.check);
    window.removeEventListener('offline', this.leave);
    document.removeEventListener('visibilitychange', this.look);
    clearInterval(this.checks);
    clearTimeout(this.timer);
    this.source?.close();
  }

  private connect(): void {
    if (this.isStopped) return;
    clearTimeout(this.timer);
    this.source?.close();
    const address = mail.eventsAddress();
    const source = surroundings().isEmbedded ? new TokenEventSource(address) : new EventSource(address);
    this.source = source;
    source.addEventListener('mailboxes', (event) => void this.compareMailboxes(event));
    source.addEventListener('changed', (event) => this.follow(event));
    source.addEventListener('open', () => {
      this.pause = FIRST_PAUSE_MS;
      this.store.setOnline(true);
    });
    source.addEventListener('error', () => {
      source.close();
      if (this.source !== source || this.isStopped) return;
      this.source = null;
      void this.isReachable();
      this.timer = setTimeout(() => this.connect(), this.pause);
      this.pause = Math.min(this.pause * 2, LONGEST_PAUSE_MS);
    });
  }

  private readonly look = () => {
    if (document.visibilityState !== 'visible') return;
    this.pause = FIRST_PAUSE_MS;
    if (!this.source) this.connect();
  };

  private readonly leave = () => this.store.setOnline(false);

  private readonly check = () => {
    void this.isReachable().then((isReachable) => {
      if (isReachable && !this.source) this.connect();
    });
  };

  private async isReachable(): Promise<boolean> {
    try {
      await (surroundings().isEmbedded ? session.capabilities() : session.me());
      this.store.setOnline(true);
      return true;
    } catch (error) {
      if (!(error instanceof ApiError)) return false;
      if (error.status === 0) this.store.setOnline(false);
      if (error.status === 401) void this.store.reloadMailboxes().catch(() => undefined);
      return false;
    }
  }

  private async compareMailboxes(event: MessageEvent<string>): Promise<void> {
    const announced = readAnnouncement(event);
    const known = new Set(this.store.mailboxes.map((mailbox) => mailbox.id));
    const isSame = announced.length === known.size && announced.every((mailbox) => known.has(mailbox.id));
    if (!isSame) await this.store.reloadMailboxes().catch(() => undefined);
    this.follow(event);
  }

  private follow(event: MessageEvent<string>): void {
    for (const { id, changeSequence } of readAnnouncement(event)) {
      if (this.store.isBehind(id, changeSequence)) void this.store.sync(id);
    }
  }
}

function readAnnouncement(event: MessageEvent<string>): Announcement['mailboxes'] {
  try {
    return (JSON.parse(event.data) as Announcement).mailboxes ?? [];
  } catch {
    return [];
  }
}
