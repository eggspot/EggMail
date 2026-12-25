import type { FieldError, Problem } from './problem';

export type { FieldError, Problem } from './problem';

export class ApiError extends Error {
  readonly status: number;
  readonly code: string;
  readonly title: string;
  readonly detail: string;
  readonly reason?: string;
  readonly requestId?: string;
  readonly fieldErrors: FieldError[];
  readonly retryAfter?: number;
  readonly problem: Problem;

  constructor(problem: Problem, retryAfterSeconds?: number) {
    super(problem.detail || problem.title || `HTTP ${problem.status}`);
    this.name = 'ApiError';
    this.problem = problem;
    this.status = problem.status;
    this.code = problem.code || defaultCode(problem.status);
    this.title = problem.title || '';
    this.detail = problem.detail || '';
    this.reason = typeof problem.reason === 'string' ? problem.reason : undefined;
    this.requestId = problem.request_id;
    this.fieldErrors = Array.isArray(problem.errors) ? problem.errors : [];
    this.retryAfter = retryAfterSeconds;
  }
}

function defaultCode(status: number): string {
  switch (status) {
    case 0:
      return 'network_error';
    case 401:
      return 'unauthorized';
    case 403:
      return 'forbidden';
    case 404:
      return 'not_found';
    case 429:
      return 'rate_limited';
    case 503:
      return 'not_ready';
    default:
      return status >= 500 ? 'server_error' : 'http_error';
  }
}

export type Method = 'GET' | 'POST' | 'PUT' | 'PATCH' | 'DELETE';
export type Query = Record<string, string | number | boolean | undefined | null>;

export interface RequestOptions {
  query?: Query;
  body?: unknown;
  headers?: Record<string, string>;
  signal?: AbortSignal;
  skipUnauthorizedHandler?: boolean;
}

export interface UploadOptions {
  query?: Query;
  contentType?: string;
  signal?: AbortSignal;
  onProgress?: (sentBytes: number, totalBytes: number) => void;
}

const MUTATING = new Set<Method>(['POST', 'PUT', 'PATCH', 'DELETE']);

export const API_BASE = '/api/v1';

export type TokenSource = (isRefused: boolean) => Promise<string>;

interface ClientState {
  csrfToken: string | null;
  tenantId: string | null;
  onUnauthorized: (() => void) | null;
  server: string;
  tokens: TokenSource | null;
}

const state: ClientState = { csrfToken: null, tenantId: null, onUnauthorized: null, server: '', tokens: null };

export function useServer(address: string, tokens: TokenSource): () => void {
  state.server = new URL(address).origin;
  state.tokens = tokens;
  return () => {
    state.server = '';
    state.tokens = null;
  };
}

export function setCsrfToken(token: string | null | undefined): void {
  state.csrfToken = token || null;
}

export function getCsrfToken(): string | null {
  return state.csrfToken;
}

export function setTenantId(id: string | null): void {
  state.tenantId = id || null;
}

export function getTenantId(): string | null {
  return state.tenantId;
}

function sessionRefused(tokenOfRequest: string | null): void {
  if (tokenOfRequest === state.csrfToken) state.onUnauthorized?.();
}

export function setUnauthorizedHandler(handler: (() => void) | null): void {
  state.onUnauthorized = handler;
}

export function buildUrl(path: string, query?: Query): string {
  const isWhole = state.server !== '' && path.startsWith(`${state.server}/`);
  const base = isWhole ? path : `${state.server}${path.startsWith('/') ? path : `${API_BASE}/${path}`}`;
  const search = new URLSearchParams();
  for (const [name, value] of Object.entries(query ?? {})) {
    if (value === undefined || value === null || value === '') continue;
    search.set(name, String(value));
  }
  const text = search.toString();
  return text ? `${base}?${text}` : base;
}

