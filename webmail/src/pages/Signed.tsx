import { useLocation } from 'preact-iso';
import { useEffect, useRef } from 'preact/hooks';
import type { Mailbox } from '../api/types';
import { ComposerHost } from '../components/Composer';
import { canWrite } from '../components/Rail';
import { useLoaded } from '../lib/hooks';
import { useObserved, useVersion } from '../lib/observable';
import { CHOOSE_PATH, mailPath } from '../lib/places';
import type { Place } from '../lib/places';
import { hasUnsentWork, useApp } from '../state/app';
import type { App } from '../state/app';
import { LiveUpdates } from '../state/liveUpdates';
import { MailboxChooser } from './account/MailboxChooser';
import { NoMailbox, Unreachable } from './account/Notices';
import { ConnectAi } from './connect/ConnectAi';
import { ConnectServer } from './connect/ConnectServer';
import { Desk } from './Desk';
import { Splash } from './Splash';

function useWarningBeforeLeaving(app: App): void {
  useEffect(() => {
    const warn = (event: BeforeUnloadEvent) => {
      if (hasUnsentWork(app)) event.preventDefault();
    };
    window.addEventListener('beforeunload', warn);
    return () => window.removeEventListener('beforeunload', warn);
  }, [app]);
}

function useLiveUpdates({ store, session }: App, isReady: boolean): void {
  const isSignedIn = useObserved(session, (state) => state.status === 'signed_in');
  const wasStopped = useRef(false);
  useEffect(() => {
    if (!isReady || !isSignedIn) return;
    const updates = new LiveUpdates(store);
    updates.start();
    if (wasStopped.current) store.onReachable();
    return () => {
      wasStopped.current = true;
      updates.stop();
    };
  }, [store, isReady, isSignedIn]);
}

export function Signed({ place }: { place: Place }) {
  const app = useApp();
  const { store, shortcuts } = app;
  const start = useLoaded(() => store.start().then(() => true), [store]);
  useVersion(store);
  useWarningBeforeLeaving(app);
  useLiveUpdates(app, start.data === true);
  useEffect(() => shortcuts.start(), [shortcuts]);

  if (!start.data) return start.error && !start.isLoading ? <Unreachable onRetry={start.reload} /> : <Splash />;
  return (
    <>
      <Page place={place} />
      <ComposerHost />
    </>
  );
}

function Page({ place }: { place: Place }) {
  const { store } = useApp();
  const { route } = useLocation();
  if (place.page === 'connect-server') return <ConnectServer />;
  if (place.page === 'connect-ai') return <ConnectAi />;
  if (!store.mailboxes.length) return <NoMailbox />;
  switch (place.page) {
    case 'start':
      return <Start />;
    case 'choose':
      return <MailboxChooser onChoose={({ id }) => route(mailPath(id), true)} />;
    default:
      return <Desk place={place} />;
  }
}

function Start() {
  const { store, preferences, composing } = useApp();
  const { query, route } = useLocation();
  const link = query.compose;
  useEffect(() => {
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
  }, []);
  return <Splash />;
}
