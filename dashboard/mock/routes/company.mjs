import { randomBytes } from 'node:crypto';
import { EMAIL_RE, HttpError, daysAgo, hoursAgo, iso, newId, paginate, validate } from '../lib.mjs';
import { getDomains } from './domains.mjs';
import { getMailboxes } from './mailboxes.mjs';

const POLICY = {
  requiresSecondFactor: false,
  onlyCompanySignIn: false,
  shortestPassword: 10,
  allowsAppPasswords: true,
  createsMailboxes: true,
  forwarding: 'anywhere',
  dangerousFiles: 'hold',
  dangerousFileTypes: ['bat', 'cmd', 'exe', 'js', 'msi', 'scr', 'vbs'],
  peopleReleaseMail: true,
  marksExternalSenders: true,
  keepsMailDays: null,
  keepsDiscardedDays: 30,
  keepsAuditDays: 400,
};

const listed = (items) => ({ items, next_cursor: null });
const notFound = (what) => new HttpError(404, 'not_found', `${what} not found.`);
const generatePassword = () => randomBytes(15).toString('base64url');

const policyOf = (ctx) => ctx.tenantData('policy', () => ({ ...POLICY }));
const groupsOf = (ctx) =>
  ctx.tenantData('groups', () => {
    if (ctx.tenantId !== 't_acme') return [];
    const members = [
      { address: 'hello@example.com', isModerator: true },
      { address: 'mai@example.com', isModerator: false },
    ];
    const domainId = getDomains(ctx).find((domain) => domain.name === 'example.com').id;
    return [
      { id: newId(), domainId, address: 'team@example.com', name: 'Everybody', whoMayWrite: 'company', isModerated: false, externalId: null, createdAt: daysAgo(12), members },
    ];
  });
const rulesOf = (ctx) =>
  ctx.tenantData('mailRules', () => {
    if (ctx.tenantId !== 't_acme') return [];
    const rule = {
      matches: 'all',
      conditions: [{ look: 'is_external', value: true }],
      actions: [{ do: 'add_text', atTop: false, text: 'Acme Corp, 1 Example Street' }],
      stops: false,
    };
    return [{ id: newId(), name: 'Legal note', direction: 'outgoing', enabled: true, order: 0, rule, changedAt: daysAgo(3) }];
  });
const sendersOf = (ctx) =>
  ctx.tenantData('senders', () =>
    ctx.tenantId === 't_acme' ? [{ id: newId(), sender: 'casino.example', isTrusted: false, createdAt: daysAgo(6) }] : [],
  );
const heldOf = (ctx) =>
  ctx.tenantData('held', () => {
    if (ctx.tenantId !== 't_acme') return [];
    const make = (from, subject, reason, detail, hours) => ({
      id: newId(),
      receivedAt: hoursAgo(hours),
      from,
      to: 'mai@example.com',
      subject,
      size: 48_211,
      reason,
      detail,
      heldFor: 'mailbox',
    });
    return [
      make('billing@unknown.example', 'Your invoice', 'dangerous_file', 'invoice.exe', 3),
      make('news@shop.example', 'Weekly offers', 'company_rule', 'No offers', 20),
    ];
  });
const auditOf = (ctx) =>
  ctx.tenantData('audit', () => [
    entry(ctx, 'mail-rules.change', 'mail_rule', 'Legal note', { fields: ['name', 'enabled'] }, 1),
    entry(ctx, 'sign-in', 'session', null, { by: 'password' }, 2),
    entry(ctx, 'quarantine.release', 'received_message', 'Price list', { from: 'sales@shop.example', to: 'mai@example.com' }, 3),
    entry(ctx, 'sign-in.refused', 'session', null, { reason: 'wrong_password' }, 20),
    entry(ctx, 'compliance.read', 'mailbox', 'mai@example.com', {}, 26),
    entry(ctx, 'senders.add', 'setting', 'casino.example', { isTrusted: false }, 28),
    entry(ctx, 'people.add', 'person', 'mai', { role: 'member' }, 30),
  ]);
