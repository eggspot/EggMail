import { ApiError, session, setCsrfToken, setUnauthorizedHandler } from '../api/mail';
import type { SecondStep } from '../../../web-shared/account';
import type { Capabilities, Me } from '../api/types';
import { turnOffNotifications } from '../lib/notifications';
import { Observable } from '../lib/observable';

export interface Visitor {
  id: string;
  name: string;
}

export type SessionStatus = 'loading' | 'signed_out' | 'signed_in' | 'expired' | 'unreachable';

export class Session extends Observable {
  status: SessionStatus = 'loading';
  me: Me | null = null;
  capabilities: Capabilities | null = null;

  constructor(private readonly visitor: Visitor | null = null) {
    super();
    setUnauthorizedHandler(() => this.expire());
  }

  async load(): Promise<void> {
    try {
      if (this.visitor) return await this.welcome(this.visitor);
      this.capabilities ??= await session.capabilities().catch(unlessRefused);
      this.become(await session.me());
      this.capabilities = await session.capabilities();
      this.changed();
    } catch (error) {
      const isSignedOut = error instanceof ApiError && error.status === 401;
      if (isSignedOut && this.status === 'signed_in') this.status = 'expired';
      else if (isSignedOut) this.status = 'signed_out';
      else if (this.status === 'loading') this.status = 'unreachable';
      this.changed();
    }
  }

  private async welcome({ id, name }: Visitor): Promise<void> {
    this.capabilities ??= await session.capabilities();
    const tenantId = null;
    this.become({ user: name, userId: id, role: 'member', tenantId, csrfToken: null, mustChangePassword: false });
  }

  private become(me: Me): void {
    const isSomebodyElse = this.me !== null && (this.me.user !== me.user || this.me.tenantId !== me.tenantId);
    if (isSomebodyElse) return window.location.reload();
    setCsrfToken(me.csrfToken);
    this.me = me;
    this.status = 'signed_in';
    this.changed();
  }

  async retry(): Promise<void> {
    this.status = 'loading';
    this.changed();
    await this.load();
  }

  async signIn(user: string, password: string, remember: boolean): Promise<SecondStep | null> {
    const step = await session.signIn(user, password, remember);
    if (!step) await this.enter();
    return step;
  }

  async enter(): Promise<void> {
    this.become(await session.me());
  }

  async signOut(): Promise<void> {
    await turnOffNotifications().catch(() => undefined);
    await session.signOut();
    window.location.assign('/mail/');
  }

  async changePassword(current: string, next: string): Promise<void> {
    await session.changePassword(current, next);
    await this.enter();
  }

  private expire(): void {
    if (this.status !== 'signed_in') return;
    this.status = 'expired';
    this.changed();
  }
}

function unlessRefused(error: unknown): null {
  if (error instanceof ApiError && error.status !== 0 && error.status !== 503) return null;
  throw error;
}
