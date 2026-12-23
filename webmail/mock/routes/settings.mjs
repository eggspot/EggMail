import { listing, missing, newId, refuse, refuseFor } from '../http.mjs';

const SECRET_ALPHABET = 'abcdefghjkmnpqrstuvwxyz23456789';
const COPY_STEP_MS = 700;
const COPIED_EACH_STEP = 137;
const LINK_CODE = 'BCDF-GHJK';

const nowText = () => new Date().toISOString();
const letters = (count) =>
  Array.from({ length: count }, () => SECRET_ALPHABET[Math.floor(Math.random() * SECRET_ALPHABET.length)]).join('');

export function addMailAppRoutes(router, state) {
  router.add('GET', 'mail/app-passwords', () => listing(state.appPasswords));
  router.add('POST', 'mail/app-passwords', ({ body }) => {
    const entry = { id: newId(), name: body.name, createdAt: nowText(), lastUsedAt: null };
    state.appPasswords.unshift(entry);
    const password = [1, 2, 3, 4].map(() => letters(4)).join('-');
    return { status: 201, body: { ...entry, password } };
  });
  router.add('DELETE', 'mail/app-passwords/{passwordId}', ({ params }) => {
    state.appPasswords = state.appPasswords.filter(({ id }) => id !== params.passwordId);
  });
  const settings = ({ mailbox }) => ({
    address: mailbox.address,
    userName: mailbox.address,
    imap: { host: 'mail.gommoc.example', port: 993, security: 'tls' },
    smtp: { host: 'mail.gommoc.example', port: 465, security: 'tls' },
  });
  router.add('GET', 'mail/mailboxes/{id}/client-settings', settings, { permission: 'read' });
  const profile = () => ({
    file: Buffer.from('<?xml version="1.0"?><plist version="1.0"><dict/></plist>'),
    fileName: 'mail.mobileconfig',
    type: 'application/x-apple-aspen-config',
  });
  router.add('GET', 'mail/mailboxes/{id}/apple-profile', profile, { permission: 'read' });
}

function importFolder(name, role, total) {
  return { name, role, folder: role ? null : name, total, copied: 0, skipped: 0, isDone: false };
}

function newImport(source, name, folders) {
  return {
    id: newId(),
    source,
    name,
    state: 'running',
    problem: null,
    nextTryAt: null,
    folders,
    totalMessages: source === 'file' ? null : folders.reduce((sum, folder) => sum + folder.total, 0),
    copiedMessages: 0,
    skippedMessages: 0,
    notCopied: { leftOut: 0, tooLarge: 0, unreadable: 0 },
    createdAt: nowText(),
    finishedAt: null,
    upload: null,
  };
}

const accountFolders = () => [
  importFolder('INBOX', 'inbox', 1460),
  importFolder('Sent', 'sent', 610),
  importFolder('Khách hàng', null, 220),
];

export function addImportRoutes(router, state) {
  const at = (method, path, answer, options = {}) =>
    router.add(method, `mail/mailboxes/{id}/imports${path}`, answer, { permission: 'send', ...options });
  const importOf = (mailbox, id) => mailbox.imports.find((each) => each.id === id) ?? missing('import');

  const copy = (mailbox, job) => {
    if (job.state !== 'running') return;
    const folder = job.folders.find((each) => !each.isDone);
    if (!folder) {
      Object.assign(job, { state: 'completed', finishedAt: nowText() });
      return mailbox.announce();
    }
    const step = Math.min(COPIED_EACH_STEP, folder.total - folder.copied);
    folder.copied += step;
    folder.isDone = folder.copied === folder.total;
    job.copiedMessages += step;
    mailbox.next();
    mailbox.announce();
    state.later(COPY_STEP_MS, () => copy(mailbox, job));
  };
  const start = (mailbox, job) => {
    mailbox.imports.unshift(job);
    if (job.source !== 'file') state.later(COPY_STEP_MS, () => copy(mailbox, job));
    return job;
  };

  at('GET', '', ({ mailbox }) => listing(mailbox.imports), { permission: 'read' });
  at('GET', '/{importId}', ({ mailbox, params }) => importOf(mailbox, params.importId), { permission: 'read' });
  at('POST', '', ({ mailbox, body }) => {
    if (body.source === 'file') return { status: 201, body: start(mailbox, newImport('file', body.name ?? 'Files', [])) };
    if (body.password === 'wrong') refuseFor('sign_in_refused');
    if (body.host.startsWith('nowhere')) refuseFor('unreachable');
    return { status: 201, body: start(mailbox, newImport('imap', body.userName, accountFolders())) };
  });
  at('POST', '/microsoft', ({ mailbox, body }) => {
    const job = start(mailbox, newImport('microsoft', 'lan@outlook.example', accountFolders()));
    const returnTo = body.returnTo ?? '/mail/';
    return { authorizationUrl: `${returnTo}${returnTo.includes('?') ? '&' : '?'}import=${job.id}` };
  });
  const changeState = (path, allowed, change) =>
    at('POST', `/{importId}/${path}`, ({ mailbox, params }) => {
      const job = importOf(mailbox, params.importId);
      if (!allowed.includes(job.state)) refuseFor('import_state');
      Object.assign(job, change());
      if (job.state === 'running' && job.source !== 'file') state.later(COPY_STEP_MS, () => copy(mailbox, job));
      mailbox.announce();
      return job;
    });
  changeState('pause', ['running', 'pending'], () => ({ state: 'paused' }));
  changeState('resume', ['paused'], () => ({ state: 'running' }));
  changeState('cancel', ['running', 'pending', 'paused'], () => ({ state: 'cancelled', finishedAt: nowText() }));
  changeState('finish', ['running'], () => ({ state: 'completed', finishedAt: nowText(), upload: null }));
  at('POST', '/{importId}/run-again', ({ mailbox, params, body }) => {
    const job = importOf(mailbox, params.importId);
    if (body.password === 'wrong') refuseFor('sign_in_refused');
    const folders = [importFolder('INBOX', 'inbox', 12)];
    Object.assign(job, newImport(job.source, job.name, folders), { id: job.id, createdAt: job.createdAt });
    state.later(COPY_STEP_MS, () => copy(mailbox, job));
    return job;
  });
  at(
    'PUT',
    '/{importId}/content',
    ({ mailbox, params, query, raw }) => {
      const job = importOf(mailbox, params.importId);
      if (job.state !== 'running') refuseFor('import_changed');
      const [size, offset] = [Number(query.size), Number(query.offset)];
      const isSameFile = job.upload?.file === query.file && job.upload.size === size;
      const expected = isSameFile ? job.upload.nextOffset : 0;
      if (offset !== 0 && offset !== expected) refuse(409, 'conflict', 'wrong_offset', { reason: 'wrong_offset', nextOffset: expected });
      if (offset === 0 && !/^(From |[\w-]+:)/.test(raw.toString('latin1', 0, 200))) refuseFor('no_mail_in_file');
      const count = raw.toString('latin1').match(/^From /gm)?.length ?? Number(offset === 0);
      const name = query.folder || query.file.replace(/\.(mbox|eml)$/i, '');
      let folder = job.folders.find((each) => each.name === name);
      if (!folder) job.folders.push((folder = { ...importFolder(name, null, null), total: null }));
      folder.copied += count;
      folder.isDone = offset + raw.length === size;
      job.copiedMessages += count;
      job.upload = { file: query.file, size, nextOffset: offset + raw.length };
      return job;
    },
    { isRaw: true },
  );
}

