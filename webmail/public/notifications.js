const HOME = '/mail/';

function readNotice(event) {
  try {
    return event.data?.json() ?? {};
  } catch {
    return {};
  }
}

const pages = () => self.clients.matchAll({ type: 'window', includeUncontrolled: true });

async function announce(event) {
  const { mailboxId, threadId, from, subject, mailbox } = readNotice(event);
  const isReading = (await pages()).some((page) => page.focused && new URL(page.url).pathname.startsWith(HOME));
  if (isReading) return;
  const address = mailboxId && threadId ? `${HOME}${mailboxId}/inbox/${threadId}` : HOME;
  await self.registration.showNotification(from || 'EggMail', {
    body: [subject, mailbox].filter(Boolean).join('\n'),
    tag: threadId || 'mail',
    icon: `${HOME}icon-192.png`,
    data: { address },
  });
}

async function open(address) {
  const [page] = (await pages()).filter(({ url }) => new URL(url).pathname.startsWith(HOME));
  if (!page) return self.clients.openWindow(address);
  await page.focus();
  page.postMessage({ open: address });
}

self.addEventListener('install', () => self.skipWaiting());
self.addEventListener('activate', (event) => event.waitUntil(self.clients.claim()));
self.addEventListener('push', (event) => event.waitUntil(announce(event)));
self.addEventListener('notificationclick', (event) => {
  event.notification.close();
  event.waitUntil(open(event.notification.data.address));
});
