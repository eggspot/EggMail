import { ApiError } from '../api/mail';
import type { Texts } from '../i18n';

export function problemText(error: unknown, texts: Texts): string {
  if (!(error instanceof ApiError)) return texts.unknownProblem;
  const explained = error.reason ? texts.reasons[error.reason] : undefined;
  if (explained) return explained;
  if (error.status === 429 && error.retryAfter) return texts.rateLimitedFor(Math.ceil(error.retryAfter / 60));
  return error.fieldErrors[0]?.message || texts.problems[error.code] || error.detail || texts.unknownProblem;
}

export function hasReason(error: unknown, reason: string): boolean {
  return error instanceof ApiError && error.reason === reason;
}

export function hasStatus(error: unknown, status: number): boolean {
  return error instanceof ApiError && error.status === status;
}
