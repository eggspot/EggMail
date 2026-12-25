import { surroundings } from '../../../web-shared/surroundings';

const PHONE = '(max-width: 760px)';
const WIDEST_PHONE = 760;

export function isPhone(): boolean {
  if (surroundings().isEmbedded) return surroundings().width() <= WIDEST_PHONE;
  return window.matchMedia?.(PHONE).matches ?? false;
}