const holdsOf = (ctx) => ctx.tenantData('holds', () => []);
const addressesOf = (state) => (state.shared.sendingAddresses ??= []);

function entry(ctx, action, objectKind, object, detail = {}, hours = 0) {
  return {
    id: newId(),
    at: hoursAgo(hours),
    tenantId: ctx.tenantId,
    actorKind: 'person',
    actorId: ctx.session?.userId ?? null,
    actor: ctx.session?.user ?? 'tenant',
    address: '192.0.2.10',
    action,
    objectKind,
    objectId: null,
    object,
    detail,
  };
}

const note = (ctx, action, objectKind, object, detail) => auditOf(ctx).unshift(entry(ctx, action, objectKind, object, detail));

function removeFrom(items, id, what) {
  const index = items.findIndex((item) => item.id === id);
  if (index < 0) throw notFound(what);
  return items.splice(index, 1)[0];
}

function find(items, id, what) {
  const item = items.find((one) => one.id === id);
  if (!item) throw notFound(what);
  return item;
}

function person(ctx, account, password) {
  const mailboxes = getMailboxes(ctx).flatMap(({ id, address, members }) =>
    members.filter(({ userId }) => userId === account.id).map(({ permission }) => ({ id, address, permission })),
  );
  return {
    id: account.id,
    userName: account.userName,
    name: account.name ?? null,
    role: account.role,
    scopes: account.scopes ?? null,
    enabled: account.enabled,
    hasSecondFactor: (account.secondFactors ?? []).length > 0,
    externalId: null,
    createdAt: account.createdAt,
    mailboxes,
    mayChange: true,
    ...(password ? { password } : {}),
  };
}

const peopleOf = (ctx) => ctx.state.accounts.filter((account) => account.tenantId === ctx.tenantId);

function registerPeople(r) {
  r.get('/api/v1/people', (ctx) => listed(peopleOf(ctx).map((account) => person(ctx, account))));
  r.post('/api/v1/people', (ctx) => {
    const { name, userName, role = 'member', scopes = null, mailbox } = ctx.body ?? {};
    const signInName = String(userName ?? mailbox?.address ?? '').trim().toLowerCase();
    const address = String(mailbox?.address ?? '').toLowerCase();
    const domain = getDomains(ctx).find((one) => one.name === address.split('@')[1]);
    validate((fail) => {
      if (!signInName) fail('userName', 'A user name is required.');
      else if (ctx.state.accounts.some((account) => account.userName === signInName)) fail('userName', 'A user with this name already exists.');
      if (mailbox && !domain) fail('address', 'Add the domain to this tenant first.');
      if (!['tenant', 'member'].includes(role)) fail('role', 'Must be "tenant" or "member".');
    });
    const password = generatePassword();
    const account = { id: `u_${newId()}`, userName: signInName, name: name ?? null, password, role, scopes, tenantId: ctx.tenantId, enabled: true, createdAt: iso() };
    ctx.state.accounts.push(account);
    if (mailbox) {
      const members = [{ userId: account.id, permission: 'manage' }];
      const quotaBytes = mailbox.quotaBytes ?? null;
      getMailboxes(ctx).push({
        id: newId(), domainId: domain.id, address, displayName: name ?? '', status: 'active', quotaBytes, dailySendLimit: null,
        externalId: null, createdAt: iso(), deletedAt: null, aliases: [], members, usedBytes: 0, messageCount: 0,
      });
    }
    note(ctx, 'people.add', 'person', signInName, { role });
    return { status: 201, body: person(ctx, account, password) };
  });
  r.patch('/api/v1/people/:id', (ctx) => {
    const account = find(peopleOf(ctx), ctx.params.id, 'Person');
    for (const field of ['name', 'enabled', 'role', 'scopes']) if (field in (ctx.body ?? {})) account[field] = ctx.body[field];
    note(ctx, 'people.change', 'person', account.userName, { fields: Object.keys(ctx.body ?? {}) });
    return person(ctx, account);
  });
  r.delete('/api/v1/people/:id', (ctx) => {
    const account = find(peopleOf(ctx), ctx.params.id, 'Person');
    if (account.id === ctx.session.userId) throw new HttpError(409, 'conflict', 'You cannot remove your own account.', { reason: 'own_account' });
    ctx.state.accounts.splice(ctx.state.accounts.indexOf(account), 1);
    note(ctx, 'people.remove', 'person', account.userName);
    return undefined;
  });
  r.post('/api/v1/people/:id/reset-password', (ctx) => {
    const account = find(peopleOf(ctx), ctx.params.id, 'Person');
    account.password = ctx.body?.password || generatePassword();
    return person(ctx, account, ctx.body?.password ? undefined : account.password);
  });
  r.delete('/api/v1/people/:id/sessions', (ctx) => (find(peopleOf(ctx), ctx.params.id, 'Person'), undefined));
  r.delete('/api/v1/people/:id/second-factors', (ctx) => {
    find(peopleOf(ctx), ctx.params.id, 'Person').secondFactors = [];
    return undefined;
  });
}