function headersFor(method: Method, headers: Record<string, string> = {}): Record<string, string> {
  const all: Record<string, string> = { Accept: 'application/json', ...headers };
  if (MUTATING.has(method) && state.csrfToken) all['X-CSRF-Token'] = state.csrfToken;
  if (state.tenantId) all['X-Tenant-Id'] = state.tenantId;
  return all;
}

function secondsOf(retryAfter: string | null): number | undefined {
  const seconds = Number(retryAfter);
  return Number.isFinite(seconds) && seconds > 0 ? seconds : undefined;
}

function problemOf(status: number, contentType: string, text: string): Problem {
  if (!contentType.includes('json')) return text ? { status, detail: text.slice(0, 300) } : { status };
  try {
    const body = JSON.parse(text) as Partial<Problem> | null;
    return body && typeof body === 'object' ? { ...body, status: body.status ?? status } : { status };
  } catch {
    return { status };
  }
}

async function errorOf(response: Response): Promise<ApiError> {
  const text = await response.text().catch(() => '');
  const problem = problemOf(response.status, response.headers.get('Content-Type') || '', text);
  return new ApiError(problem, secondsOf(response.headers.get('Retry-After')));
}

function parsed<T>(status: number, text: string): T {
  if (status === 204 || !text) return undefined as T;
  try {
    return JSON.parse(text) as T;
  } catch {
    const detail = 'The server returned a body that is not JSON.';
    throw new ApiError({ status, code: 'bad_response', title: 'Unexpected response', detail });
  }
}

function networkError(cause: unknown): ApiError {
  return new ApiError({ status: 0, code: 'network_error', title: 'Network error', detail: String(cause) });
}

export function isAbort(error: unknown): boolean {
  return error instanceof DOMException && error.name === 'AbortError';
}

export function isNetworkError(error: unknown): boolean {
  return error instanceof ApiError && error.status === 0;
}

async function tokenHeader(isRefused: boolean): Promise<Record<string, string>> {
  return state.tokens ? { Authorization: `Bearer ${await state.tokens(isRefused)}` } : {};
}

async function asked(url: string, init: RequestInit, isRefused = false): Promise<Response> {
  const headers = { ...(init.headers as Record<string, string> | undefined), ...(await tokenHeader(isRefused)) };
  return fetch(url, { ...init, headers, credentials: state.tokens ? 'omit' : 'same-origin', cache: 'no-store' });
}

async function fetched(url: string, init: RequestInit, skipUnauthorizedHandler = false): Promise<Response> {
  const { csrfToken } = state;
  let response: Response;
  try {
    response = await asked(url, init);
    if (response.status === 401 && state.tokens) response = await asked(url, init, true);
  } catch (error) {
    throw isAbort(error) ? error : networkError(error);
  }
  if (response.ok) return response;
  const error = await errorOf(response);
  if (error.status === 401 && !skipUnauthorizedHandler) sessionRefused(csrfToken);
  throw error;
}

export async function request<T>(method: Method, path: string, options: RequestOptions = {}): Promise<T> {
  const headers = headersFor(method, options.headers);
  let body: string | undefined;
  if (options.body !== undefined) {
    headers['Content-Type'] = 'application/json';
    body = JSON.stringify(options.body);
  }
  const init = { method, headers, body, signal: options.signal };
  const response = await fetched(buildUrl(path, options.query), init, options.skipUnauthorizedHandler);
  return parsed<T>(response.status, response.status === 204 ? '' : await response.text());
}

export const http = {
  get: <T>(path: string, query?: Query, signal?: AbortSignal) => request<T>('GET', path, { query, signal }),
  post: <T>(path: string, body?: unknown, options?: RequestOptions) => request<T>('POST', path, { ...options, body }),
  put: <T>(path: string, body?: unknown) => request<T>('PUT', path, { body }),
  patch: <T>(path: string, body?: unknown) => request<T>('PATCH', path, { body }),
  del: <T>(path: string) => request<T>('DELETE', path),
};