const describeAgent = ({ key: _, ...agent }) => agent;

export function addAgentRoutes(router, state) {
  const agentOf = (id) => state.agents.find((agent) => agent.id === id) ?? missing('connection');
  const addAgent = (grant, client, key) => {
    const agent = { id: newId(), ...grant, sentToday: 0, client, createdAt: nowText(), lastUsedAt: null, ...(key && { key }) };
    state.agents.unshift(agent);
    return agent;
  };
  router.add('GET', 'mail/agents', () => listing(state.agents.map(describeAgent)));
  router.add('POST', 'mail/agents', ({ body }) => ({ status: 201, body: addAgent(body, null, `egmk_${letters(43)}`) }));
  router.add('PATCH', 'mail/agents/{agentId}', ({ params, body }) => describeAgent(Object.assign(agentOf(params.agentId), body)));
  router.add('DELETE', 'mail/agents/{agentId}', ({ params }) => {
    const gone = agentOf(params.agentId);
    state.agents = state.agents.filter((agent) => agent !== gone);
  });
  router.add('GET', 'mail/agent-activity', ({ query }) => {
    const wanted = state.activity.filter(({ agentId }) => !query.agentId || agentId === query.agentId);
    return listing(wanted.slice(0, Number(query.limit) || 50));
  });

  const client = { id: 'mock-client', name: 'Mộc Assistant', host: 'assistant.example', isVerified: true };
  const returnsTo = 'https://assistant.example/callback';
  router.add('GET', 'mail/agent-consent', ({ session, query }) => {
    if (query.client_id === 'unknown') refuse(400, 'validation_failed', 'unknown_client', { reason: 'unknown_client' });
    const isVerified = query.client_id !== 'unverified';
    const mailboxes = state.mailboxesOf(session.user).map(({ id, address, displayName, permission }) => ({
      id,
      address,
      displayName,
      permission,
    }));
    return { client: { ...client, isVerified, host: isVerified ? client.host : null }, returnsTo, mailboxes };
  });
  router.add('POST', 'mail/agent-consent', ({ body }) => {
    if (body.decision === 'allow') addAgent(body.grant, client);
    return { redirectTo: `${returnsTo}?${body.decision === 'allow' ? 'code=mock' : 'error=access_denied'}` };
  });
}

export function addLinkedServerRoutes(router, state) {
  const request = (code) => {
    if (code.toUpperCase().replace(/(\w{4})-?(\w{4})/, '$1-$2') !== LINK_CODE) missing('request');
    const [createdAt, expiresAt] = [new Date(), new Date(Date.now() + 9 * 60_000)].map((time) => time.toISOString());
    return {
      code: LINK_CODE,
      name: 'home-server',
      askedFrom: '203.0.113.24',
      createdAt,
      expiresAt,
      sharedDomain: 'agents.example',
      ownDomains: ['gommoc.example'],
    };
  };
  router.add('GET', 'mail/link-requests/{code}', ({ params }) => request(params.code));
  router.add('DELETE', 'mail/link-requests/{code}', () => undefined);
  router.add('GET', 'mail/linked-servers', () => listing(state.linkedServers));
  router.add('POST', 'mail/linked-servers', ({ body }) => {
    const { name, sharedDomain } = request(body.code);
    const domain = body.address.split('@')[1];
    if (body.address.startsWith('support@')) refuseFor('address_taken');
    const server = {
      id: newId(),
      name,
      domain,
      isShared: domain === sharedDomain,
      addresses: [body.address],
      waitingMessages: 0,
      waitingBytes: 0,
      sentToday: 0,
      createdAt: nowText(),
      lastConnectedAt: nowText(),
    };
    state.linkedServers.unshift(server);
    return { status: 201, body: server };
  });
  router.add('DELETE', 'mail/linked-servers/{serverId}', ({ params }) => {
    state.linkedServers = state.linkedServers.filter(({ id }) => id !== params.serverId);
  });
}
