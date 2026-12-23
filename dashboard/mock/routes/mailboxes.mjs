import { HttpError, QUOTA_PROBLEM, daysAgo, daysFromNow, iso, isQuota, minutesAgo, newId, paginate, validate } from '../lib.mjs';
import { getDomains } from './domains.mjs';

export const DEFAULT_QUOTA_BYTES = 10 * 1024 ** 3;
const PERMISSIONS = ['read', 'send', 'manage'];
const STATUSES = ['active', 'suspended', 'deleted'];
const LOCAL_PART = /^[a-z0-9_-]+(\.[a-z0-9_-]+)*$/;
const LARGEST_DAILY_LIMIT = 1_000_000;
const ADDRESS_PROBLEM = 'Enter an address such as anna.lee@example.com: letters a to z, digits, dots, dashes and underscores before the @.';

function seed(ctx) {
  const domain = getDomains(ctx).find((d) => d.name === 'example.com');
  const make = (name, displayName, over = {}) => ({
    id: newId(),
    domainId: domain.id,
    address: `${name}@example.com`,
    displayName,
    status: 'active',
    quotaBytes: null,
    dailySendLimit: null,
    externalId: null,
    createdAt: daysAgo(30),
    deletedAt: null,
    aliases: [],
    members: [],
    usedBytes: 0,
    messageCount: 0,
    ...over,
  });
  const tenantUser = { userId: 'u_tenant', permission: 'manage' };
  const mai = { userId: 'u_mai', permission: 'send' };
  return [
    make('hello', 'Acme Corp', { aliases: ['info@example.com', 'sales@example.com'], members: [tenantUser, mai], quotaBytes: 50 * 1024 ** 3, usedBytes: 18_403_000_000, messageCount: 21_840 }),
    make('jobs', 'Jobs at Acme', { status: 'suspended', createdAt: daysAgo(80), usedBytes: 212_000_000, messageCount: 640 }),
    make('mai', 'Mai Tran', { members: [mai], createdAt: minutesAgo(90), usedBytes: 9_880_000_000, messageCount: 12_004 }),
    make('old-team', 'Old team', { status: 'deleted', deletedAt: daysAgo(4), createdAt: daysAgo(200), usedBytes: 48_000_000, messageCount: 310 }),
  ];
}

export const getMailboxes = (ctx) => ctx.tenantData('mailboxes', () => (ctx.tenantId === 't_acme' ? seed(ctx) : []));

const brief = ({ usedBytes: _used, messageCount: _count, aliases: _aliases, members: _members, ...mailbox }) => mailbox;

function whole(ctx, mailbox) {
  const people = ctx.state.accounts;
  const members = mailbox.members.flatMap(({ userId, permission }) => {
    const person = people.find((one) => one.id === userId);
    return person ? [{ userId, userName: person.userName, externalId: null, permission }] : [];
  });
  return { ...brief(mailbox), aliases: [...mailbox.aliases], members };
}

function find(ctx) {
  const mailbox = getMailboxes(ctx).find((one) => one.id === ctx.params.id);
  if (!mailbox) throw new HttpError(404, 'not_found', 'Mailbox not found.');
  return mailbox;
}

function findUsable(ctx) {
  const mailbox = find(ctx);
  if (mailbox.status === 'deleted') throw new HttpError(409, 'conflict', 'The mailbox is deleted. Restore it first.', { reason: 'mailbox_deleted' });
  return mailbox;
}

function readAddress(ctx, fail) {
  const address = String(ctx.body?.address ?? '').trim().toLowerCase();
  const [localPart, domainName, ...rest] = address.split('@');
  const isAddress = !!domainName && rest.length === 0 && localPart.length <= 64 && LOCAL_PART.test(localPart);
  const domain = getDomains(ctx).find((one) => one.name === domainName);
  if (!isAddress) fail('address', ADDRESS_PROBLEM);
  else if (!domain) fail('address', `Add the domain ${domainName} to this tenant first.`);
  return { address, domain };
}

function refuseTaken(ctx, address) {
  const owner = getMailboxes(ctx).find((one) => one.address === address || one.aliases.includes(address));
  if (!owner) return;
  const isReserved = owner.status === 'deleted';
  const detail = isReserved ? `${address} belongs to a deleted mailbox. Restore that mailbox, or wait until it is gone.` : `${address} already belongs to a mailbox.`;
  throw new HttpError(409, 'conflict', detail, { reason: isReserved ? 'address_reserved' : 'address_taken', id: owner.id });
}

const isPersonOf = (ctx, userId) => ctx.state.accounts.some((one) => one.id === userId && one.role !== 'admin' && one.tenantId === ctx.tenantId);

function checkLimits(ctx, { quotaBytes, dailySendLimit }, fail) {
  if (quotaBytes !== undefined && !isQuota(quotaBytes)) fail('quotaBytes', QUOTA_PROBLEM);
  else if (quotaBytes > DEFAULT_QUOTA_BYTES && ctx.session.role !== 'admin') fail('quotaBytes', `Only an administrator of the server can set more than ${DEFAULT_QUOTA_BYTES}.`);
  const isLimit = dailySendLimit === undefined || dailySendLimit === null || (Number.isInteger(dailySendLimit) && dailySendLimit >= 0 && dailySendLimit <= LARGEST_DAILY_LIMIT);
  if (!isLimit) fail('dailySendLimit', `Must be from 0 to ${LARGEST_DAILY_LIMIT}.`);
}

function checkPermission(permission, field, fail) {
  if (!PERMISSIONS.includes(permission)) fail(field, `Must be one of: ${PERMISSIONS.join(', ')}.`);
}

