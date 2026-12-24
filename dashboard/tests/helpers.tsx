import { fireEvent, screen, waitFor, within } from '@testing-library/dom';
import { expect, vi } from 'vitest';
import { provideLocation } from 'eggmail-ui';
import type { Child } from 'eggmail-ui';
import { clearPage, show } from 'eggmail-ui/testing';
import { AppContext } from '../src/state/app';
import type { AppState } from '../src/state/app';
import type { Capabilities, HistoryMode, Role } from '../src/api/types';

export interface RecordedCall {
  method: string;
  path: string;
  query: URLSearchParams;
  headers: Headers;
  body: unknown;
}

export type RouteHandler = unknown | ((call: RecordedCall, params: Record<string, string>) => unknown);

export function json(body: unknown, status = 200, headers: Record<string, string> = {}): Response {
  return new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json', ...headers } });
}

export function problem(status: number, code: string, extra: Record<string, unknown> = {}, headers: Record<string, string> = {}): Response {
  return new Response(JSON.stringify({ type: `https://eggmail.example/problems/${code}`, title: code, status, code, request_id: 'req-test', ...extra }), {
    status,
    headers: { 'Content-Type': 'application/problem+json', ...headers },
  });
}

function compile(pattern: string): { method: string; re: RegExp; names: string[] } {
  const [method, path] = pattern.split(' ');
  const names: string[] = [];
  const re = new RegExp('^' + path.replace(/:([A-Za-z]+)/g, (_m, n) => (names.push(n), '([^/]+)')) + '$');
  return { method, re, names };
}

export function mockFetch(routes: Record<string, RouteHandler> = {}) {
  const calls: RecordedCall[] = [];
  const table = Object.entries(routes).map(([k, v]) => ({ ...compile(k), handler: v }));
  const fn = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = new URL(typeof input === 'string' ? input : input instanceof URL ? input.href : input.url, 'http://localhost');
    const method = (init?.method ?? 'GET').toUpperCase();
    let body: unknown;
    if (typeof init?.body === 'string') {
      try {
        body = JSON.parse(init.body);
      } catch {
        body = init.body;
      }
    }
    const call: RecordedCall = { method, path: url.pathname, query: url.searchParams, headers: new Headers(init?.headers), body };
    calls.push(call);
    for (const r of table) {
      if (r.method !== method) continue;
      const m = r.re.exec(url.pathname);
      if (!m) continue;
      const params: Record<string, string> = {};
      r.names.forEach((n, i) => (params[n] = decodeURIComponent(m[i + 1])));
      const out = typeof r.handler === 'function' ? await (r.handler as (c: RecordedCall, p: Record<string, string>) => unknown)(call, params) : r.handler;
      if (out instanceof Response) return out;
      if (out === undefined) return new Response(null, { status: 204 });
      return json(out);
    }
    return problem(404, 'not_found', { detail: `no mock for ${method} ${url.pathname}` });
  });
  vi.stubGlobal('fetch', fn);
  return { fn, calls, callsTo: (method: string, path: string) => calls.filter((c) => c.method === method && c.path === path) };
}

export function makeCapabilities(over: Partial<Capabilities> & { mode?: HistoryMode } = {}): Capabilities {
  const { mode, ...rest } = over;
  return {
    version: '0.1.0',
    backend: 'sqlite',
    history: { mode: mode ?? 'full' },
    content: { retentionDays: 7, storeAttachments: false },
    limits: { maxMessageBytes: 26214400, maxRecipients: 50 },
    inbound: { enabled: false },
    warnings: [],
    ...rest,
  };
}

type LiveName = 'status' | 'me' | 'capabilities' | 'offlineError' | 'signInNotice' | 'tenants' | 'tenantId' | 'historyMode' | 'isAdmin';
type Plain = { [K in LiveName]: ReturnType<AppState[K]> };

export type AppChange = Partial<Plain & Omit<AppState, LiveName>> & { role?: Role; mode?: HistoryMode };

export function makeApp({ role = 'tenant', mode = 'full', ...change }: AppChange = {}): AppState {
  const plain: Plain = {
    status: 'authenticated',
    me: { user: role, userId: `u_${role}`, role, tenantId: role === 'admin' ? null : 't_1', csrfToken: 'csrf-test' },
    capabilities: makeCapabilities({ mode }),
    offlineError: null,
    signInNotice: null,
    tenants: [],
    tenantId: role === 'admin' ? 't_1' : null,
    historyMode: mode,
    isAdmin: role === 'admin',
  };
  const acts: Omit<AppState, LiveName> = {
    setTenantId: () => {},
    login: async () => null,
    enter: async () => {},
    logout: async () => {},
    retry: () => {},
    refreshCapabilities: async () => {},
    refreshMe: async () => {},
    refreshTenants: async () => {},
  };
  const all = { ...plain, ...acts, ...change } as Record<string, unknown>;
  const live = Object.fromEntries(Object.keys(plain).map((name) => [name, () => all[name]]));
  return { ...all, ...live } as unknown as AppState;
}

export function renderWithApp(ui: () => Child, change: AppChange = {}) {
  const container = show(() => {
    provideLocation(() => true);
    AppContext.provide(makeApp(change));
    return ui();
  });
  return { container, unmount: clearPage };
}

export const flush = () => new Promise<void>((r) => setTimeout(r, 0));

export async function rowAction(name: string): Promise<HTMLButtonElement> {
  for (const trigger of await screen.findAllByRole('button', { name: /^Actions for / })) {
    fireEvent.click(trigger);
    const menu = await screen.findByRole('menu');
    const action = within(menu).queryByRole('menuitem', { name });
    if (action) return action as HTMLButtonElement;
    fireEvent.click(trigger);
    await waitFor(() => expect(screen.queryByRole('menu')).toBeNull());
  }
  throw new Error(`No row has the action "${name}".`);
}

export async function openForm(name: string): Promise<void> {
  fireEvent.click(await screen.findByRole('button', { name }));
  await screen.findByRole('dialog');
}
