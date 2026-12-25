import { afterEach, vi } from 'vitest';
import { clearPage } from 'eggmail-ui/testing';
import { setCsrfToken, setTenantId, setUnauthorizedHandler } from '../src/api/client';

if (typeof window !== 'undefined') {
  HTMLElement.prototype.showPopover ??= function showPopover(this: HTMLElement) {
    this.removeAttribute('popover');
  };
}

afterEach(() => {
  if (typeof document === 'undefined') return;
  clearPage();
  vi.unstubAllGlobals();
  setCsrfToken(null);
  setTenantId(null);
  setUnauthorizedHandler(null);
  try {
    window.sessionStorage.clear();
    window.localStorage.clear();
  } catch {
  }
  window.history.replaceState(null, '', '/');
  document.documentElement.removeAttribute('data-theme');
});
