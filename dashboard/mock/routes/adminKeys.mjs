import { randomBytes } from 'node:crypto';
import { HttpError, daysAgo, hoursAgo, iso, newId, validate } from '../lib.mjs';
import { SCOPES } from './credentials.mjs';

const ADMIN_SCOPES = ['tenants', 'users', 'usage', ...SCOPES];

const seed = () => [{ id: newId(), name: 'Customer portal', prefix: 'egma_7f3k2m9q', scopes: ['tenants', 'users', 'usage', 'domains', 'mailboxes'], createdAt: daysAgo(21), lastUsedAt: hoursAgo(2) }];

export function register(r, state) {
  const keys = () => (state.shared.adminKeys ??= seed());

  r.get('/api/v1/admin/api-keys', () => keys());
  r.post('/api/v1/admin/api-keys', (ctx) => {
    const name = String(ctx.body?.name ?? '').trim();
    const scopes = ctx.body?.scopes;
    validate((fail) => {
      if (!name) fail('name', 'A name is required.');
      if (!Array.isArray(scopes) || !scopes.length) fail('scopes', 'Select at least one scope.');
      else if (scopes.some((scope) => !ADMIN_SCOPES.includes(scope))) fail('scopes', 'Unknown scope.');
    });
    const prefix = `egma_${randomBytes(4).toString('hex')}`;
    const created = { id: newId(), name, prefix, scopes, createdAt: iso(), lastUsedAt: null };
    keys().push(created);
    return { status: 201, body: { ...created, key: `${prefix}_${randomBytes(32).toString('base64url')}` } };
  });
  r.delete('/api/v1/admin/api-keys/:id', (ctx) => {
    const at = keys().findIndex((key) => key.id === ctx.params.id);
    if (at < 0) throw new HttpError(404, 'not_found', 'Admin key not found.');
    keys().splice(at, 1);
  });
}
