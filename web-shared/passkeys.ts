export interface PasskeyQuestion {
  challenge: string;
  siteId: string;
  credentials: string[];
}

export interface PasskeyAnswer {
  credential: string;
  clientData: string;
  authenticatorData: string;
  signature: string;
}

export interface NewPasskeyQuestion {
  token: string;
  challenge: string;
  siteId: string;
  userId: string;
  userName: string;
  algorithms: number[];
  knownCredentials: string[];
}

export interface NewPasskeyAnswer {
  token: string;
  clientData: string;
  attestation: string;
}

const TIME_TO_ANSWER_MS = 120_000;

export function toBase64Url(bytes: ArrayBuffer | Uint8Array): string {
  const text = Array.from(new Uint8Array(bytes), (byte) => String.fromCharCode(byte)).join('');
  return btoa(text).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
}

export function fromBase64Url(text: string): Uint8Array<ArrayBuffer> {
  const plain = atob(text.replace(/-/g, '+').replace(/_/g, '/'));
  const bytes = new Uint8Array(plain.length);
  for (let index = 0; index < plain.length; index += 1) bytes[index] = plain.charCodeAt(index);
  return bytes;
}

export function hasPasskeys(): boolean {
  return typeof window.PublicKeyCredential === 'function' && !!navigator.credentials;
}

export function isRefusedByPerson(error: unknown): boolean {
  return error instanceof DOMException && (error.name === 'NotAllowedError' || error.name === 'AbortError');
}

const known = (credentials: string[]): PublicKeyCredentialDescriptor[] =>
  credentials.map((id) => ({ type: 'public-key', id: fromBase64Url(id) }));

export async function answerWithPasskey(question: PasskeyQuestion): Promise<PasskeyAnswer> {
  const credential = (await navigator.credentials.get({
    publicKey: {
      challenge: fromBase64Url(question.challenge),
      rpId: question.siteId,
      allowCredentials: known(question.credentials),
      userVerification: 'required',
      timeout: TIME_TO_ANSWER_MS,
    },
  })) as PublicKeyCredential | null;
  if (!credential) throw new DOMException('No passkey was chosen.', 'NotAllowedError');
  const response = credential.response as AuthenticatorAssertionResponse;
  return {
    credential: toBase64Url(credential.rawId),
    clientData: toBase64Url(response.clientDataJSON),
    authenticatorData: toBase64Url(response.authenticatorData),
    signature: toBase64Url(response.signature),
  };
}

export async function makePasskey(question: NewPasskeyQuestion, siteName: string): Promise<NewPasskeyAnswer> {
  const credential = (await navigator.credentials.create({
    publicKey: {
      challenge: fromBase64Url(question.challenge),
      rp: { id: question.siteId, name: siteName },
      user: { id: fromBase64Url(question.userId), name: question.userName, displayName: question.userName },
      pubKeyCredParams: question.algorithms.map((alg) => ({ type: 'public-key', alg })),
      excludeCredentials: known(question.knownCredentials),
      authenticatorSelection: { residentKey: 'preferred', userVerification: 'required' },
      attestation: 'none',
      timeout: TIME_TO_ANSWER_MS,
    },
  })) as PublicKeyCredential | null;
  if (!credential) throw new DOMException('No passkey was made.', 'NotAllowedError');
  const response = credential.response as AuthenticatorAttestationResponse;
  return {
    token: question.token,
    clientData: toBase64Url(response.clientDataJSON),
    attestation: toBase64Url(response.attestationObject),
  };
}
