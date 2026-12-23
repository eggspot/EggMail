import type { ComponentChildren } from 'preact';
import type { Folder, Mailbox } from '../api/types';
import { useFormats, useText } from '../i18n';
import { useVersion } from '../lib/observable';
import { APPROVALS, FLAGGED, mailPath, settingsPath } from '../lib/places';
import { folderWithRole, ownFolders, segmentOf } from '../lib/shapes';
import { useApp } from '../state/app';
import { MailboxAvatar } from './Avatar';
import { Button } from './Button';
import { folderIcon, folderName } from './FolderIcon';
import { openFolderDialog } from './FolderDialog';
import { Icon } from './Icon';
import type { IconName } from './Icon';
import { Menu, MenuItem } from './Menu';

const MOST_LISTED = 4;

export function canWrite(mailbox: Mailbox): boolean {
  return mailbox.permission !== 'read' && mailbox.status === 'active';
}

interface NavItemProps {
  icon: IconName;
  label: string;
  href: string;
  isActive?: boolean;
  isAi?: boolean;
  count?: number;
  isUnread?: boolean;
  onLeave: () => void;
}

function NavItem({ icon, label, href, isActive, isAi, count, isUnread, onLeave }: NavItemProps) {
  const classes = ['nav-item', isActive && 'is-active', isAi && 'is-ai'];
  const { number } = useFormats();
  return (
    <a class={classes.filter(Boolean).join(' ')} href={href} title={label} aria-current={isActive ? 'page' : undefined} onClick={onLeave}>
      <Icon name={icon} />
      <span class="nav-label">{label}</span>
      {!!count && <span class={`nav-count${isUnread ? ' is-unread' : ''}`}>{number(count)}</span>}
    </a>
  );
}

function RailGroup({ title, children, class: extra = '' }: { title?: string; children: ComponentChildren; class?: string }) {
  return (
    <div class={`rail-group ${extra}`.trim()}>
      {title && <div class="rail-title">{title}</div>}
      {children}
    </div>
  );
}

export function mailboxNote(mailbox: Mailbox, words: { shared: string; readOnly: string }): string {
  const notes = [mailbox.address, mailbox.isShared && words.shared, mailbox.permission === 'read' && words.readOnly];
  return notes.filter(Boolean).join(' · ');
}

export function MailboxItem({ mailbox, isActive, onChoose }: { mailbox: Mailbox; isActive: boolean; onChoose: () => void }) {
  const texts = useText();
  const { number } = useFormats();
  return (
    <button
      class={`mailbox-item${isActive ? ' is-active' : ''}`}
      type="button"
      title={mailbox.address}
      aria-current={isActive ? 'true' : undefined}
      onClick={onChoose}
    >
      <MailboxAvatar mailbox={mailbox} />
      <span class="mailbox-text">
        <span class="mailbox-name">{mailbox.displayName || mailbox.address}</span>
        <span class="mailbox-address">{mailboxNote(mailbox, texts.choose)}</span>
      </span>
      {mailbox.unseenCount > 0 && <span class="nav-count is-unread">{number(mailbox.unseenCount)}</span>}
    </button>
  );
}

export function MailboxMenuItems({ current, onChoose }: { current: Mailbox; onChoose: (mailbox: Mailbox) => void }) {
  const { store } = useApp();
  useVersion(store);
  return (
    <>
      {store.mailboxes.map((mailbox) => (
        <MenuItem
          key={mailbox.id}
          label={mailbox.displayName ? `${mailbox.displayName} · ${mailbox.address}` : mailbox.address}
          hint={mailbox.unseenCount ? String(mailbox.unseenCount) : undefined}
          isChosen={mailbox.id === current.id}
          onChoose={() => onChoose(mailbox)}
        />
      ))}
    </>
  );
}

interface RailProps {
  mailbox: Mailbox;
  view: string | null;
  onChooseMailbox: (mailbox: Mailbox) => void;
  onLeave: () => void;
}

