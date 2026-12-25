import { randomBytes } from 'node:crypto';
import { invalid, newId, refuse } from '../http.mjs';

const REMEMBERED_SECONDS = 30 * 86_400;
const SHORTEST_PASSWORD = 10;

const cookie = (value, maxAge) =>
  `eggmail_session=${value}; Path=/; HttpOnly; SameSite=Strict${maxAge === undefined ? '' : `; Max-Age=${maxAge}`}`;

export function describeMe({ user, csrfToken }) {
  return {
    user: user.name,
    userId: user.id,
    role: user.role,
    tenantId: user.role === 'admin' ? null : 'gommoc',
    tenantName: user.role === 'admin' ? null : 'Gốm Mộc',
    csrfToken,
    authenticatedBy: 'session',
    scopes: [],
    mustChangePassword: user.mustChangePassword,
    mustSetUpSecondFactor: user.mustSetUpSecondFactor,
    hasPassword: true,
  };
}

export function addSessionRoutes(router, state) {
  const signIn = (user, isRemembered, isWaiting = false) => {
    const token = randomBytes(24).toString('base64url');
    const session = { user, csrfToken: newId(), isRemembered, isWaiting };
    state.sessions.set(token, session);
    return { session, header: { 'Set-Cookie': cookie(token, isRemembered ? REMEMBERED_SECONDS : undefined) } };
  };

  router.add(
    'POST',
    'session',
    ({ body }) => {
      const user = state.users.find((each) => each.name === body.user && each.password === body.password);
      if (!user) refuse(401, 'unauthorized', 'The user name or the password is wrong.');
      const needsMore = user.secondFactors.length > 0;
      const { session, header } = signIn(user, body.remember, needsMore);
      const answer = needsMore ? { secondStep: { kinds: ['authenticator_app'], passkey: null } } : describeMe(session);
      return { body: answer, headers: header };
    },
    { isPublic: true },
  );
  router.add(
    'POST',
    'session/second-step',
    ({ token, body }) => {
      const waiting = state.sessions.get(token);
      if (!waiting?.isWaiting || body.code !== '123456') refuse(401, 'unauthorized', 'The code is not correct.');
      state.sessions.delete(token);
      const { session, header } = signIn(waiting.user, waiting.isRemembered);
      return { body: describeMe(session), headers: header };
    },
    { isPublic: true },
  );
  router.add('GET', 'session/company', () => refuse(404, 'not_found', 'This company signs in with a password here.'), { isPublic: true });
  router.add(
    'DELETE',
    'session',
    ({ token }) => {
      state.sessions.delete(token);
      return { status: 204, headers: { 'Set-Cookie': cookie('', 0) } };
    },
    { isPublic: true },
  );
  router.add(
    'GET',
    'session/oidc',
    ({ query }) => {
      const { header } = signIn(state.users[0], query.remember === 'true');
      return { status: 302, headers: { ...header, Location: query.returnTo || '/mail/' } };
    },
    { isPublic: true },
  );
  router.add('GET', 'me', ({ session }) => describeMe(session));
  router.add('POST', 'me/password', ({ session, body }) => {
    if (body.currentPassword !== session.user.password) invalid('currentPassword', 'The current password is wrong.');
    if (body.newPassword.length < SHORTEST_PASSWORD) invalid('newPassword', 'The new password needs at least 10 characters.');
    Object.assign(session.user, { password: body.newPassword, mustChangePassword: false });
  });
  router.add(
    'GET',
    'capabilities',
    ({ origin }) => ({
      version: '0.1.0',
      limits: { maxMessageBytes: 25 * 1024 * 1024, maxRecipients: 100 },
      externalSignIn: { provider: 'oidc', displayName: 'Example ID' },
      mailImport: { sources: ['imap', 'microsoft', 'file'], partBytes: 1024 * 1024 },
      aiAccess: { url: `${origin}/mcp`, allowsRegistration: true },
      linkedServers: true,
    }),
    { isPublic: true },
  );
}
