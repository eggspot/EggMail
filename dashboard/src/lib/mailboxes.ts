import type { MailboxPermission } from '../api/types';

export const PERMISSIONS: { value: MailboxPermission; label: string }[] = [
  { value: 'manage', label: 'Read, write and change the signature' },
  { value: 'send', label: 'Read and write' },
  { value: 'read', label: 'Read only' },
];

const LOCAL_PART = /^[a-z0-9_-]+(?:\.[a-z0-9_-]+)*$/;
const LONGEST_LOCAL_PART = 64;
const LARGEST_DAILY_LIMIT = 1_000_000;

export function localPartProblem(name: string): string | undefined {
  if (!name) return 'Enter the part before the @.';
  if (name.length > LONGEST_LOCAL_PART) return `At most ${LONGEST_LOCAL_PART} characters.`;
  if (!LOCAL_PART.test(name.toLowerCase())) return 'Use letters a to z, digits, dots, dashes and underscores.';
  return undefined;
}

export function dailyLimitProblem(text: string): string | undefined {
  const typed = text.trim();
  if (!typed || (/^\d+$/.test(typed) && Number(typed) <= LARGEST_DAILY_LIMIT)) return undefined;
  return `Enter a whole number from 0 to ${LARGEST_DAILY_LIMIT}.`;
}
