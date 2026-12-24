const PHONE = '(max-width: 760px)';

export function isPhone(): boolean {
  return window.matchMedia?.(PHONE).matches ?? false;
}
