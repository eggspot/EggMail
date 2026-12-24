import { randomBytes } from 'node:crypto';
import { HttpError } from '../lib.mjs';
import { WARNING_TEXT } from '../app.mjs';

export function capabilities(state) {
  const o = state.options;
  return {
    version: '0.1.0',
    backend: o.backend,
    history: { mode: o.history },
    content: { retentionDays: 7, storeAttachments: false },
    limits: { maxMessageBytes: 26214400, maxRecipients: 50 },
    inbound: { enabled: Boolean(o.inbound) },
    externalSignIn: o.signInService ? { provider: 'oidc', displayName: o.signInService } : null,
    linkedServers: o.gateway,
    warnings: o.warnings.map((code) => ({ code, message: WARNING_TEXT[code] || `Warning: ${code}` })),
  };
}

const COOKIE = 'eggmail_session';
const MAX_FAILURES = 5;

export function register(r, state) {
  const begin = (ctx, account) => {
    const sid = randomBytes(24).toString('hex');
    const csrf = randomBytes(16).toString('hex');
    state.sessions.set(sid, { userId: account.id, user: account.userName, role: account.role, tenantId: account.tenantId, csrf });
    ctx.setCookie.push(`${COOKIE}=${sid}; Path=/; HttpOnly; SameSite=Strict`);
    return { user: account.userName, role: account.role, tenantId: account.tenantId };
  };

  r.get('/healthz', () => ({ status: 'ok' }), { public: true });
  r.get('/readyz', () => ({ status: 'ready', warnings: capabilities(state).warnings }), { public: true });
  r.get('/api/v1/capabilities', () => capabilities(state), { public: true });

  r.get(
    '/api/v1/session/oidc',
    (ctx) => {
      if (!state.options.signInService) throw new HttpError(404, 'not_found', 'No sign-in service is set up.');
      const page = String(ctx.query.returnTo ?? '/');
      return { status: 302, headers: { Location: `${page}${page.includes('?') ? '&' : '?'}signInError=not_linked` } };
    },
    { public: true },
  );
  r.post(
    '/api/v1/session',
    (ctx) => {
      const { user, password } = ctx.body || {};
      const errors = [];
      if (!user || typeof user !== 'string') errors.push({ field: 'user', message: 'required' });
      if (!password || typeof password !== 'string') errors.push({ field: 'password', message: 'required' });
      if (errors.length) throw new HttpError(400, 'validation_failed', 'User and password are required.', { errors });
      const fails = state.loginFailures.get(user);
      if (fails && fails.count >= MAX_FAILURES && fails.until > Date.now()) {
        throw new HttpError(429, 'rate_limited', 'Too many failed sign-in attempts.', {}, { 'Retry-After': String(Math.ceil((fails.until - Date.now()) / 1000)) });
      }
      const account = state.accounts.find((a) => a.userName === user.trim().toLowerCase());
      if (!account || !account.enabled || account.password !== password) {
        const f = fails && fails.until > Date.now() ? fails : { count: 0, until: Date.now() + 60_000 };
        f.count += 1;
        state.loginFailures.set(user, f);
        throw new HttpError(401, 'unauthorized', 'Invalid user or password.');
      }
      state.loginFailures.delete(user);
      if (account.secondFactors?.length) {
        const pending = randomBytes(24).toString('hex');
        state.sessions.set(pending, { waitsFor: account, csrf: '' });
        ctx.setCookie.push(`${COOKIE}=${pending}; Path=/; HttpOnly; SameSite=Strict`);
        return { secondStep: { kinds: ['authenticator_app'], passkey: null } };
      }
      return begin(ctx, account);
    },
    { public: true },
  );
  r.post(
    '/api/v1/session/second-step',
    (ctx) => {
      const account = state.sessions.get(ctx.sid)?.waitsFor;
      if (!account || ctx.body?.code !== '123456') throw new HttpError(401, 'unauthorized', 'The code is not correct.');
      state.sessions.delete(ctx.sid);
      return begin(ctx, account);
    },
    { public: true },
  );
  r.get(
    '/api/v1/session/company',
    (ctx) => {
      const domain = String(ctx.query.address ?? '').split('@')[1];
      if (domain !== 'example.com') throw new HttpError(404, 'not_found', 'This company signs in with a password.');
      return { name: 'Acme Accounts' };
    },
    { public: true },
  );

  r.delete('/api/v1/session', (ctx) => {
    if (ctx.sid) state.sessions.delete(ctx.sid);
    ctx.setCookie.push(`${COOKIE}=; Path=/; HttpOnly; SameSite=Strict; Max-Age=0`);
    return undefined;
  });

  r.get('/api/v1/me', (ctx) => ({
    status: 200,
    body: {
      user: ctx.session.user,
      userId: ctx.session.userId,
      role: ctx.session.role,
      tenantId: ctx.session.tenantId,
      tenantName: state.tenants.find((t) => t.id === ctx.session.tenantId)?.name ?? null,
      csrfToken: ctx.session.csrf,
      hasPassword: true,
      scopes: state.accounts.find((account) => account.id === ctx.session.userId)?.scopes ?? null,
    },
    headers: { 'X-CSRF-Token': ctx.session.csrf },
  }));

  r.get('/__mock/config', () => ({ history: state.options.history, backend: state.options.backend, warnings: state.options.warnings, notReady: state.options.notReady }), { public: true });
  r.post(
    '/__mock/config',
    (ctx) => {
      const b = ctx.body || {};
      if (b.history === 'full' || b.history === 'statsonly') state.options.history = b.history;
      if (typeof b.backend === 'string') state.options.backend = b.backend;
      if (Array.isArray(b.warnings)) state.options.warnings = b.warnings.map(String);
      if (typeof b.notReady === 'boolean') state.options.notReady = b.notReady;
      if (typeof b.signInService === 'string') state.options.signInService = b.signInService;
      if (typeof b.gateway === 'boolean') state.options.gateway = b.gateway;
      return { history: state.options.history, backend: state.options.backend, warnings: state.options.warnings, notReady: state.options.notReady };
    },
    { public: true },
  );
  r.post('/__mock/reset', () => (state.reset(), { ok: true }), { public: true });
}
