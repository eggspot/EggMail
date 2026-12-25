import { beforeEach, describe, expect, it, vi } from 'vitest';
import { fireEvent, screen, waitFor, within } from '@testing-library/dom';
import { show } from 'eggmail-ui/testing';
import { App } from '../src/app';
import Account from '../src/pages/Account';
import { json, makeCapabilities, mockFetch, problem, renderWithApp } from './helpers';

const FACTORS = '/api/v1/me/second-factors';
const type = (label: string, value: string) => fireEvent.input(screen.getByLabelText(label), { target: { value } });
const click = (name: string) => fireEvent.click(screen.getByRole('button', { name }));

const me = { user: 'tenant', userId: 'u_tenant', role: 'tenant', tenantId: 't_acme', csrfToken: 'csrf-t' };
const phone = { id: 'f1', kind: 'authenticator_app', name: 'My phone', createdAt: '2026-10-01T09:00:00.000Z', lastUsedAt: null };
const none = { items: [], recoveryCodesLeft: 0, hasPasskeys: true, needsPassword: true };
const own = { id: 's1', isThisOne: true, address: '192.0.2.1', program: 'Mozilla/5.0 (Windows NT 10.0; Win64; x64) Firefox/140.0', signedInBy: 'password', createdAt: '2026-10-01T09:00:00.000Z', lastSeenAt: '2026-10-01T09:00:00.000Z', expiresAt: '2026-10-02T09:00:00.000Z' };
const other = { ...own, id: 's2', isThisOne: false, program: 'Mozilla/5.0 (iPhone; CPU iPhone OS 19_0 like Mac OS X) Version/26.0 Safari/605.1.15' };

describe('sign-in with a second step', () => {
  beforeEach(() => window.history.pushState({}, '', '/'));

  function start(finish: () => unknown) {
    let isIn = false;
    const m = mockFetch({
      'GET /api/v1/capabilities': makeCapabilities(),
      'GET /api/v1/me': () => (isIn ? me : problem(401, 'unauthorized')),
      'POST /api/v1/session': { secondStep: { kinds: ['authenticator_app'], passkey: null } },
      'POST /api/v1/session/second-step': () => {
        const answer = finish();
        isIn = answer === undefined;
        return answer;
      },
    });
    show(() => <App />);
    return m;
  }
  const password = async () => {
    fireEvent.input(await screen.findByLabelText('User'), { target: { value: 'tenant' } });
    type('Password', 'eggmail');
    click('Sign in');
    await screen.findByRole('heading', { name: 'Second step' });
  };

  it('asks for the code after the password, and lets a second try in', async () => {
    let isRight = false;
    const m = start(() => (isRight ? undefined : problem(401, 'unauthorized')));
    await password();
    type('Code from your authenticator app', '111 111');
    click('Sign in');
    expect((await screen.findByRole('alert')).textContent).toMatch(/not correct/);
    isRight = true;
    type('Code from your authenticator app', '123 456');
    click('Sign in');
    expect(await screen.findByRole('navigation', { name: 'Main' })).toBeTruthy();
    expect(m.callsTo('POST', '/api/v1/session/second-step')[1].body).toEqual({ code: '123456' });
  });

  it('takes a recovery code instead, and can start again', async () => {
    const m = start(() => undefined);
    await password();
    click('Start again');
    await password();
    click('Use a recovery code');
    type('Recovery code', ' abcde-12345 ');
    click('Sign in');
    expect(await screen.findByRole('navigation', { name: 'Main' })).toBeTruthy();
    expect(m.callsTo('POST', '/api/v1/session/second-step')[0].body).toEqual({ recoveryCode: 'abcde-12345' });
  });

  it('says when a company has no sign-in of its own', async () => {
    mockFetch({ 'GET /api/v1/capabilities': makeCapabilities(), 'GET /api/v1/me': () => problem(401, 'unauthorized'), 'GET /api/v1/session/company': () => problem(404, 'not_found') });
    show(() => <App />);
    fireEvent.input(await screen.findByLabelText('User'), { target: { value: 'anna@example.com' } });
    click('Use the sign-in of my company');
    expect(await screen.findByText('This company signs in with a password here.')).toBeTruthy();
  });

  it('opens only the account page until the second step a company asks for is set up', async () => {
    mockFetch({
      'GET /api/v1/capabilities': makeCapabilities(),
      'GET /api/v1/me': { ...me, mustSetUpSecondFactor: true },
      [`GET ${FACTORS}`]: none,
    });
    show(() => <App />);
    expect((await screen.findByRole('alert')).textContent).toMatch(/asks for a second step/);
    expect(screen.queryByRole('navigation', { name: 'Main' })).toBeNull();
    expect(await screen.findByRole('button', { name: 'Add an authenticator app' })).toBeTruthy();
  });
});

