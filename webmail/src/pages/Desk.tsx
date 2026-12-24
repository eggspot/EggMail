import { useLocation } from 'preact-iso';
import { useCallback, useEffect, useRef, useState } from 'preact/hooks';
import type { Mailbox } from '../api/types';
import { Rail } from '../components/Rail';
import { SearchBox } from '../components/SearchBox';
import { openShortcuts } from '../components/ShortcutsSheet';
import { Topbar } from '../components/Topbar';
import { useText } from '../i18n';
import { useInterval } from '../lib/hooks';
import { useVersion } from '../lib/observable';
import { mailPath, SEARCH, START_PATH } from '../lib/places';
import type { Place, SettingsTab } from '../lib/places';
import { folderNamed } from '../lib/shapes';
import { useApp, useShortcuts } from '../state/app';
import { Mail, viewTitle } from './Mail';
import { useMailNavigation } from './navigation';
import type { MailPlace } from './navigation';
import { Settings, SettingsRail } from './settings/Settings';

const FOLDERS_AGAIN_MS = 10_000;

export type DeskPlace = Extract<Place, { page: 'mail' | 'settings' }>;

function useDrawer(url: string) {
  const [isOpen, setIsOpen] = useState(false);
  const close = useCallback(() => setIsOpen(false), []);
  useEffect(close, [url]);
  useEffect(() => {
    if (!isOpen) return;
    const onKey = (event: KeyboardEvent) => {
      if (event.key === 'Escape') close();
    };
    document.addEventListener('keydown', onKey);
    return () => document.removeEventListener('keydown', onKey);
  }, [isOpen, close]);
  return { isOpen, open: () => setIsOpen(true), close };
}

function useFoldersOf(mailboxIds: string[]): void {
  const { store } = useApp();
  const load = () => {
    for (const id of mailboxIds) {
      if (store.folders(id)) continue;
      store.loadFolders(id).catch(() => store.reloadMailboxes().catch(() => undefined));
      void store.refreshApprovals(id);
    }
  };
  useEffect(load, [mailboxIds.join()]);
  useInterval(load, FOLDERS_AGAIN_MS, mailboxIds.some((id) => !store.folders(id)));
}

export function Desk({ place }: { place: DeskPlace }) {
  const app = useApp();
  const { store, preferences } = app;
  const { url, route } = useLocation();
  useVersion(store);
  useShortcuts({ help: () => openShortcuts(app) });
  const [chosenId, setChosenId] = useState<string | null>(null);
  const lastMail = useRef<string | null>(null);

  const wantedId = place.page === 'mail' ? place.mailboxId : (chosenId ?? preferences.firstMailbox);
  const known = store.mailboxes.find((mailbox) => mailbox.id === wantedId);
  const mailbox = known ?? (place.page === 'settings' ? store.mailboxes[0] : undefined);

  useEffect(() => {
    if (place.page !== 'mail') return;
    if (!known) return route(START_PATH, true);
    lastMail.current = url;
    setChosenId(known.id);
  }, [url, known === undefined]);

  if (!mailbox) return null;
  if (place.page === 'mail') return <MailDesk mailbox={mailbox} place={place} />;
  return (
    <SettingsDesk
      mailbox={mailbox}
      tab={place.tab}
      mailAddress={lastMail.current ?? mailPath(mailbox.id)}
      onChooseMailbox={({ id }) => {
        lastMail.current = null;
        setChosenId(id);
      }}
    />
  );
}

function MailDesk({ mailbox, place }: { mailbox: Mailbox; place: MailPlace }) {
  const { store } = useApp();
  const texts = useText();
  const { url, route } = useLocation();
  const drawer = useDrawer(url);
  const navigation = useMailNavigation(place);
  const { choice, search } = navigation;
  const { view, threadId } = place;
  const isSearch = view === SEARCH;
  const isEverywhere = isSearch && !choice.isOneMailbox;
  useFoldersOf(isEverywhere ? store.mailboxes.map(({ id }) => id) : [mailbox.id]);
  const folder = folderNamed(store.folders(mailbox.id) ?? [], view);
  const openMailbox = ({ id }: Mailbox) => route(mailPath(id));
  return (
    <div class="app" data-pane={threadId ? 'reader' : 'list'} data-drawer={drawer.isOpen ? 'open' : undefined}>
      <Topbar
        title={viewTitle(view, folder, texts)}
        mailbox={mailbox}
        isSearching={isSearch}
        search={
          <SearchBox
            words={choice.words}
            isOpen={isSearch}
            onSearch={navigation.startSearch}
            onClear={navigation.leaveSearch}
          />
        }
        onBack={isSearch ? navigation.leaveSearch : undefined}
        onOpenDrawer={drawer.open}
        onOpenSearch={() => navigation.startSearch('')}
        onChooseMailbox={openMailbox}
      />
      <Rail mailbox={mailbox} view={isSearch ? null : view} onChooseMailbox={openMailbox} onLeave={drawer.close} />
      <Mail
        mailbox={mailbox}
        view={view}
        threadId={threadId}
        search={search}
        choice={choice}
        go={navigation.go}
        openRow={navigation.openRow}
        changeSearch={navigation.changeSearch}
      />
      <div class="scrim" onClick={drawer.close} />
    </div>
  );
}

interface SettingsDeskProps {
  mailbox: Mailbox;
  tab: SettingsTab;
  mailAddress: string;
  onChooseMailbox: (mailbox: Mailbox) => void;
}

function SettingsDesk({ mailbox, tab, mailAddress, onChooseMailbox }: SettingsDeskProps) {
  const texts = useText();
  const { route } = useLocation();
  const search = (words: string) => {
    if (words) route(mailPath(mailbox.id, SEARCH, null, new URLSearchParams({ q: words }).toString()));
  };
  const toMail = () => route(mailAddress);
  return (
    <div class="app app-settings">
      <Topbar
        title={texts.settings.title}
        mailbox={mailbox}
        search={<SearchBox words="" isOpen={false} onSearch={search} onClear={() => undefined} />}
        onBack={toMail}
        onOpenDrawer={toMail}
        onChooseMailbox={onChooseMailbox}
      />
      <SettingsRail tab={tab} mailAddress={mailAddress} />
      <Settings tab={tab} mailbox={mailbox} onChooseMailbox={onChooseMailbox} />
    </div>
  );
}
