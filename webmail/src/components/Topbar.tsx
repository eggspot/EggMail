import { Show, classes, derived } from 'eggmail-ui';
import type { Child, Live } from 'eggmail-ui';
import { surroundings } from '../../../web-shared/surroundings';
import type { Mailbox } from '../api/types';
import { useText } from '../i18n';
import { observed } from '../lib/observable';
import { settingsPath, START_PATH } from '../lib/places';
import { useApp } from '../state/app';
import { LiveAvatar } from './Avatar';
import { IconButton } from './Button';
import { Icon } from './Icon';
import { Menu, MenuItem, MenuLine, MenuLink } from './Menu';
import { MailboxMenuItems } from './Rail';
import { openShortcuts } from './ShortcutsSheet';

export function Brand() {
  return (
    <>
      <span class="brand-mark">
        <Icon name="mail" />
      </span>
      <span class="brand-name">EggMail</span>
    </>
  );
}

interface TopbarProps {
  title: Live<string>;
  mailbox: Live<Mailbox>;
  search?: Child;
  isSearching?: Live<boolean>;
  onBack: Live<(() => void) | null>;
  onOpenDrawer: () => void;
  onOpenSearch?: () => void;
  onChooseMailbox: (mailbox: Mailbox) => void;
}

const never = () => false;

export function Topbar(props: TopbarProps) {
  const { title, mailbox, search, isSearching = never, onBack, onOpenDrawer, onOpenSearch, onChooseMailbox } = props;
  const app = useApp();
  const texts = useText();
  const isOffline = observed(app.store, (store) => !store.isOnline);
  const isLeavable = derived(() => onBack() !== null);
  const isTitled = derived(() => !isSearching());
  return (
    <header class="topbar">
      {() =>
        isLeavable() ? (
          <IconButton class="only-phone" icon="back" label={texts.search.back} onClick={() => onBack()?.()} />
        ) : (
          <IconButton class="only-phone" icon="menu" label={texts.menu.open} onClick={onOpenDrawer} />
        )
      }
      {!surroundings().isEmbedded && (
        <a class="brand only-desktop" href={START_PATH}>
          <Brand />
        </a>
      )}
      <Show when={isTitled}>
        {() => (
          <Menu
            label={texts.menu.switchMailbox}
            trigger={(trigger) => (
              <button class="topbar-title only-phone" type="button" {...trigger}>
                <strong class="truncate">{title}</strong>
                <span>
                  <span class="truncate">{() => mailbox().address}</span>
                  <Icon name="chevron-down" size="sm" />
                </span>
              </button>
            )}
          >
            {(close) => (
              <MailboxMenuItems
                current={mailbox}
                onChoose={(chosen) => {
                  close();
                  onChooseMailbox(chosen);
                }}
              />
            )}
          </Menu>
        )}
      </Show>
      {search}
      <div class="topbar-end">
        <Show when={isOffline}>
          {() => (
            <span class="status-pill" role="status">
              <Icon name="offline" size="sm" />
              {texts.offline.pill}
            </span>
          )}
        </Show>
        {onOpenSearch && (
          <Show when={isTitled}>
            {() => <IconButton class="only-phone" icon="search" label={texts.search.open} onClick={onOpenSearch} />}
          </Show>
        )}
        <IconButton class="only-desktop" icon="help" label={texts.menu.shortcuts} onClick={() => openShortcuts(app)} />
        <a class="icon-btn only-desktop" href={settingsPath('general')} aria-label={texts.menu.settings} title={texts.menu.settings}>
          <Icon name="settings" />
        </a>
        <AccountMenu isHiddenOnPhone={isSearching} />
      </div>
    </header>
  );
}

function AccountMenu({ isHiddenOnPhone }: { isHiddenOnPhone: Live<boolean> }) {
  const { session, store } = useApp();
  const texts = useText();
  const { me } = session;
  if (!me || surroundings().isEmbedded) return null;
  const own = observed(store, ({ mailboxes }) => mailboxes.find((mailbox) => !mailbox.isShared && mailbox.permission === 'manage'));
  const name = derived(() => own()?.displayName || me.user);
  const address = derived(() => own()?.address ?? me.user);
  const person = derived(() => ({ name: own()?.displayName, address: address() }));
  const label = () => texts.menu.account(name());
  return (
    <Menu
      label={texts.menu.account(me.user)}
      align="end"
      trigger={(trigger) => (
        <button
          class={classes('account-btn', () => isHiddenOnPhone() && 'only-desktop')}
          type="button"
          aria-label={label}
          title={label}
          {...trigger}
        >
          <LiveAvatar person={person} />
        </button>
      )}
    >
      {(close) => (
        <>
          <div class="menu-head">{texts.general.signedInAs(me.user)}</div>
          <MenuLink icon="settings" label={texts.menu.settings} href={settingsPath('general')} />
          {me.role === 'tenant' && <MenuLink icon="globe" label={texts.menu.manage} href="/" />}
          <MenuLine />
          <MenuItem
            icon="sign-out"
            label={texts.signIn.signOut}
            onChoose={() => {
              close();
              void session.signOut();
            }}
          />
        </>
      )}
    </Menu>
  );
}
