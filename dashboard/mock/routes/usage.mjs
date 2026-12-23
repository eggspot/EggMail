import { daysAgo, paginate, rng } from '../lib.mjs';
import { getDomains } from './domains.mjs';
import { DEFAULT_QUOTA_BYTES, getMailboxes } from './mailboxes.mjs';

const DAYS_SHOWN = 30;
const NOTHING = { mailboxCount: 0, messageCount: 0, mailboxBytes: 0, inboundBytes: 0, historyBytes: 0 };
const OTHER_CONTENT = { 'example.com': { inboundBytes: 61_000_000, historyBytes: 840_000_000 }, 'mail.example.com': { inboundBytes: 0, historyBytes: 128_000_000 } };

const withTotal = (figures) => ({ ...figures, totalBytes: figures.mailboxBytes + figures.inboundBytes + figures.historyBytes });
const add = (one, other) => Object.fromEntries(Object.keys(NOTHING).map((name) => [name, one[name] + other[name]]));

function usageByDomain(ctx) {
  const mailboxes = getMailboxes(ctx);
  return getDomains(ctx).map(({ id, name }) => {
    const own = mailboxes.filter((mailbox) => mailbox.domainId === id);
    const figures = {
      ...NOTHING,
      ...(ctx.tenantId === 't_acme' ? OTHER_CONTENT[name] : {}),
      mailboxCount: own.length,
      messageCount: own.reduce((sum, mailbox) => sum + mailbox.messageCount, 0),
      mailboxBytes: own.reduce((sum, mailbox) => sum + mailbox.usedBytes, 0),
    };
    return { domainId: id, domain: name, ...figures };
  });
}

function usageOfTenant(ctx) {
  return usageByDomain(ctx).reduce(add, NOTHING);
}

function dailyUsage(ctx) {
  const today = usageOfTenant(ctx);
  const random = rng(41);
  let share = 0.62;
  return Array.from({ length: DAYS_SHOWN }, (_, at) => {
    share = Math.min(1, share + random() * 0.025);
    const figures = Object.fromEntries(Object.entries(today).map(([name, value]) => [name, name === 'mailboxCount' ? value : Math.round(value * share)]));
    return { day: daysAgo(DAYS_SHOWN - at).slice(0, 10), tenantId: ctx.tenantId, tenantExternalId: null, domainId: null, domain: null, mailboxId: null, mailboxExternalId: null, ...withTotal(figures) };
  });
}

const contextOf = (ctx, tenantId) => ({ ...ctx, tenantId, tenantData: (key, factory) => ctx.dataOf(tenantId, key, factory) });

export function register(r, state) {
  const forTenant = { tenant: true };
  const quotaOf = (id) => state.tenants.find((tenant) => tenant.id === id)?.quotaBytes ?? null;

  r.get(
    '/api/v1/usage',
    (ctx) => ({ quotaBytes: quotaOf(ctx.tenantId), ...withTotal(usageOfTenant(ctx)), domains: usageByDomain(ctx).map(withTotal) }),
    forTenant,
  );

  r.get(
    '/api/v1/usage/mailboxes',
    (ctx) => {
      const items = getMailboxes(ctx)
        .map(({ id, domainId, address, status, quotaBytes, usedBytes, messageCount }) => ({ mailboxId: id, externalId: null, domainId, address, status, quotaBytes: quotaBytes ?? DEFAULT_QUOTA_BYTES, usedBytes, messageCount }))
        .sort((a, b) => a.address.localeCompare(b.address));
      return paginate(items, ctx.query, 50);
    },
    forTenant,
  );

  r.get('/api/v1/usage/daily', (ctx) => paginate(getMailboxes(ctx).length ? dailyUsage(ctx) : [], ctx.query, 200), forTenant);

  r.get('/api/v1/admin/usage', (ctx) =>
    paginate(
      state.tenants.map(({ id, name, quotaBytes }) => ({ tenantId: id, externalId: null, name, quotaBytes, ...withTotal(usageOfTenant(contextOf(ctx, id))) })),
      ctx.query,
      50,
    ),
  );
}