export function Rail({ mailbox, view, onChooseMailbox, onLeave }: RailProps) {
  const app = useApp();
  const { store, composing, session } = app;
  const texts = useText();
  useVersion(store);
  const folders = store.folders(mailbox.id) ?? [];
  const waiting = store.approvals(mailbox.id)?.length ?? 0;
  const hasManyMailboxes = store.mailboxes.length > MOST_LISTED;
  const listed = hasManyMailboxes ? [mailbox] : store.mailboxes;
  const choose = (chosen: Mailbox) => {
    onLeave();
    onChooseMailbox(chosen);
  };
  const itemOf = (folder: Folder | undefined) => {
    if (!folder) return null;
    const isDrafts = folder.role === 'drafts';
    const segment = segmentOf(folder);
    return (
      <NavItem
        key={folder.id}
        icon={folderIcon(folder)}
        label={folderName(folder, texts)}
        href={mailPath(mailbox.id, segment)}
        isActive={view === segment}
        count={isDrafts ? folder.messageCount : folder.role === 'sent' || folder.role === 'trash' ? 0 : folder.unseenCount}
        isUnread={folder.role === 'inbox'}
        onLeave={onLeave}
      />
    );
  };
  return (
    <nav class="rail" aria-label={texts.menu.navigation}>
      {canWrite(mailbox) && (
        <Button
          kind="primary"
          icon="pencil"
          class="compose-btn"
          title={texts.compose}
          aria-keyshortcuts="C"
          onClick={() => {
            onLeave();
            void composing.startNew(mailbox);
          }}
        >
          <span>{texts.compose}</span>
          <kbd aria-hidden="true">C</kbd>
        </Button>
      )}
      <RailGroup title={texts.menu.mailboxes}>
        {listed.map((each) => (
          <MailboxItem key={each.id} mailbox={each} isActive={each.id === mailbox.id} onChoose={() => choose(each)} />
        ))}
        {hasManyMailboxes && (
          <Menu
            label={texts.menu.switchMailbox}
            trigger={(props) => {
              const { buttonRef, ...rest } = props;
              return (
                <button type="button" class="nav-item" title={texts.menu.switchMailbox} ref={buttonRef} {...rest}>
                  <Icon name="chevron-down" />
                  <span class="nav-label">{texts.menu.switchMailbox}</span>
                </button>
              );
            }}
          >
            {(close) => (
              <MailboxMenuItems
                current={mailbox}
                onChoose={(chosen) => {
                  close();
                  choose(chosen);
                }}
              />
            )}
          </Menu>
        )}
      </RailGroup>
      <RailGroup title={texts.menu.folders}>
        {itemOf(folderWithRole(folders, 'inbox'))}
        <NavItem
          icon="star"
          label={texts.flagged}
          href={mailPath(mailbox.id, FLAGGED)}
          isActive={view === FLAGGED}
          onLeave={onLeave}
        />
        {(waiting > 0 || view === APPROVALS) && (
          <NavItem
            icon="spark"
            label={texts.approvals}
            href={mailPath(mailbox.id, APPROVALS)}
            isActive={view === APPROVALS}
            count={waiting}
            isUnread
            isAi
            onLeave={onLeave}
          />
        )}
        {(['drafts', 'sent', 'archive', 'spam', 'trash'] as const).map((role) => itemOf(folderWithRole(folders, role)))}
      </RailGroup>
      <RailGroup title={texts.menu.ownFolders}>
        {ownFolders(folders).map(itemOf)}
        {canWrite(mailbox) && (
          <button
            type="button"
            class="nav-item"
            title={texts.menu.newFolder}
            onClick={() => openFolderDialog(app, { mailboxId: mailbox.id })}
          >
            <Icon name="plus" />
            <span class="nav-label">{texts.menu.newFolder}</span>
          </button>
        )}
      </RailGroup>
      <RailGroup class="only-phone">
        <NavItem icon="settings" label={texts.menu.settings} href={settingsPath('general')} onLeave={onLeave} />
        <button type="button" class="nav-item" onClick={() => void session.signOut()}>
          <Icon name="sign-out" />
          <span class="nav-label">{texts.signIn.signOut}</span>
        </button>
      </RailGroup>
      <Quota mailbox={mailbox} />
    </nav>
  );
}

function Quota({ mailbox }: { mailbox: Mailbox }) {
  const texts = useText();
  const { bytes } = useFormats();
  if (mailbox.quotaBytes <= 0) return null;
  return (
    <div class="quota">
      <span>{texts.menu.storage(bytes(mailbox.usedBytes), bytes(mailbox.quotaBytes))}</span>
      <progress class="progress" value={mailbox.usedBytes} max={mailbox.quotaBytes} aria-label={texts.menu.storageUsed} />
    </div>
  );
}
