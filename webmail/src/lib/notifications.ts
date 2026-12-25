import { personal } from '../api/mail';
import { fromBase64Url, toBase64Url } from '../../../web-shared/passkeys';

const WORKER = '/mail/notifications.js';
const PLACE = '/mail/';

export type NotificationState = 'unsupported' | 'refused' | 'off' | 'on';

const isSupported = () => 'serviceWorker' in navigator && 'PushManager' in window && 'Notification' in window;

async function subscriptionHere(): Promise<PushSubscription | null> {
  const worker = await navigator.serviceWorker.getRegistration(PLACE);
  return (await worker?.pushManager.getSubscription()) ?? null;
}

export async function notificationState(): Promise<NotificationState> {
  if (!isSupported()) return 'unsupported';
  if (Notification.permission === 'denied') return 'refused';
  return (await subscriptionHere()) ? 'on' : 'off';
}

const keyOf = (subscription: PushSubscription, name: PushEncryptionKeyName) =>
  toBase64Url(subscription.getKey(name) ?? new ArrayBuffer(0));

export async function turnOnNotifications(): Promise<NotificationState> {
  if ((await Notification.requestPermission()) !== 'granted') return notificationState();
  await navigator.serviceWorker.register(WORKER, { scope: PLACE });
  const worker = await navigator.serviceWorker.ready;
  const { publicKey } = await personal.pushKey();
  const subscription = await worker.pushManager.subscribe({
    userVisibleOnly: true,
    applicationServerKey: fromBase64Url(publicKey),
  });
  await personal.subscribe({
    endpoint: subscription.endpoint,
    p256dh: keyOf(subscription, 'p256dh'),
    auth: keyOf(subscription, 'auth'),
  });
  return 'on';
}

export async function turnOffNotifications(): Promise<NotificationState> {
  const subscription = isSupported() ? await subscriptionHere() : null;
  if (!subscription) return notificationState();
  await personal.unsubscribe(subscription.endpoint);
  await subscription.unsubscribe();
  return 'off';
}
