import { describe, expect, it } from 'vitest';
import { niceBytes } from '../src/lib/format';
import { dailyLimitProblem, localPartProblem } from '../src/lib/mailboxes';
import { quotaText, readQuota } from '../src/lib/quota';
import { signInProblem, withoutSignInProblem } from '../src/lib/signInProblems';

const KIB = 1024;
const MIB = 1024 ** 2;
const GIB = 1024 ** 3;

describe('storage limits', () => {
  it('reads GiB with a dot or a comma, and an empty field as no limit', () => {
    expect(readQuota('50')).toEqual({ bytes: 50 * GIB });
    expect(readQuota(' 0.5 ')).toEqual({ bytes: GIB / 2 });
    expect(readQuota('0,5')).toEqual({ bytes: GIB / 2 });
    expect(readQuota('')).toEqual({ bytes: null });
  });

  it('refuses text, signs and sizes the server does not take', () => {
    for (const text of ['ten', '-1', '1e3', '1.2.3', '5 GiB']) expect(readQuota(text).problem, text).toMatch(/number of GiB/);
    for (const text of ['0', '0.0001', '1048577']) expect(readQuota(text).problem, text).toMatch(/0\.001 to 1048576/);
    expect(readQuota('0.001').bytes).toBeGreaterThanOrEqual(MIB);
    expect(readQuota('1048576').bytes).toBe(1024 ** 5);
  });

  it('writes a stored limit the way it is typed', () => {
    expect([quotaText(50 * GIB), quotaText(GIB / 2), quotaText(null), quotaText(undefined)]).toEqual(['50', '0.5', '', '']);
  });
});

describe('mailbox fields', () => {
  it('accepts the names the server accepts', () => {
    for (const name of ['anna', 'anna.lee', 'Anna_Lee-2', 'a'.repeat(64)]) expect(localPartProblem(name), name).toBeUndefined();
    for (const name of ['', '.anna', 'anna.', 'an..na', 'anna+x', 'anna lee', 'ánna', 'a'.repeat(65)]) expect(localPartProblem(name), name).toBeTruthy();
  });

  it('accepts whole daily limits up to a million', () => {
    for (const text of ['', '0', ' 500 ', '1000000']) expect(dailyLimitProblem(text), text).toBeUndefined();
    for (const text of ['-1', '1.5', '1000001', 'many']) expect(dailyLimitProblem(text), text).toBeTruthy();
  });
});

describe('sign-in problems', () => {
  it('has a sentence for each code, also for one it does not know', () => {
    expect(signInProblem({})).toBeUndefined();
    expect(signInProblem({ signInError: 'not_linked' })).toMatch(/linked to that account/);
    expect(signInProblem({ signInError: 'something_new' })).toBe(signInProblem({ signInError: 'refused' }));
  });

  it('leaves the rest of the address alone', () => {
    expect(withoutSignInProblem('/messages?status=bounced&signInError=expired')).toBe('/messages?status=bounced');
    expect(withoutSignInProblem('/?signInError=expired')).toBe('/');
    expect(withoutSignInProblem('/domains')).toBe('/domains');
  });
});

describe('scale of sizes', () => {
  it('rounds up to a size that is easy to read', () => {
    expect(niceBytes(0)).toBe(2);
    expect(niceBytes(3 * KIB)).toBe(4 * KIB);
    expect(niceBytes(9 * GIB)).toBe(10 * GIB);
    expect(niceBytes(700 * MIB)).toBe(800 * MIB);
    expect(niceBytes(1000 * MIB)).toBe(GIB);
  });

  it('is never below the value', () => {
    for (const value of [1, 1023, 1024, 1025, 55 * MIB, 1023 * GIB, 1024 ** 5]) expect(niceBytes(value), String(value)).toBeGreaterThanOrEqual(value);
  });
});