describe('Account page', () => {
  it('sets up an authenticator app and shows the recovery codes once', async () => {
    let items: unknown[] = [];
    const m = mockFetch({
      [`GET ${FACTORS}`]: () => ({ ...none, items, recoveryCodesLeft: items.length ? 10 : 0 }),
      'GET /api/v1/me/sessions': { items: [own] },
      [`POST ${FACTORS}/authenticator-app/start`]: { secret: 'JBSWY3DPEHPK3PXP', address: 'otpauth://totp/EggMail:tenant?secret=JBSWY3DPEHPK3PXP&issuer=EggMail' },
      [`POST ${FACTORS}/authenticator-app`]: () => {
        items = [phone];
        return json({ factor: phone, recoveryCodes: ['aaaaa-bbbbb', 'ccccc-ddddd'] }, 201);
      },
    });
    renderWithApp(() => <Account />);
    fireEvent.click(await screen.findByRole('button', { name: 'Add an authenticator app' }));
    expect(await screen.findByRole('img', { name: 'Code to scan with the authenticator app' })).toBeTruthy();
    expect(screen.getByText('JBSW Y3DP EHPK 3PXP')).toBeTruthy();
    type('Code the app shows', '123456');
    type('Your password', 'eggmail');
    click('Turn on');
    expect((await screen.findByTestId('recovery-codes')).textContent).toContain('aaaaa-bbbbb');
    click('I have saved them');
    await waitFor(() => expect(screen.queryByTestId('recovery-codes')).toBeNull());
    expect((await screen.findByRole('table', { name: 'Second steps' })).textContent).toContain('My phone');
    expect(m.callsTo('POST', `${FACTORS}/authenticator-app`)[0].body).toEqual({ secret: 'JBSWY3DPEHPK3PXP', code: '123456', password: 'eggmail' });
  });

  it('removes a second step only with the password', async () => {
    let isRight = false;
    const m = mockFetch({
      [`GET ${FACTORS}`]: { ...none, items: [phone], recoveryCodesLeft: 2 },
      'GET /api/v1/me/sessions': { items: [own] },
      [`DELETE ${FACTORS}/:id`]: () => (isRight ? undefined : problem(400, 'validation_failed', { errors: [{ field: 'password', message: 'The password is not correct.' }] })),
    });
    renderWithApp(() => <Account />);
    expect(await screen.findByText(/2 recovery codes are left/)).toBeTruthy();
    click('Remove My phone');
    const dialog = await screen.findByRole('dialog');
    const field = within(dialog).getByLabelText('Your password');
    fireEvent.input(field, { target: { value: 'wrong' } });
    fireEvent.click(within(dialog).getByRole('button', { name: 'Remove' }));
    expect(await within(dialog).findByText('The password is not correct.')).toBeTruthy();
    isRight = true;
    fireEvent.input(field, { target: { value: 'eggmail' } });
    fireEvent.click(within(dialog).getByRole('button', { name: 'Remove' }));
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
    expect(m.callsTo('DELETE', `${FACTORS}/f1`)[1].body).toEqual({ password: 'eggmail' });
  });

  it('shows where the person is signed in and ends the other sessions', async () => {
    let items = [own, other];
    mockFetch({
      [`GET ${FACTORS}`]: none,
      'GET /api/v1/me/sessions': () => ({ items }),
      'DELETE /api/v1/me/sessions': () => {
        items = [own];
        return undefined;
      },
    });
    renderWithApp(() => <Account />);
    const table = await screen.findByRole('table', { name: 'Your sessions' });
    expect(table.textContent).toContain('Firefox, Windows');
    expect(within(table).getByRole('button', { name: 'Sign out Safari, iPhone' })).toBeTruthy();
    click('Sign out everywhere else');
    await waitFor(() => expect(within(table).queryByText(/Safari, iPhone/)).toBeNull());
  });

  it('leaves out the password of somebody who has none', async () => {
    mockFetch({ [`GET ${FACTORS}`]: { ...none, needsPassword: false }, 'GET /api/v1/me/sessions': { items: [own] } });
    renderWithApp(() => <Account />, { me: { ...me, role: 'tenant', hasPassword: false } });
    await screen.findByRole('button', { name: 'Add an authenticator app' });
    expect(screen.queryByLabelText('Current password')).toBeNull();
  });

  it('adds a passkey made by the browser', async () => {
    const bytes = (...values: number[]) => new Uint8Array(values).buffer;
    const create = vi.fn(async () => ({ rawId: bytes(1), response: { clientDataJSON: bytes(1, 2), attestationObject: bytes(251, 255) } }));
    vi.stubGlobal('PublicKeyCredential', class {});
    Object.defineProperty(navigator, 'credentials', { configurable: true, value: { create } });
    const m = mockFetch({
      [`GET ${FACTORS}`]: { ...none, needsPassword: false },
      'GET /api/v1/me/sessions': { items: [own] },
      [`POST ${FACTORS}/passkey/start`]: { token: 'tk', challenge: 'AQID', siteId: 'mail.example.com', userId: 'BAU', userName: 'tenant', algorithms: [-8, -7], knownCredentials: [] },
      [`POST ${FACTORS}/passkey`]: () => json({ factor: { ...phone, kind: 'passkey' }, recoveryCodes: null }, 201),
    });
    renderWithApp(() => <Account />);
    fireEvent.click(await screen.findByRole('button', { name: 'Add a passkey' }));
    click('Go on');
    await waitFor(() => expect(m.callsTo('POST', `${FACTORS}/passkey`)).toHaveLength(1));
    expect(m.callsTo('POST', `${FACTORS}/passkey`)[0].body).toEqual({ token: 'tk', clientData: 'AQI', attestation: '-_8' });
    const [asked] = create.mock.calls[0] as unknown as [{ publicKey: PublicKeyCredentialCreationOptions }];
    expect(new Uint8Array(asked.publicKey.challenge as ArrayBuffer)).toEqual(new Uint8Array([1, 2, 3]));
    expect(asked.publicKey.authenticatorSelection?.userVerification).toBe('required');
    Reflect.deleteProperty(navigator, 'credentials');
  });
});
