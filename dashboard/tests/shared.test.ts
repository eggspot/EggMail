// @vitest-environment node
import { describe, expect, it } from 'vitest';
import { fromBase64Url, toBase64Url } from '../../web-shared/passkeys';
import { programName } from '../../web-shared/programs';
import { qrCode, qrCodePath } from '../../web-shared/qrCode';

async function digest(text: string): Promise<string> {
  const hash = await crypto.subtle.digest('SHA-256', new TextEncoder().encode(JSON.stringify(qrCode(text))));
  return Array.from(new Uint8Array(hash), (byte) => byte.toString(16).padStart(2, '0')).join('');
}

describe('QR codes', () => {
  it('stay as they were when readers read them', async () => {
    expect(await digest('EggMail')).toBe('908022312e4d65a398c7bc00abcaec02ac19921afd522a1582a04626139c4ed9');
    const secret = 'otpauth://totp/EggMail:anna@example.com?secret=JBSWY3DPEHPK3PXPJBSWY3DPEHPK3PXP&issuer=EggMail';
    expect(await digest(secret)).toBe('8285c527991855cfff60ccf695127a0251aaae35df33c2a028186027c6fb0df1');
    expect(await digest('x'.repeat(200))).toBe('0d9a29f6074d8ea0c8e9c5745e8cd09f414118a5d22e4ec914f7dc0e8ad7d568');
  });

  it('have a quiet border, and are left out when the text is too long', () => {
    expect(qrCodePath('EggMail')?.size).toBe(29);
    expect(qrCodePath('x'.repeat(1000))).toBeNull();
  });
});

describe('names of programs', () => {
  it('are browser and system', () => {
    expect(programName('Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/150.0.0.0 Safari/537.36 Edg/150.0')).toBe('Edge, Windows');
    expect(programName('Mozilla/5.0 (Linux; Android 16) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/150.0.0.0 Mobile Safari/537.36')).toBe('Chrome, Android');
    expect(programName('curl/8.0')).toBe('curl/8.0');
    expect(programName(null)).toBeNull();
  });
});

describe('bytes in passkey questions', () => {
  it('survive the way there and back', () => {
    const bytes = Uint8Array.from({ length: 256 }, (_, index) => index);
    expect(toBase64Url(bytes)).not.toMatch(/[+/=]/);
    expect(fromBase64Url(toBase64Url(bytes))).toEqual(bytes);
  });
});
