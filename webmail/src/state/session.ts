import { ApiError, session, setCsrfToken, setUnauthorizedHandler } from '../api/mail';
import type { Capabilities, Me } from '../api/types';
import { Observable } from '../lib/observable';

export type SessionStatus = 'loading' | 'signed_out' | 'signed_in' | 'expired' | 'unreachable';

export class Session extends Observable {
  status: SessionStatus = 'loading';
  me: Me | null = null;
  capabilities: Capabilities | null = null;

  constructor() {
    super();
    setUnauthorizedHandler(() => this.expire());
  }

  async load(): Promise<void> {
    try {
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

  async signIn(user: string, password: string, remember: boolean): Promise<void> {
    await session.signIn(user, password, remember);
    this.become(await session.me());
  }

  async signOut(): Promise<void> {
    await session.signOut();
    window.location.assign('/mail/');
  }

  async changePassword(current: string, next: string): Promise<void> {
    await session.changePassword(current, next);
    this.become(await session.me());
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
