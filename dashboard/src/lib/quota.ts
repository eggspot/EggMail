const GIB = 1024 ** 3;
const SMALLEST_QUOTA_BYTES = 1024 ** 2;
const LARGEST_QUOTA_BYTES = 1024 ** 5;
const NUMBER = /^\d+(?:[.,]\d+)?$/;

export type QuotaEntry = { bytes: number | null; problem?: undefined } | { bytes?: undefined; problem: string };

export function quotaText(bytes: number | null | undefined): string {
  return bytes === null || bytes === undefined ? '' : String(Number((bytes / GIB).toFixed(3)));
}

export function readQuota(text: string): QuotaEntry {
  const typed = text.trim();
  if (!typed) return { bytes: null };
  if (!NUMBER.test(typed)) return { problem: 'Enter a number of GiB, such as 50 or 0.5.' };
  const bytes = Math.round(Number(typed.replace(',', '.')) * GIB);
  if (bytes < SMALLEST_QUOTA_BYTES || bytes > LARGEST_QUOTA_BYTES) return { problem: 'Enter 0.001 to 1048576 GiB.' };
  return { bytes };
}