function registerGroups(r) {
  const checked = (ctx, group) => {
    const { address, members = [], isModerated } = group;
    validate((fail) => {
      if (!getDomains(ctx).some((domain) => domain.name === String(address).split('@')[1])) fail('address', 'Use an address on a domain of the company, such as team@example.com.');
      members.forEach((member, index) => EMAIL_RE.test(member.address) || fail(`members[${index}].address`, 'Enter the address of a person or of another group.'));
      if (isModerated && !members.some((member) => member.isModerator)) fail('members', 'A moderated group needs a member who decides.');
    });
    return group;
  };
  r.get('/api/v1/groups', (ctx) => listed(groupsOf(ctx)));
  r.post('/api/v1/groups', (ctx) => {
    const blank = { id: newId(), domainId: '', name: ctx.body?.address, whoMayWrite: 'company', isModerated: false, externalId: null, createdAt: iso(), members: [] };
    const group = checked(ctx, { ...blank, ...ctx.body });
    groupsOf(ctx).push(group);
    note(ctx, 'groups.add', 'group', group.address);
    return { status: 201, body: group };
  });
  r.patch('/api/v1/groups/:id', (ctx) => {
    const group = find(groupsOf(ctx), ctx.params.id, 'Group');
    return Object.assign(group, checked(ctx, { ...group, ...ctx.body }));
  });
  r.delete('/api/v1/groups/:id', (ctx) => (removeFrom(groupsOf(ctx), ctx.params.id, 'Group'), undefined));
}

