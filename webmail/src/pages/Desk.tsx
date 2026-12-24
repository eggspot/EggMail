import { Show, derived, effect, every, listenTo, state, untracked, useLocation } from 'eggmail-ui';
import type { Live } from 'eggmail-ui';
import type { Mailbox } from '../api/types';
import { AppSwitch } from '../components/AppSwitch';
import { Rail } from '../components/Rail';
import { onDemand } from '../components/onDemand';
import { SearchBox } from '../components/SearchBox';
import { openShortcuts } from '../components/ShortcutsSheet';
import { Topbar } from '../components/Topbar';
import { useText } from '../i18n';
import { observed } from '../lib/observable';
import { CALENDAR_PATH, HELD, mailPath, SEARCH, START_PATH } from '../lib/places';
import type { Place } from '../lib/places';
import { folderNamed } from '../lib/shapes';
import { useApp, useShortcuts } from '../state/app';
import { HeldMail } from './HeldMail';
import { Mail, viewTitle } from './Mail';
import { useMailNavigation } from './navigation';
import type { MailPlace } from './navigation';
import { Splash } from './Splash';

export const loadSettings = () => import('./settings/SettingsDesk');

const SettingsDesk = onDemand(loadSettings, () => <Splash />);

const Contacts = onDemand(() => import('./contacts/Contacts'), () => <Splash />);
const Calendar = onDemand(() => import('./calendar/Calendar'), () => <Splash />);

const FOLDERS_AGAIN_MS = 10_000;
const HELD_AGAIN_MS = 300_000;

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

function keepExtrasOf(mailboxId: Live<string>): void {
  const { labels, timers, held, personal } = useApp();
  const look = () => {
    void held.refresh(untracked(mailboxId));
    void personal.refreshWaiting();
  };
  effect(() => {
    const id = mailboxId();
    void labels.refresh(id);
    void timers.refresh(id);
    untracked(look);
  });
  every(HELD_AGAIN_MS, look);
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

  const personalPage = derived(() => {
    const { page } = place();
    return page === 'contacts' || page === 'calendar' ? page : null;
  });
  const personalShown = derived(() => {
    const [page, mailbox] = [personalPage(), known() ?? mailboxes()[0]];
    return page && mailbox && { page, mailbox };
  });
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
      <Show when={personalShown}>
        {(shown) => {
          const { page } = shown();
          return <PersonalDesk mailbox={derived(() => shown().mailbox)} page={page} mailAddress={() => lastMail() ?? START_PATH} />;
        }}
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

interface PersonalDeskProps {
  mailbox: Live<Mailbox>;
  page: 'contacts' | 'calendar';
  mailAddress: Live<string>;
}

function PersonalDesk({ mailbox, page, mailAddress }: PersonalDeskProps) {
  const texts = useText();
  const { url, query, route } = useLocation();
  const drawer = drawerOf(url);
  const openMailbox = (chosen: Mailbox) => route(mailPath(chosen.id));
  const typed = state('');
  const isAsked = state(false);
  const isCalendar = page === 'calendar';
  const searched = derived(() => (isCalendar ? (query().q ?? '') : typed()));
  const isSearching = derived(() => isAsked() || searched() !== '');
  const search = (words: string) => {
    if (!isCalendar) typed.set(words);
    else if (words) route(`${CALENDAR_PATH}?${new URLSearchParams({ q: words })}`);
  };
  const leaveSearch = () => {
    isAsked.set(false);
    typed.set('');
    if (isCalendar && searched()) route(CALENDAR_PATH);
  };
  keepExtrasOf(derived(() => mailbox().id));
  return (
    <div
      class={isCalendar ? 'app app-two' : 'app'}
      data-pane={() => (query().who ? 'reader' : 'list')}
      data-drawer={() => (drawer.isOpen() ? 'open' : undefined)}
    >
      <Topbar
        title={() => texts[page].title}
        mailbox={mailbox}
        isSearching={isSearching}
        search={
          <SearchBox
            label={texts[page].find}
            hasHints={false}
            words={searched}
            isOpen={isSearching}
            onType={isCalendar ? undefined : typed.set}
            onSearch={search}
            onClear={leaveSearch}
          />
        }
        onBack={() => (isSearching() ? leaveSearch : null)}
        onOpenDrawer={drawer.open}
        onOpenSearch={() => isAsked.set(true)}
        onChooseMailbox={openMailbox}
      />
      <AppSwitch current={page} mailAddress={mailAddress()} />
      {isCalendar ? <Calendar mailbox={mailbox} onLeave={drawer.close} /> : <Contacts mailbox={mailbox} words={typed} onLeave={drawer.close} />}
      <div class="scrim" onClick={drawer.close} />
    </div>
  );
}

function MailDesk({ mailbox, place }: { mailbox: Live<Mailbox>; place: Live<MailPlace> }) {
  const { store, labels } = useApp();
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
  keepExtrasOf(id);
  const known = observed(labels, () => labels.of(id()));
  const title = observed(store, () => viewTitle(view(), folderNamed(store.folders(id()) ?? [], view()), known(), texts));
  const isHeld = derived(() => view() === HELD);
  const openMailbox = (chosen: Mailbox) => route(mailPath(chosen.id));
  const drawMail = () => (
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
  );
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
      <AppSwitch current="mail" />
      <Rail mailbox={mailbox} view={() => (isSearch() ? null : view())} onChooseMailbox={openMailbox} onLeave={drawer.close} />
      <Show when={isHeld} otherwise={drawMail}>
        {() => <HeldMail mailbox={mailbox} />}
      </Show>
      <div class="scrim" onClick={drawer.close} />
    </div>
  );
}
