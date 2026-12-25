import { configure } from '@testing-library/dom';
import { afterEach, vi } from 'vitest';
import { clearPage } from 'eggmail-ui/testing';
import { setCsrfToken, setUnauthorizedHandler } from '../src/api/mail';

configure({ asyncUtilTimeout: 20_000 });

if (typeof window !== 'undefined') {
  const dialog = HTMLDialogElement.prototype;
  dialog.showModal ??= function showModal(this: HTMLDialogElement) {
    this.open = true;
  };
  dialog.close ??= function close(this: HTMLDialogElement) {
    this.open = false;
  };
  HTMLElement.prototype.showPopover ??= function showPopover(this: HTMLElement) {
    this.removeAttribute('popover');
  };
  Element.prototype.scrollIntoView ??= () => undefined;
  URL.createObjectURL ??= () => `blob:${crypto.randomUUID()}`;
  URL.revokeObjectURL ??= () => undefined;
}

afterEach(() => {
  if (typeof window === 'undefined') return;
  clearPage();
  vi.unstubAllGlobals();
  vi.useRealTimers();
  setCsrfToken(null);
  setUnauthorizedHandler(null);
  window.localStorage.clear();
  window.history.replaceState(null, '', '/mail/');
  document.documentElement.removeAttribute('data-theme');
});
