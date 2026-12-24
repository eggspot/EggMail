import { http, request } from './client';
import type { NewPasskeyAnswer, NewPasskeyQuestion, PasskeyAnswer, PasskeyQuestion } from './passkeys';

export type SecondFactorKind = 'authenticator_app' | 'passkey';

export interface SecondStep {
  kinds: SecondFactorKind[];
  passkey: PasskeyQuestion | null;
}

export type SecondStepAnswer = { code: string } | { recoveryCode: string } | { passkey: PasskeyAnswer };

export interface SecondFactor {
  id: string;
  kind: SecondFactorKind;
  name: string;
  createdAt: string;
  lastUsedAt: string | null;
}

export interface SecondFactors {
  items: SecondFactor[];
  recoveryCodesLeft: number;
  hasPasskeys: boolean;
  needsPassword: boolean;
}

export interface AddedSecondFactor {
  factor: SecondFactor;
  recoveryCodes: string[] | null;
}

export interface OwnSession {
  id: string;
  isThisOne: boolean;
  address: string | null;
  program: string | null;
  signedInBy: string;
  createdAt: string;
  lastSeenAt: string;
  expiresAt: string;
}

const enc = encodeURIComponent;
const FACTORS = '/api/v1/me/second-factors';
const quietly = { skipUnauthorizedHandler: true };

export const account = {
  async signIn(user: string, password: string, remember = false): Promise<SecondStep | null> {
    const body = remember ? { user, password, remember } : { user, password };
    const answer = await http.post<{ secondStep?: SecondStep } | undefined>('/api/v1/session', body, quietly);
    return answer?.secondStep ?? null;
  },
  finishSignIn: (answer: SecondStepAnswer) => http.post<void>('/api/v1/session/second-step', answer, quietly),
  startPasskeySignIn: () => http.post<PasskeyQuestion>('/api/v1/session/passkey/start', undefined, quietly),
  signInWithPasskey: (passkey: PasskeyAnswer, remember = false) =>
    http.post<void>('/api/v1/session/passkey', { passkey, remember }, quietly),
  companySignIn: (address: string) => http.get<{ name: string }>('/api/v1/session/company', { address }),
  companySignInAddress: (address: string, returnTo: string) =>
    `/api/v1/session/oidc?address=${enc(address)}&returnTo=${enc(returnTo)}`,

  secondFactors: () => http.get<SecondFactors>(FACTORS),
  startAuthenticatorApp: () => http.post<{ secret: string; address: string }>(`${FACTORS}/authenticator-app/start`),
  addAuthenticatorApp: (body: { secret: string; code: string; name?: string; password?: string }) =>
    http.post<AddedSecondFactor>(`${FACTORS}/authenticator-app`, body),
  startPasskey: () => http.post<NewPasskeyQuestion>(`${FACTORS}/passkey/start`),
  addPasskey: (body: NewPasskeyAnswer & { name?: string; password?: string }) =>
    http.post<AddedSecondFactor>(`${FACTORS}/passkey`, body),
  removeSecondFactor: (id: string, password?: string) =>
    request<void>('DELETE', `${FACTORS}/${enc(id)}`, password ? { body: { password } } : {}),
  renewRecoveryCodes: (password?: string) =>
    http.post<{ recoveryCodes: string[] }>('/api/v1/me/recovery-codes', password ? { password } : {}),

  sessions: () => http.get<{ items: OwnSession[] }>('/api/v1/me/sessions'),
  endSession: (id: string) => http.del<void>(`/api/v1/me/sessions/${enc(id)}`),
  endOtherSessions: () => http.del<void>('/api/v1/me/sessions'),
};
