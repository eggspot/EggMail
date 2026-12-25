import { readFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { extname, join, normalize, sep } from 'node:path';
import { fileURLToPath } from 'node:url';
import { bodyOf, cookiesOf, missing, refuse, Refusal, Router } from './http.mjs';
import { addMailRoutes, addWritingRoutes } from './routes/mail.mjs';
import { addOrganizingRoutes } from './routes/organizing.mjs';
import { addAccountRoutes, addPersonalRoutes } from './routes/personal.mjs';
import { addSessionRoutes } from './routes/session.mjs';
import { addAgentRoutes, addImportRoutes, addLinkedServerRoutes, addMailAppRoutes } from './routes/settings.mjs';
import { MockState } from './state.mjs';

const DIST = join(fileURLToPath(import.meta.url), '..', '..', 'dist');
const TYPES = {
  '.html': 'text/html; charset=utf-8',
  '.js': 'text/javascript; charset=utf-8',
  '.css': 'text/css; charset=utf-8',
  '.svg': 'image/svg+xml',
  '.png': 'image/png',
  '.webmanifest': 'application/manifest+json',
};

export const APP_POLICY = [
  "default-src 'self'",
  "script-src 'self'",
  "style-src 'self'",
  "img-src 'self' data: blob:",
  "connect-src 'self'",
  "base-uri 'none'",
  "form-action 'self'",
  "frame-ancestors 'none'",
  "object-src 'none'",
].join('; ');

const framePolicy = (images) =>
  `default-src 'none'; style-src 'unsafe-inline'; img-src ${images}; base-uri 'none'; form-action 'none'; frame-ancestors 'self'`;

export const FRAME_POLICIES = {
  '/mail/frames/message.html': framePolicy('blob: data:'),
  '/mail/frames/message-with-images.html': framePolicy('blob: data: https: http:'),
};

function pageHeaders(path, type) {
  const policy = FRAME_POLICIES[path];
  return {
    'Content-Type': type,
    'Content-Security-Policy': policy ?? APP_POLICY,
    'X-Frame-Options': policy ? 'SAMEORIGIN' : 'DENY',
    'X-Content-Type-Options': 'nosniff',
    'Referrer-Policy': 'no-referrer',
  };
}

async function sendPage(path, dist, response) {
  if (path === '/') return response.writeHead(302, { Location: '/mail/' }).end();
  const isFile = extname(path) !== '';
  const file = normalize(join(dist, isFile ? path.replace(/^\/mail/, '') : 'index.html'));
  const content = file.startsWith(dist + sep) && (await readFile(file).catch(() => null));
  if (!content) return response.writeHead(404).end();
  response.writeHead(200, pageHeaders(path, TYPES[extname(file)] ?? 'application/octet-stream')).end(content);
}

function sendJson(response, status, body, headers = {}) {
  const text = body === undefined ? undefined : JSON.stringify(body);
  const type = status >= 400 ? 'application/problem+json' : 'application/json';
  response.writeHead(status, { 'Cache-Control': 'no-store', ...(text && { 'Content-Type': type }), ...headers }).end(text);
}

function sendFile(response, { file, fileName, type, originalType }) {
  response
    .writeHead(200, {
      'Content-Type': type,
      'Content-Length': file.length,
      'Content-Disposition': `attachment; filename*=UTF-8''${encodeURIComponent(fileName)}`,
      'Content-Security-Policy': 'sandbox',
      ...(originalType && { 'X-Original-Content-Type': originalType }),
    })
    .end(file);
}

export class MockApp {
  constructor({ dist = DIST, hurry, latency = 0 } = {}) {
    Object.assign(this, { dist, latency, state: new MockState({ hurry }), router: new Router() });
    const { router, state } = this;
    addSessionRoutes(router, state);
    addAccountRoutes(router);
    addOrganizingRoutes(router, state);
    addPersonalRoutes(router, state);
    addMailRoutes(router, state);
    addWritingRoutes(router, state);
    addMailAppRoutes(router, state);
    addImportRoutes(router, state);
    addAgentRoutes(router, state);
    addLinkedServerRoutes(router, state);
    this.server = createServer((request, response) => void this.answer(request, response));
  }

  async listen(port = 0, host = '127.0.0.1') {
    await new Promise((resolve) => this.server.listen(port, host, resolve));
    return this.server.address().port;
  }

  async close() {
    this.state.close();
    this.server.closeAllConnections();
    await new Promise((resolve) => this.server.close(resolve));
  }

  async answer(request, response) {
    const url = new URL(request.url, `http://${request.headers.host}`);
    try {
      if (this.latency) await new Promise((resolve) => setTimeout(resolve, this.latency));
      if (url.pathname === '/readyz') return sendJson(response, 200, { status: 'ready', warnings: [] });
      if (url.pathname.startsWith('/mock/')) return sendJson(response, 200, await this.control(url.pathname, request));
      if (!url.pathname.startsWith('/api/')) return await sendPage(url.pathname, this.dist, response);
      await this.answerApi(request, response, url);
    } catch (error) {
      if (!(error instanceof Refusal)) console.error(error);
      const { status = 500, code = 'server_error', message, extra, headers } = error;
      sendJson(response, status, { title: code, status, code, detail: message, ...extra }, headers);
    }
  }

  async control(path, request) {
    if (path === '/mock/expire-sessions') return this.state.sessions.clear();
    if (path === '/mock/new-message') {
      const { id } = this.state.receive(JSON.parse(await bodyOf(request)));
      return { id };
    }
    return missing('mock control');
  }

  async answerApi(request, response, url) {
    const { route, params } = this.router.find(request.method, url.pathname);
    const { isPublic, isStream, isRaw, permission } = route.options;
    const token = cookiesOf(request.headers.cookie).eggmail_session;
    const known = this.state.sessions.get(token);
    const session = known?.isWaiting ? undefined : known;
    if (!session && !isPublic) refuse(401, 'unauthorized', 'Sign in first.');
    if (!isPublic && request.method !== 'GET' && request.headers['x-csrf-token'] !== session.csrfToken) {
      refuse(403, 'csrf_failed', 'The X-CSRF-Token header is missing or wrong.');
    }
    const query = Object.fromEntries(url.searchParams);
    const raw = await bodyOf(request);
    const context = { request, response, session, token, params, query, raw, origin: url.origin };
    if (permission) {
      context.mailbox = this.state.mailboxFor(session.user, params.id, permission) ?? missing('mailbox');
    }
    if (!isRaw && raw.length) context.body = JSON.parse(raw);
    const answer = await route.answer(context);
    if (isStream) return;
    if (answer?.file) return sendFile(response, answer);
    const isWhole = answer && (answer.headers !== undefined || typeof answer.status === 'number');
    if (isWhole) return sendJson(response, answer.status ?? 200, answer.body, answer.headers);
    sendJson(response, answer === undefined ? 204 : 200, answer);
  }
}
