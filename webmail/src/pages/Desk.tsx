import { Show, derived, effect, every, listenTo, state, untracked, useLocation } from 'eggmail-ui';
import type { Live } from 'eggmail-ui';
import type { Mailbox } from '../api/types';
import { Rail } from '../components/Rail';
import { SearchBox } from '../components/SearchBox';
import { openShortcuts } from '../components/ShortcutsSheet';
import { Topbar } from '../components/Topbar';
import { useText } from '../i18n';
import { observed } from '../lib/observable';
import { mailPath, SEARCH, START_PATH } from '../lib/places';
import type { Place, SettingsTab } from '../lib/places';
import { folderNamed } from '../lib/shapes';
import { useApp, useShortcuts } from '../state/app';
import { Mail, viewTitle } from './Mail';
import { useMailNavigation } from './navigation';
import type { MailPlace } from './navigation';
import { Settings, SettingsRail } from './settings/Settings';

const FOLDERS_AGAIN_MS = 10_000;

function drawerOf(url: Live<string>) {
  const isOpen = state(false);
  const close = () => isOpen.set(false);
  effect(() => {
    url();
    close();
  });
  effect(() => {
    if (!isOpen()) return;
    listenTo(document, 'keydown', (event) => {
      if (event.key === 'Escape') close();
    });
  });
  return { isOpen, open: () => isOpen.set(true), close };
}

function keepFoldersOf(mailboxIds: Live<string[]>): void {
  const { store } = useApp();
  const wanted = derived(() => mailboxIds().join());
  const isMissing = observed(store, () => mailboxIds().some((id) => !store.folders(id)));
  const load = () => {
    for (const id of untracked(mailboxIds)) {
      if (store.folders(id)) continue;
      store.loadFolders(id).catch(() => store.reloadMailboxes().catch(() => undefined));
      void store.refreshApprovals(id);
    }
  };
  effect(() => {
    wanted();
    untracked(load);
  });
  every(FOLDERS_AGAIN_MS, load, isMissing);
}

export function Desk({ place }: { place: Live<Place> }) {
  const app = useApp();
  const { store, preferences } = app;
  const { url, route } = useLocation();
  useShortcuts({ help: () => openShortcuts(app) });
  const chosenId = state<string | null>(null);
  const lastMail = state<string | null>(null);

  const firstMailbox = observed(preferences, (state) => state.firstMailbox);
  const mailboxes = observed(store, (state) => state.mailboxes);
  const mailPlace = derived(() => {
    const here = place();
    return here.page === 'mail' ? here : null;
  });
  const settingsTab = derived(() => {
    const here = place();
    return here.page === 'settings' ? here.tab : null;
  });
  const wantedId = derived(() => mailPlace()?.mailboxId ?? chosenId() ?? firstMailbox());
  const known = derived(() => mailboxes().find((mailbox) => mailbox.id === wantedId()));
  const isUnknown = derived(() => known() === undefined);

  const mailShown = derived(() => {
    const [here, mailbox] = [mailPlace(), known()];
    return here && mailbox && { place: here, mailbox };
  });
  const settingsShown = derived(() => {
    const [tab, mailbox] = [settingsTab(), known() ?? mailboxes()[0]];
    return tab && mailbox && { tab, mailbox };
  });

  effect(() => {
    const address = url();
    if (!mailPlace()) return;
    if (isUnknown()) return untracked(() => route(START_PATH, true));
    lastMail.set(address);
    chosenId.set(wantedId());
  });

  return (
    <>
      <Show when={mailShown}>
        {(shown) => <MailDesk mailbox={derived(() => shown().mailbox)} place={derived(() => shown().place)} />}
      </Show>
      <Show when={settingsShown}>
        {(shown) => (
          <SettingsDesk
            mailbox={derived(() => shown().mailbox)}
            tab={derived(() => shown().tab)}
            mailAddress={() => lastMail() ?? mailPath(shown().mailbox.id)}
            onChooseMailbox={({ id }) => {
              lastMail.set(null);
              chosenId.set(id);
            }}
          />
        )}
      </Show>
    </>
  );
}

function MailDesk({ mailbox, place }: { mailbox: Live<Mailbox>; place: Live<MailPlace> }) {
  const { store } = useApp();
  const texts = useText();
  const { url, route } = useLocation();
  const drawer = drawerOf(url);
  const navigation = useMailNavigation(place);
  const { choice, search } = navigation;
  const id = derived(() => mailbox().id);
  const view = derived(() => place().view);
  const threadId = derived(() => place().threadId);
  const isSearch = derived(() => view() === SEARCH);
  keepFoldersOf(
    observed(store, ({ mailboxes }) => (isSearch() && !choice().isOneMailbox ? mailboxes.map((each) => each.id) : [id()])),
  );
  const title = observed(store, () => viewTitle(view(), folderNamed(store.folders(id()) ?? [], view()), texts));
  const openMailbox = (chosen: Mailbox) => route(mailPath(chosen.id));
  return (
    <div
      class="app"
      data-pane={() => (threadId() ? 'reader' : 'list')}
      data-drawer={() => (drawer.isOpen() ? 'open' : undefined)}
    >
      <Topbar
        title={title}
        mailbox={mailbox}
        isSearching={isSearch}
        search={
          <SearchBox
            words={() => choice().words}
            isOpen={isSearch}
            onSearch={navigation.startSearch}
            onClear={navigation.leaveSearch}
          />
        }
        onBack={() => (isSearch() ? navigation.leaveSearch : null)}
        onOpenDrawer={drawer.open}
        onOpenSearch={() => navigation.startSearch('')}
        onChooseMailbox={openMailbox}
      />
      <Rail mailbox={mailbox} view={() => (isSearch() ? null : view())} onChooseMailbox={openMailbox} onLeave={drawer.close} />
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
  mailbox: Live<Mailbox>;
  tab: Live<SettingsTab>;
  mailAddress: Live<string>;
  onChooseMailbox: (mailbox: Mailbox) => void;
}

function SettingsDesk({ mailbox, tab, mailAddress, onChooseMailbox }: SettingsDeskProps) {
  const texts = useText();
  const { route } = useLocation();
  const search = (words: string) => {
    if (words) route(mailPath(mailbox().id, SEARCH, null, new URLSearchParams({ q: words }).toString()));
  };
  const toMail = () => route(mailAddress());
  return (
    <div class="app app-settings">
      <Topbar
        title={() => texts.settings.title}
        mailbox={mailbox}
        search={<SearchBox words={() => ''} isOpen={() => false} onSearch={search} onClear={() => undefined} />}
        onBack={() => toMail}
        onOpenDrawer={toMail}
        onChooseMailbox={onChooseMailbox}
      />
      <SettingsRail tab={tab} mailAddress={mailAddress} />
      <Settings tab={tab} mailbox={mailbox} onChooseMailbox={onChooseMailbox} />
    </div>
  );
}