export async function download(path: string, signal?: AbortSignal): Promise<Blob> {
  const headers: Record<string, string> = state.tenantId ? { 'X-Tenant-Id': state.tenantId } : {};
  const response = await fetched(buildUrl(path), { method: 'GET', headers, signal });
  return response.blob();
}

export async function openStream(address: string, signal: AbortSignal): Promise<ReadableStream<Uint8Array<ArrayBuffer>>> {
  const response = await fetched(address, { method: 'GET', headers: { Accept: 'text/event-stream' }, signal });
  if (!response.body) throw networkError('The stream has no content.');
  return response.body;
}

export async function saveFile(path: string): Promise<void> {
  const response = await fetched(buildUrl(path), { method: 'GET' });
  const link = document.createElement('a');
  link.href = URL.createObjectURL(await response.blob());
  link.download = fileNameOf(response.headers.get('Content-Disposition') ?? '');
  link.click();
  setTimeout(() => URL.revokeObjectURL(link.href), 60_000);
}

function fileNameOf(disposition: string): string {
  const encoded = /filename\*=UTF-8''([^;]+)/i.exec(disposition)?.[1];
  try {
    return encoded ? decodeURIComponent(encoded) : (/filename="([^"]*)"/i.exec(disposition)?.[1] ?? 'file');
  } catch {
    return 'file';
  }
}

export async function upload<T>(method: Method, path: string, content: Blob, options: UploadOptions = {}): Promise<T> {
  const token = await tokenHeader(false);
  try {
    return await uploaded<T>(method, path, content, options, token);
  } catch (error) {
    if (!state.tokens || !(error instanceof ApiError) || error.status !== 401) throw error;
    return uploaded<T>(method, path, content, options, await tokenHeader(true));
  }
}

function uploaded<T>(method: Method, path: string, content: Blob, options: UploadOptions, token: Record<string, string>): Promise<T> {
  return new Promise<T>((resolve, reject) => {
    const { signal, onProgress } = options;
    const { csrfToken } = state;
    const call = new XMLHttpRequest();
    const stop = () => call.abort();
    const finish = (settle: () => void) => {
      signal?.removeEventListener('abort', stop);
      settle();
    };
    const aborted = () => new DOMException('The upload was cancelled.', 'AbortError');
    if (signal?.aborted) return reject(aborted());

    call.open(method, buildUrl(path, options.query));
    const contentType = options.contentType || content.type || 'application/octet-stream';
    for (const [name, value] of Object.entries(headersFor(method, { 'Content-Type': contentType, ...token }))) {
      call.setRequestHeader(name, value);
    }
    call.upload.addEventListener('progress', (event) => onProgress?.(event.loaded, event.total || content.size));
    call.addEventListener('abort', () => finish(() => reject(aborted())));
    call.addEventListener('error', () => finish(() => reject(networkError('The upload was interrupted.'))));
    call.addEventListener('load', () =>
      finish(() => {
        if (call.status >= 200 && call.status < 300) {
          try {
            return resolve(parsed<T>(call.status, call.responseText));
          } catch (error) {
            return reject(error);
          }
        }
        const type = call.getResponseHeader('Content-Type') || '';
        const problem = problemOf(call.status, type, call.responseText);
        if (call.status === 401) sessionRefused(csrfToken);
        reject(new ApiError(problem, secondsOf(call.getResponseHeader('Retry-After'))));
      }),
    );
    signal?.addEventListener('abort', stop);
    call.send(content);
  });
}

export async function probeReady(): Promise<{ ready: boolean; warnings?: unknown }> {
  try {
    const response = await fetch(`${state.server}/readyz`, { cache: 'no-store', credentials: 'same-origin' });
    const answer = (await response.json().catch(() => ({}))) as { warnings?: unknown };
    return { ready: response.ok, warnings: answer.warnings };
  } catch {
    return { ready: false };
  }
}

export function itemsOf<T>(value: T[] | { items: T[] } | null | undefined): T[] {
  if (!value) return [];
  return Array.isArray(value) ? value : (value.items ?? []);
}
