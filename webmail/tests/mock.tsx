import { render } from '@testing-library/preact';
import { afterEach, vi } from 'vitest';
import { MockApp } from '../mock/app.mjs';
import type { MockMailbox } from '../mock/app.mjs';
import { session, setCsrfToken } from '../src/api/mail';
import { Webmail } from '../src/app';
import { useAsCleanRoom } from '../src/lib/cleanRoom';
import { createApp } from '../src/state/app';
import type { App } from '../src/state/app';

const PASSWORD = 'eggmail-demo';
const HURRY = 50;
const nodeFetch = globalThis.fetch;
const opened: Bridge[] = [];

afterEach(async () => {
  for (const bridge of opened.splice(0)) await bridge.close();
  useAsCleanRoom(null);
});

function bytesOf(content: Blob): Promise<Uint8Array<ArrayBuffer>> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(new Uint8Array(reader.result as ArrayBuffer));
    reader.onerror = () => reject(reader.error);
    reader.readAsArrayBuffer(content);
  });
}

export interface Bridge {
  personal: MockMailbox;
  support: MockMailbox;
  orders: MockMailbox;
  server: MockApp;
  asked: string[];
  isOffline: boolean;
  signIn: (user: string) => Promise<void>;
  open: (path?: string) => App;
  close: () => Promise<void>;
}

export async function openMock(): Promise<Bridge> {
  const server = new MockApp({ hurry: HURRY });
  const base = `http://127.0.0.1:${await server.listen()}`;
  let cookie = '';
  const sessionToken = () => cookie.split('=')[1] ?? '';

  const answer = async (address: string, init: RequestInit = {}): Promise<Response> => {
    const { signal, headers, method = 'GET', body } = init;
    if (bridge.isOffline) throw new TypeError('The network is off.');
    if (signal?.aborted) throw new DOMException('Aborted', 'AbortError');
    bridge.asked.push(`${method} ${address.replace(/^\/api\/v1\//, '')}`);
    const sent = { method, body, headers: { ...(headers as Record<string, string>), Cookie: cookie }, redirect: 'manual' as const };
    const response = await nodeFetch(new URL(address, base), sent);
    const [set] = response.headers.getSetCookie();
    if (set) cookie = set.split(';')[0] ?? '';
    if (signal?.aborted) throw new DOMException('Aborted', 'AbortError');
    return response;
  };

  class BridgedUpload extends EventTarget {
    readonly upload = new EventTarget();
    status = 0;
    responseText = '';
    private method = 'GET';
    private address = '';
    private isStopped = false;
    private readonly sentHeaders: Record<string, string> = {};
    private headers = new Headers();

    open(method: string, address: string): void {
      Object.assign(this, { method, address });
    }

    setRequestHeader(name: string, value: string): void {
      this.sentHeaders[name] = value;
    }

    getResponseHeader(name: string): string | null {
      return this.headers.get(name);
    }

    abort(): void {
      this.isStopped = true;
      this.dispatchEvent(new Event('abort'));
    }

    send(content: Blob): void {
      void this.carryOut(content);
    }

    private async carryOut(content: Blob): Promise<void> {
      try {
        const { size } = content;
        this.upload.dispatchEvent(new ProgressEvent('progress', { loaded: size / 2, total: size }));
        const response = await answer(this.address, { method: this.method, headers: this.sentHeaders, body: await bytesOf(content) });
        const responseText = await response.text();
        if (this.isStopped) return;
        Object.assign(this, { status: response.status, headers: response.headers, responseText });
        this.dispatchEvent(new Event('load'));
      } catch {
        if (!this.isStopped) this.dispatchEvent(new Event('error'));
      }
    }
  }

  class BridgedEvents extends EventTarget {
    private onClose: () => void = () => undefined;

    constructor() {
      super();
      queueMicrotask(() => this.connect());
    }

    private connect(): void {
      const signedIn = server.state.sessions.get(sessionToken());
      if (!signedIn || bridge.isOffline) return void this.dispatchEvent(new Event('error'));
      this.dispatchEvent(new Event('open'));
      server.state.follow(signedIn.user, {
        writeHead: () => undefined,
        write: (text) => this.pass(text),
        on: (_, listener) => (this.onClose = listener),
        end: () => this.close(),
      });
    }

    private pass(text: string): void {
      const [, event, data] = /^event: (\w+)\ndata: (.*)\n\n$/.exec(text) ?? [];
      if (event) this.dispatchEvent(new MessageEvent(event, { data }));
    }

    close(): void {
      this.onClose();
    }
  }

  vi.stubGlobal('fetch', answer);
  vi.stubGlobal('XMLHttpRequest', BridgedUpload);
  vi.stubGlobal('EventSource', BridgedEvents);
  useAsCleanRoom(window);

  const [personal, support, orders] = server.state.mailboxes as [MockMailbox, MockMailbox, MockMailbox];
  const bridge: Bridge = {
    personal,
    support,
    orders,
    server,
    asked: [],
    isOffline: false,
    signIn: async (user) => {
      await session.signIn(user, PASSWORD, false);
      setCsrfToken((await session.me()).csrfToken);
    },
    open: (path = '/mail/') => {
      window.history.replaceState(null, '', path);
      const app = createApp();
      render(<Webmail app={app} />);
      return app;
    },
    close: () => server.close(),
  };
  opened.push(bridge);
  return bridge;
}
