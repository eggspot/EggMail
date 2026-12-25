import { derived, effect, every, listenTo, loaded, onEnd, onShown, useLocation } from 'eggmail-ui';
import type { Live } from 'eggmail-ui';
import { surroundings } from '../../../web-shared/surroundings';
import type { Mailbox } from '../api/types';
import { ComposerHost, loadComposer } from '../components/ComposerHost';
import { onDemand } from '../components/onDemand';
import { canWrite } from '../components/Rail';
import { lookAtTheClock } from '../lib/clock';
import { observed } from '../lib/observable';
import { CHOOSE_PATH, mailPath } from '../lib/places';
import type { Place } from '../lib/places';
import { hasUnsentWork, useApp } from '../state/app';
import type { App } from '../state/app';
import { LiveUpdates } from '../state/liveUpdates';
import { remindOfEvents } from '../state/reminders';
import { MailboxChooser } from './account/MailboxChooser';
import { NoMailbox, Unreachable } from './account/Notices';
import { Desk, loadSettings } from './Desk';
import { Splash } from './Splash';

const MINUTE_MS = 60_000;
const AHEAD_MS = 3_000;

const ConnectAi = onDemand(() => import('./connect/ConnectAi'), () => <Splash />);
const ConnectServer = onDemand(() => import('./connect/ConnectServer'), () => <Splash />);

function loadAhead(isReady: Live<boolean>): void {
  effect(() => {
    if (!isReady()) return;
    const timer = setTimeout(() => void Promise.allSettled([loadComposer(), loadSettings()]), AHEAD_MS);
    onEnd(() => clearTimeout(timer));
  });
}

function warnBeforeLeaving(app: App): void {
  listenTo(window, 'beforeunload', (event) => {
    if (hasUnsentWork(app)) event.preventDefault();
  });
}

function followUpdates({ store, session }: App, isReady: Live<boolean>): void {
  const isSignedIn = observed(session, (state) => state.status === 'signed_in');
  let wasStopped = false;
  effect(() => {
    if (!isReady() || !isSignedIn()) return;
    const updates = new LiveUpdates(store);
    updates.start();
    if (wasStopped) store.onReachable();
    onEnd(() => {
      wasStopped = true;
      updates.stop();
    });
  });
}

function followNotifications(): void {
  const { route } = useLocation();
  if (surroundings().isEmbedded || !('serviceWorker' in navigator)) return;
  listenTo(navigator.serviceWorker, 'message', (event) => {
    const { open } = (event as MessageEvent<{ open?: unknown }>).data;
    if (typeof open === 'string' && open.startsWith('/mail/')) route(open);
  });
}

export function Signed({ place }: { place: Live<Place> }) {
  const app = useApp();
  const { store, shortcuts } = app;
  const start = loaded(() => store.start().then(() => true));
  void app.personal.load().catch(() => undefined);
  followNotifications();
  const wasStarted = store.mailboxes.length > 0;
  const isReady = derived(() => wasStarted || start.data() === true);
  const hasFailed = derived(() => start.error() !== undefined && !start.isLoading());
  warnBeforeLeaving(app);
  followUpdates(app, isReady);
  remindOfEvents(app);
  onEnd(shortcuts.start());
  every(MINUTE_MS, lookAtTheClock);
  loadAhead(isReady);
  return () => {
    if (!isReady()) return hasFailed() ? <Unreachable onRetry={start.reload} /> : <Splash />;
    return (
      <>
        <Page place={place} />
        <ComposerHost />
      </>
    );
  };
}

function Page({ place }: { place: Live<Place> }) {
  const { store } = useApp();
  const { route } = useLocation();
  const hasNoMailbox = observed(store, ({ mailboxes }) => mailboxes.length === 0);
  const page = derived(() => {
    const wanted = place().page;
    if (wanted === 'connect-server' || wanted === 'connect-ai') return wanted;
    if (hasNoMailbox()) return 'no-mailbox';
    return wanted === 'start' || wanted === 'choose' ? wanted : 'desk';
  });
  return () => {
    switch (page()) {
      case 'connect-server':
        return <ConnectServer />;
      case 'connect-ai':
        return <ConnectAi />;
      case 'no-mailbox':
        return <NoMailbox />;
      case 'start':
        return <Start />;
      case 'choose':
        return <MailboxChooser onChoose={({ id }) => route(mailPath(id), true)} />;
      case 'desk':
        return <Desk place={place} />;
    }
  };
}

function Start() {
  const { store, preferences, composing } = useApp();
  const { query, route } = useLocation();
  onShown(() => {
    const link = query().compose;
    const { mailboxes } = store;
    const preferred = mailboxes.find(({ id }) => id === preferences.firstMailbox);
    const writable = [preferred, ...mailboxes].find((mailbox): mailbox is Mailbox => !!mailbox && canWrite(mailbox));
    if (link && writable) {
      route(mailPath(writable.id), true);
      void composing.startFromLink(writable, link);
      return;
    }
    const first = preferred ?? (mailboxes.length === 1 ? mailboxes[0] : undefined);
    route(first ? mailPath(first.id) : CHOOSE_PATH, true);
  });
  return <Splash />;
}
