import { randomBytes } from 'node:crypto';

export class Refusal extends Error {
  constructor(status, code, detail, extra = {}, headers = {}) {
    super(detail);
    Object.assign(this, { status, code, extra, headers });
  }
}

export const refuse = (status, code, detail, extra, headers) => {
  throw new Refusal(status, code, detail, extra, headers);
};
export const refuseFor = (reason, detail = reason) => refuse(409, 'conflict', detail, { reason });
export const missing = (what) => refuse(404, 'not_found', `There is no such ${what}.`);

export function invalid(field, message) {
  return refuse(400, 'validation_failed', 'The request is not valid.', { errors: [{ field, message }] });
}

export function newId() {
  return Date.now().toString(16).padStart(12, '0') + randomBytes(10).toString('hex');
}

export class Router {
  routes = [];

  add(method, path, answer, options = {}) {
    const names = [];
    const pattern = path.replace(/\{(\w+)\}/g, (_, name) => {
      names.push(name);
      return '([^/]+)';
    });
    this.routes.push({ method, pattern: new RegExp(`^/api/v1/${pattern}$`), names, answer, options });
  }

  find(method, path) {
    let isKnownPath = false;
    for (const route of this.routes) {
      const found = route.pattern.exec(path);
      if (!found) continue;
      isKnownPath = true;
      if (route.method !== method) continue;
      const params = Object.fromEntries(route.names.map((name, index) => [name, decodeURIComponent(found[index + 1])]));
      return { route, params };
    }
    return refuse(isKnownPath ? 405 : 404, isKnownPath ? 'method_not_allowed' : 'not_found', `No route for ${method} ${path}.`);
  }
}

export async function bodyOf(request, limit = 64 * 1024 * 1024) {
  const parts = [];
  let size = 0;
  for await (const part of request) {
    size += part.length;
    if (size > limit) refuse(413, 'payload_too_large', 'The body is too large.');
    parts.push(part);
  }
  return Buffer.concat(parts);
}

export function cookiesOf(header = '') {
  const pairs = header.split(';').map((part) => part.trim().split('='));
  return Object.fromEntries(pairs.filter(([name]) => name).map(([name, ...value]) => [name, value.join('=')]));
}

export function page(items, query, most = 50) {
  const start = Number(query.cursor || 0);
  const end = start + Math.min(Number(query.limit) || most, 200);
  return { items: items.slice(start, end), next_cursor: end < items.length ? String(end) : null };
}

export const listing = (items) => ({ items, next_cursor: null });
