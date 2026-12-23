import type { ComponentChildren } from 'preact';
import type { Mailbox } from '../api/types';
import { useText } from '../i18n';
import { useObserved } from '../lib/observable';
import { settingsPath, START_PATH } from '../lib/places';
import { useApp } from '../state/app';
import { Avatar } from './Avatar';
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
  title: string;
  mailbox: Mailbox;
  search?: ComponentChildren;
  isSearching?: boolean;
  onBack?: () => void;
  onOpenDrawer: () => void;
  onOpenSearch?: () => void;
  onChooseMailbox: (mailbox: Mailbox) => void;
}

export function Topbar(props: TopbarProps) {
  const { title, mailbox, search, isSearching, onBack, onOpenDrawer, onOpenSearch, onChooseMailbox } = props;
  const app = useApp();
  const texts = useText();
  const isOnline = useObserved(app.store, (store) => store.isOnline);
  return (
    <header class="topbar">
      {onBack ? (
        <IconButton class="only-phone" icon="back" label={texts.search.back} onClick={onBack} />
      ) : (
        <IconButton class="only-phone" icon="menu" label={texts.menu.open} onClick={onOpenDrawer} />
      )}
      <a class="brand only-desktop" href={START_PATH}>
        <Brand />
      </a>
      {!isSearching && (
        <Menu
          label={texts.menu.switchMailbox}
          trigger={({ buttonRef, ...rest }) => (
            <button class="topbar-title only-phone" type="button" ref={buttonRef} {...rest}>
              <strong class="truncate">{title}</strong>
              <span>
                <span class="truncate">{mailbox.address}</span>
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
      {search}
      <div class="topbar-end">
        {!isOnline && (
          <span class="status-pill" role="status">
            <Icon name="offline" size="sm" />
            {texts.offline.pill}
          </span>
        )}
        {onOpenSearch && !isSearching && (
          <IconButton class="only-phone" icon="search" label={texts.search.open} onClick={onOpenSearch} />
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

function AccountMenu({ isHiddenOnPhone }: { isHiddenOnPhone?: boolean }) {
  const { session, store } = useApp();
  const texts = useText();
  const me = useObserved(session, (state) => state.me);
  if (!me) return null;
  const own = store.mailboxes.find((mailbox) => !mailbox.isShared && mailbox.permission === 'manage');
  const person = own ? { name: own.displayName, address: own.address } : { address: me.user };
  const label = texts.menu.account(person.name || me.user);
  return (
    <Menu
      label={label}
      align="end"
      trigger={({ buttonRef, ...rest }) => (
        <button
          class={`account-btn${isHiddenOnPhone ? ' only-desktop' : ''}`}
          type="button"
          aria-label={label}
          title={label}
          ref={buttonRef}
          {...rest}
        >
          <Avatar person={person} />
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
