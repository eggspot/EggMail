import { isComplete } from './people';

const RUNS_CODE = /^\s*(?:javascript|data|vbscript|blob):/i;

export function linkAddress(typed: string): string | null {
  const text = typed.trim();
  if (/^(?:https?:\/\/|mailto:|tel:)\S+$/i.test(text)) return text;
  if (isComplete(text)) return `mailto:${text}`;
  if (/^[^\s:/]+\.[^\s:/]{2,}(?:[:/?#]\S*)?$/.test(text)) return `https://${text}`;
  return null;
}

export function leaveTo(address: string): void {
  if (RUNS_CODE.test(address)) throw new Error('This address is not a page.');
  window.location.assign(address);
}
