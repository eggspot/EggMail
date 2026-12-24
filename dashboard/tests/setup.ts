import { afterEach, vi } from 'vitest';
import { clearPage } from 'eggmail-ui/testing';
import { setCsrfToken, setTenantId, setUnauthorizedHandler } from '../src/api/client';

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
  document.documentElement.removeAttribute('data-theme');
});