function registerProtection(r) {
  r.get('/api/v1/policy', policyOf);
  r.patch('/api/v1/policy', (ctx) => {
    const { shortestPassword } = ctx.body ?? {};
    validate((fail) => {
      if (shortestPassword !== undefined && (shortestPassword < 10 || shortestPassword > 128)) fail('shortestPassword', 'Must be from 10 to 128.');
    });
    note(ctx, 'policy.change', 'policy', null, { fields: Object.keys(ctx.body ?? {}) });
    return Object.assign(policyOf(ctx), ctx.body);
  });
  const ruleOf = (ctx, id) => {
    validate((fail) => {
      if (!String(ctx.body?.name ?? '').trim()) fail('name', 'Use 1 to 100 characters without control characters.');
      if (!ctx.body?.rule?.actions?.length) fail('rule', 'Name 1 to 10 things to do.');
    });
    return { ...ctx.body, id, changedAt: iso() };
  };
  r.get('/api/v1/mail-rules', (ctx) => listed([...rulesOf(ctx)].sort((a, b) => a.order - b.order)));
  r.post('/api/v1/mail-rules', (ctx) => {
    const rule = ruleOf(ctx, newId());
    rulesOf(ctx).push(rule);
    return { status: 201, body: rule };
  });
  r.put('/api/v1/mail-rules/:id', (ctx) => Object.assign(find(rulesOf(ctx), ctx.params.id, 'Rule'), ruleOf(ctx, ctx.params.id)));
  r.delete('/api/v1/mail-rules/:id', (ctx) => (removeFrom(rulesOf(ctx), ctx.params.id, 'Rule'), undefined));
  r.get('/api/v1/senders', (ctx) => listed(sendersOf(ctx)));
  r.post('/api/v1/senders', (ctx) => {
    const sender = String(ctx.body?.sender ?? '').trim().toLowerCase();
    validate((fail) => sender.includes('.') || fail('sender', 'Enter an address or a domain, such as shop.example.'));
    const added = { id: newId(), sender, isTrusted: ctx.body.isTrusted === true, createdAt: iso() };
    sendersOf(ctx).push(added);
    return { status: 201, body: added };
  });
  r.delete('/api/v1/senders/:id', (ctx) => (removeFrom(sendersOf(ctx), ctx.params.id, 'Sender'), undefined));
  r.get('/api/v1/quarantine', (ctx) => paginate(heldOf(ctx), ctx.query, 50));
  r.post('/api/v1/quarantine/:id/release', (ctx) => (removeFrom(heldOf(ctx), ctx.params.id, 'Message'), undefined));
  r.delete('/api/v1/quarantine/:id', (ctx) => (removeFrom(heldOf(ctx), ctx.params.id, 'Message'), undefined));
}