export function register(r) {
  const forTenant = { tenant: true };

  r.get(
    '/api/v1/mailboxes',
    (ctx) => {
      const { domainId, status } = ctx.query;
      validate((fail) => {
        if (status && !STATUSES.includes(status)) fail('status', `Must be one of: ${STATUSES.join(', ')}.`);
      });
      const found = getMailboxes(ctx)
        .filter((one) => (status ? one.status === status : one.status !== 'deleted'))
        .filter((one) => !domainId || one.domainId === domainId)
        .sort((a, b) => a.address.localeCompare(b.address));
      return paginate(found.map(brief), ctx.query, 50);
    },
    forTenant,
  );

  r.post(
    '/api/v1/mailboxes',
    (ctx) => {
      const body = ctx.body ?? {};
      const members = body.members ?? [];
      let address;
      let domain;
      validate((fail) => {
        ({ address, domain } = readAddress(ctx, fail));
        checkLimits(ctx, body, fail);
        members.forEach(({ userId, permission }, at) => {
          if (!isPersonOf(ctx, userId)) fail(`members[${at}].userId`, 'Unknown user of this tenant.');
          checkPermission(permission, `members[${at}].permission`, fail);
        });
      });
      refuseTaken(ctx, address);
      const mailbox = {
        id: newId(),
        domainId: domain.id,
        address,
        displayName: String(body.displayName ?? '').trim(),
        status: 'active',
        quotaBytes: body.quotaBytes ?? null,
        dailySendLimit: body.dailySendLimit ?? null,
        externalId: null,
        createdAt: iso(),
        deletedAt: null,
        aliases: [],
        members: members.map(({ userId, permission }) => ({ userId, permission })),
        usedBytes: 0,
        messageCount: 0,
      };
      getMailboxes(ctx).push(mailbox);
      return { status: 201, body: whole(ctx, mailbox), headers: { Location: `/api/v1/mailboxes/${mailbox.id}` } };
    },
    forTenant,
  );

  r.get('/api/v1/mailboxes/:id', (ctx) => whole(ctx, find(ctx)), forTenant);

  r.patch(
    '/api/v1/mailboxes/:id',
    (ctx) => {
      const mailbox = findUsable(ctx);
      const { displayName, status, quotaBytes, dailySendLimit } = ctx.body ?? {};
      validate((fail) => {
        if (status !== undefined && status !== 'active' && status !== 'suspended') fail('status', 'Must be "active" or "suspended".');
        checkLimits(ctx, { quotaBytes, dailySendLimit }, fail);
      });
      if (displayName !== undefined) mailbox.displayName = displayName ?? '';
      if (status !== undefined) mailbox.status = status;
      if (quotaBytes !== undefined) mailbox.quotaBytes = quotaBytes;
      if (dailySendLimit !== undefined) mailbox.dailySendLimit = dailySendLimit;
      return whole(ctx, mailbox);
    },
    forTenant,
  );

  r.delete(
    '/api/v1/mailboxes/:id',
    (ctx) => {
      const mailbox = find(ctx);
      if (mailbox.status !== 'deleted') Object.assign(mailbox, { status: 'deleted', deletedAt: iso() });
    },
    forTenant,
  );

  r.post(
    '/api/v1/mailboxes/:id/restore',
    (ctx) => {
      const mailbox = find(ctx);
      const isGone = mailbox.deletedAt && mailbox.deletedAt < daysFromNow(-30);
      if (isGone) throw new HttpError(409, 'conflict', 'A mailbox can be restored for 30 days after it was deleted. This one is being deleted for good.', { reason: 'mailbox_expired' });
      Object.assign(mailbox, { status: 'active', deletedAt: null });
      return whole(ctx, mailbox);
    },
    forTenant,
  );

  r.post(
    '/api/v1/mailboxes/:id/aliases',
    (ctx) => {
      const mailbox = findUsable(ctx);
      let address;
      validate((fail) => {
        ({ address } = readAddress(ctx, fail));
      });
      refuseTaken(ctx, address);
      mailbox.aliases.push(address);
      return whole(ctx, mailbox);
    },
    forTenant,
  );

  r.delete(
    '/api/v1/mailboxes/:id/aliases/:address',
    (ctx) => {
      const mailbox = findUsable(ctx);
      const alias = ctx.params.address.toLowerCase();
      if (!mailbox.aliases.includes(alias)) throw new HttpError(404, 'not_found', 'The mailbox has no such alias.');
      mailbox.aliases = mailbox.aliases.filter((one) => one !== alias);
    },
    forTenant,
  );

  r.put(
    '/api/v1/mailboxes/:id/members/:userId',
    (ctx) => {
      const mailbox = findUsable(ctx);
      const { userId } = ctx.params;
      const { permission } = ctx.body ?? {};
      validate((fail) => checkPermission(permission, 'permission', fail));
      if (!isPersonOf(ctx, userId)) throw new HttpError(404, 'not_found', 'User not found in this tenant or mailbox.');
      mailbox.members = [...mailbox.members.filter((one) => one.userId !== userId), { userId, permission }];
      return whole(ctx, mailbox).members.find((one) => one.userId === userId);
    },
    forTenant,
  );

  r.delete(
    '/api/v1/mailboxes/:id/members/:userId',
    (ctx) => {
      const mailbox = findUsable(ctx);
      if (!mailbox.members.some((one) => one.userId === ctx.params.userId)) throw new HttpError(404, 'not_found', 'User not found in this tenant or mailbox.');
      mailbox.members = mailbox.members.filter((one) => one.userId !== ctx.params.userId);
    },
    forTenant,
  );
}
