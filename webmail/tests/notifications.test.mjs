// @vitest-environment node
import { readFileSync } from 'node:fs';
import { describe, expect, it, vi } from 'vitest';

const code = readFileSync(new URL('../public/notifications.js', import.meta.url), 'utf8');

function worker({ pages = [] } = {}) {
  const listeners = {};
  const self = {
    addEventListener: (name, listener) => (listeners[name] = listener),
    skipWaiting: vi.fn(),
    clients: { matchAll: async () => pages, openWindow: vi.fn(async () => undefined), claim: async () => undefined },
    registration: { showNotification: vi.fn(async () => undefined) },
  };
  new Function('self', code)(self);
  const tell = async (name, event) => {
    let work;
    listeners[name]({ ...event, waitUntil: (promise) => (work = promise) });
    await work;
  };
  return { self, tell };
}

const page = (path, focused = false) => ({ url: `https://mail.example.com${path}`, focused, focus: vi.fn(async () => undefined), postMessage: vi.fn() });
const notice = { mailboxId: 'b1', threadId: 't1', from: 'Anna', subject: 'Hello', mailbox: 'lan@example.com' };

describe('notifications of the browser', () => {
  it('name the sender and lead to the conversation', async () => {
    const { self, tell } = worker();
    await tell('push', { data: { json: () => notice } });
    const [title, { body, tag, data }] = self.registration.showNotification.mock.calls[0];
    expect([title, body, tag, data.address]).toEqual(['Anna', 'Hello\nlan@example.com', 't1', '/mail/b1/inbox/t1']);
  });

  it('stay away while the person looks at the mail', async () => {
    const { self, tell } = worker({ pages: [page('/mail/b1/inbox', true)] });
    await tell('push', { data: { json: () => notice } });
    expect(self.registration.showNotification).not.toHaveBeenCalled();
  });

  it('say something even when the message cannot be read', async () => {
    const { self, tell } = worker();
    await tell('push', { data: { json: () => { throw new Error('not json'); } } });
    expect(self.registration.showNotification.mock.calls[0][0]).toBe('EggMail');
  });

  it('go to the page that is open already', async () => {
    const [mail, other] = [page('/mail/b1/inbox'), page('/domains')];
    const { self, tell } = worker({ pages: [other, mail] });
    const notification = { close: vi.fn(), data: { address: '/mail/b1/inbox/t1' } };
    await tell('notificationclick', { notification });
    expect(notification.close).toHaveBeenCalled();
    expect(mail.postMessage).toHaveBeenCalledWith({ open: '/mail/b1/inbox/t1' });
    expect(other.focus).not.toHaveBeenCalled();
    expect(self.clients.openWindow).not.toHaveBeenCalled();
  });
});