function registerSignIn(r) {
  const providerOf = (ctx) => ctx.tenantData('provider', () => ({ provider: null }));
  const answer = (ctx) => ({
    ...providerOf(ctx),
    callbackUrl: 'https://mail.example.com/api/v1/session/oidc/callback',
    loginProvider: `company-${ctx.tenantId}`,
    scimUrl: 'https://mail.example.com/scim/v2',
  });
  r.get('/api/v1/identity-provider', answer);
  r.put('/api/v1/identity-provider', (ctx) => {
    const { name, issuer, clientId, clientSecret, linksByAddress, enabled } = ctx.body ?? {};
    validate((fail) => {
      if (!name) fail('name', 'Use 1 to 60 characters, such as the name of the company.');
      if (!/^https:\/\//.test(issuer ?? '')) fail('issuer', 'Enter the https address of the service, without query or fragment.');
      if (!clientId) fail('clientId', 'Enter the client id the service gave this server.');
    });
    providerOf(ctx).provider = { name, issuer, clientId, hasClientSecret: !!clientSecret, linksByAddress, enabled, changedAt: iso() };
    return answer(ctx);
  });
  r.delete('/api/v1/identity-provider', (ctx) => {
    providerOf(ctx).provider = null;
    return undefined;
  });
}

function registerCompliance(r, state) {
  const matching = (ctx, entries) => {
    const has = (value, wanted) => !wanted || String(value ?? '').toLowerCase().includes(wanted.toLowerCase());
    const { action, actor, object } = ctx.query;
    return entries.filter((one) => has(one.action, action) && has(one.actor, actor) && has(one.object, object));
  };
  r.get('/api/v1/audit', (ctx) => paginate(matching(ctx, auditOf(ctx)), ctx.query, 50));
  r.get('/api/v1/admin/audit', (ctx) => {
    const all = [...state.tenantStores.values()].flatMap((store) => store.audit ?? []);
    return paginate(all.filter((one) => !ctx.query.tenantId || one.tenantId === ctx.query.tenantId), ctx.query, 50);
  });
  r.get('/api/v1/holds', (ctx) => listed(holdsOf(ctx)));
  r.post('/api/v1/holds', (ctx) => {
    const { name, mailboxIds = [] } = ctx.body ?? {};
    validate((fail) => name || fail('name', 'Use 1 to 200 characters without control characters.'));
    const hold = { id: newId(), name, mailboxIds, createdBy: ctx.session.user, createdAt: iso(), releasedAt: null };
    holdsOf(ctx).push(hold);
    return { status: 201, body: hold };
  });
  r.delete('/api/v1/holds/:id', (ctx) => {
    find(holdsOf(ctx), ctx.params.id, 'Hold').releasedAt = iso();
    return undefined;
  });
  r.get('/api/v1/compliance/messages', (ctx) => {
    const mailbox = getMailboxes(ctx)[0];
    if (!mailbox) return listed([]);
    const message = { mailboxId: mailbox.id, mailbox: mailbox.address, receivedAt: daysAgo(2), size: 9_120, attachmentCount: 0 };
    const found = [
      { ...message, id: 'm1', from: 'lan@example.net', subject: 'Contract', snippet: 'Here is the contract we spoke about.', wasDeleted: false },
      { ...message, id: 'm2', from: 'lan@example.net', subject: 'Old contract', snippet: 'Please forget the last one.', wasDeleted: true },
    ];
    return listed(found.filter(({ subject }) => subject.toLowerCase().includes(String(ctx.query.text ?? '').toLowerCase())));
  });
  r.get('/api/v1/domains/:id/dmarc-reports', (ctx) => {
    const domain = getDomains(ctx).find((one) => one.id === ctx.params.id);
    if (!domain) throw notFound('Domain');
    const sources = [
      { source: '192.0.2.25', messageCount: 1840, passed: 1840, refused: 0 },
      { source: '203.0.113.77', messageCount: 12, passed: 0, refused: 12 },
    ];
    const report = { id: 'r1', reporter: 'google.com', name: '1234567890', beginsAt: daysAgo(2), endsAt: daysAgo(1), receivedAt: hoursAgo(8) };
    return { reportAddress: `dmarc@${domain.name}`, messageCount: 1852, passed: 1840, refused: 12, sources, reports: [report] };
  });
  r.get('/api/v1/domains/:id/dmarc-reports/:reportId', (ctx) => {
    const name = getDomains(ctx).find((one) => one.id === ctx.params.id)?.name;
    return listed([
      { source: '192.0.2.25', messageCount: 1840, disposition: 'none', dkim: 'pass', spf: 'pass', headerFrom: name },
      { source: '203.0.113.77', messageCount: 12, disposition: 'reject', dkim: 'fail', spf: 'fail', headerFrom: name },
    ]);
  });
}

function registerSendingAddresses(r, state) {
  const saved = (ctx, before) => {
    const { name, address, hostName, enabled } = ctx.body ?? {};
    validate((fail) => {
      if (!name) fail('name', 'Use 1 to 100 characters without control characters.');
      if (!/^[0-9a-f.:]+$/i.test(address ?? '')) fail('address', 'Must be an IPv4 or IPv6 address of this server.');
      if (!String(hostName ?? '').includes('.')) fail('hostName', 'Must be the full name the address has in DNS, such as out2.example.com.');
    });
    return { ...before, name, address, hostName, enabled };
  };
  r.get('/api/v1/admin/sending-addresses', () => listed(addressesOf(state)));
  r.post('/api/v1/admin/sending-addresses', (ctx) => {
    const added = saved(ctx, { id: newId(), isOnThisServer: true, tenants: [], createdAt: iso() });
    addressesOf(state).push(added);
    return { status: 201, body: added };
  });
  r.put('/api/v1/admin/sending-addresses/:id', (ctx) => {
    const address = find(addressesOf(state), ctx.params.id, 'Sending address');
    return Object.assign(address, saved(ctx, address));
  });
  r.delete('/api/v1/admin/sending-addresses/:id', (ctx) => (removeFrom(addressesOf(state), ctx.params.id, 'Sending address'), undefined));
  r.put('/api/v1/admin/tenants/:id/sending-address', (ctx) => {
    const { sendingAddressId = null } = ctx.body ?? {};
    for (const address of addressesOf(state)) {
      address.tenants = address.tenants.filter((id) => id !== ctx.params.id);
      if (address.id === sendingAddressId) address.tenants.push(ctx.params.id);
    }
    return { sendingAddressId };
  });
}

function registerOwnAccount(r) {
  const own = (ctx) => ctx.state.accounts.find((account) => account.id === ctx.session.userId);
  const factorsOf = (ctx) => (own(ctx).secondFactors ??= []);
  const recoveryCodes = () => Array.from({ length: 10 }, () => randomBytes(5).toString('hex').replace(/(.{5})/, '$1-'));
  const checkPassword = (ctx) =>
    validate((fail) => ctx.body?.password === own(ctx).password || fail('password', 'The password is not correct.'));
  r.get('/api/v1/me/second-factors', (ctx) => ({ items: factorsOf(ctx), recoveryCodesLeft: factorsOf(ctx).length ? 10 : 0, hasPasskeys: true, needsPassword: true }));
  r.post('/api/v1/me/second-factors/authenticator-app/start', (ctx) => ({
    secret: 'JBSWY3DPEHPK3PXPJBSWY3DPEHPK3PXP',
    address: `otpauth://totp/EggMail:${ctx.session.user}?secret=JBSWY3DPEHPK3PXPJBSWY3DPEHPK3PXP&issuer=EggMail`,
  }));
  r.post('/api/v1/me/second-factors/authenticator-app', (ctx) => {
    validate((fail) => ctx.body?.code === '123456' || fail('code', 'The code is not correct. Check the clock of the phone.'));
    checkPassword(ctx);
    const factor = { id: newId(), kind: 'authenticator_app', name: ctx.body.name || 'Authenticator app', createdAt: iso(), lastUsedAt: null };
    const isFirst = factorsOf(ctx).length === 0;
    factorsOf(ctx).push(factor);
    return { status: 201, body: { factor, recoveryCodes: isFirst ? recoveryCodes() : null } };
  });
  r.delete('/api/v1/me/second-factors/:id', (ctx) => {
    checkPassword(ctx);
    removeFrom(factorsOf(ctx), ctx.params.id, 'Second step');
    return undefined;
  });
  r.post('/api/v1/me/recovery-codes', (ctx) => (checkPassword(ctx), { recoveryCodes: recoveryCodes() }));
  r.get('/api/v1/me/sessions', (ctx) => {
    const session = { address: '192.0.2.10', signedInBy: 'password', createdAt: hoursAgo(5), lastSeenAt: iso(), expiresAt: hoursAgo(-19) };
    const mac = 'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.0 Safari/605.1.15';
    const others = own(ctx).hasEndedOthers ? [] : [{ ...session, id: 's2', isThisOne: false, program: mac, lastSeenAt: daysAgo(1) }];
    return listed([{ ...session, id: 's1', isThisOne: true, program: ctx.headers['user-agent'] ?? null }, ...others]);
  });
  const endOthers = (ctx) => {
    own(ctx).hasEndedOthers = true;
    return undefined;
  };
  r.delete('/api/v1/me/sessions', endOthers);
  r.delete('/api/v1/me/sessions/:id', endOthers);
}

function forOneTenant(r) {
  const add = (method) => (path, handler) => r[method](path, handler, path.startsWith('/api/v1/admin/') ? {} : { tenant: true });
  return { get: add('get'), post: add('post'), put: add('put'), patch: add('patch'), delete: add('delete') };
}

export function register(r, state) {
  const company = forOneTenant(r);
  registerPeople(company);
  registerGroups(company);
  registerProtection(company);
  registerSignIn(company);
  registerCompliance(company, state);
  registerSendingAddresses(r, state);
  registerOwnAccount(r);
}
