import { Each, Show, classes, derived } from 'eggmail-ui';
import type { Child, Live } from 'eggmail-ui';
import type { Folder, FolderRole, Label, Mailbox } from '../api/types';
import { useFormats, useText } from '../i18n';
import { observed } from '../lib/observable';
import { APPROVALS, CALENDAR_PATH, CONTACTS_PATH, FLAGGED, HELD, labelView, mailPath, settingsPath } from '../lib/places';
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

const never = () => false;
const nothing = () => 0;

interface NavItemProps {
  icon: IconName;
  label: Live<string>;
  href: Live<string>;
  isActive?: Live<boolean>;
  isAi?: boolean;
  count?: Live<number>;
  isUnread?: boolean;
  onLeave: () => void;
}

function NavItem({ icon, label, href, isActive = never, isAi, count = nothing, isUnread, onLeave }: NavItemProps) {
  const { number } = useFormats();
  return (
    <a
      class={classes('nav-item', () => isActive() && 'is-active', isAi && 'is-ai')}
      href={href}
      title={label}
      aria-current={() => (isActive() ? 'page' : undefined)}
      onClick={onLeave}
    >
      <Icon name={icon} />
      <span class="nav-label">{label}</span>
      {() => count() > 0 && <span class={`nav-count${isUnread ? ' is-unread' : ''}`}>{number(count())}</span>}
    </a>
  );
}

function RailGroup({ title, children, class: extra }: { title?: string; children: Child; class?: string }) {
  return (
    <div class={classes('rail-group', extra)}>
      {title && <div class="rail-title">{title}</div>}
      {children}
    </div>
  );
}

export function mailboxNote(mailbox: Mailbox, words: { shared: string; readOnly: string }): string {
  const notes = [mailbox.address, mailbox.isShared && words.shared, mailbox.permission === 'read' && words.readOnly];
  return notes.filter(Boolean).join(' · ');
}

interface MailboxItemProps {
  mailbox: Live<Mailbox>;
  isActive: Live<boolean>;
  onChoose: () => void;
}

export function MailboxItem({ mailbox, isActive, onChoose }: MailboxItemProps) {
  const texts = useText();
  const { number } = useFormats();
  const unseen = derived(() => mailbox().unseenCount);
  return (
    <button
      class={classes('mailbox-item', () => isActive() && 'is-active')}
      type="button"
      title={() => mailbox().address}
      aria-current={() => (isActive() ? 'true' : undefined)}
      onClick={onChoose}
    >
      <MailboxAvatar mailbox={mailbox()} />
      <span class="mailbox-text">
        <span class="mailbox-name">{() => mailbox().displayName || mailbox().address}</span>
        <span class="mailbox-address">{() => mailboxNote(mailbox(), texts.choose)}</span>
      </span>
      {() => unseen() > 0 && <span class="nav-count is-unread">{number(unseen())}</span>}
    </button>
  );
}

export function MailboxMenuItems({ current, onChoose }: { current: Live<Mailbox>; onChoose: (mailbox: Mailbox) => void }) {
  const { store } = useApp();
  const mailboxes = observed(store, (state) => state.mailboxes);
  return (
    <Each of={mailboxes} by={(mailbox) => mailbox.id}>
      {(mailbox) => {
        const { id, displayName, address } = mailbox();
        return (
          <MenuItem
            label={displayName ? `${displayName} · ${address}` : address}
            hint={() => (mailbox().unseenCount ? String(mailbox().unseenCount) : undefined)}
            isChosen={() => id === current().id}
            onChoose={() => onChoose(mailbox())}
          />
        );
      }}
    </Each>
  );
}

interface RailProps {
  mailbox: Live<Mailbox>;
  view: Live<string | null>;
  personalPage?: 'contacts' | 'calendar';
  onChooseMailbox: (mailbox: Mailbox) => void;
  onLeave: () => void;
}

function countOf(folder: Folder): number {
  if (folder.role === 'drafts') return folder.messageCount;
  if (folder.role === 'snoozed' || folder.role === 'scheduled') return folder.messageCount;
  return folder.role === 'sent' || folder.role === 'trash' ? 0 : folder.unseenCount;
}

export function Rail({ mailbox, view, personalPage, onChooseMailbox, onLeave }: RailProps) {
  const app = useApp();
  const { store, composing, session, labels, held, personal } = app;
  const texts = useText();
  const id = derived(() => mailbox().id);
  const isWritable = derived(() => canWrite(mailbox()));
  const folders = observed(store, () => store.folders(id()) ?? []);
  const waiting = observed(store, () => store.approvals(id())?.length ?? 0);
  const mailboxes = observed(store, (state) => state.mailboxes);
  const hasManyMailboxes = derived(() => mailboxes().length > MOST_LISTED);
  const listed = derived(() => (hasManyMailboxes() ? [mailbox()] : mailboxes()));
  const showsApprovals = derived(() => waiting() > 0 || view() === APPROVALS);
  const own = derived(() => ownFolders(folders()));
  const ownLabels = observed(labels, () => labels.of(id()));
  const hasLabels = derived(() => ownLabels().length > 0);
  const heldHere = observed(held, () => held.of(id()).length);
  const waitingForGroups = observed(personal, (state) => state.waitingForGroups.length);
  const heldCount = derived(() => heldHere() + waitingForGroups());
  const showsHeld = derived(() => heldCount() > 0 || view() === HELD);
  const choose = (chosen: Mailbox) => {
    onLeave();
    onChooseMailbox(chosen);
  };
  const itemOf = (folder: Live<Folder>) => (
    <NavItem
      icon={folderIcon(folder())}
      label={() => folderName(folder(), texts)}
      href={() => mailPath(id(), segmentOf(folder()))}
      isActive={() => view() === segmentOf(folder())}
      count={() => countOf(folder())}
      isUnread={folder().role === 'inbox'}
      onLeave={onLeave}
    />
  );
  const labelItem = (label: Live<Label>) => (
    <a
      class={classes('nav-item', () => view() === labelView(label().id) && 'is-active')}
      href={() => mailPath(id(), labelView(label().id))}
      title={() => label().name}
      aria-current={() => (view() === labelView(label().id) ? 'page' : undefined)}
      onClick={onLeave}
    >
      <span class={() => `label-icon color-${label().color}`}>
        <Icon name="label" />
      </span>
      <span class="nav-label">{() => label().name}</span>
    </a>
  );
  const timedItem = (role: 'snoozed' | 'scheduled') => (
    <Show
      when={derived(() => {
        const folder = folderWithRole(folders(), role);
        return folder && (folder.messageCount > 0 || view() === role) ? folder : undefined;
      })}
    >
      {itemOf}
    </Show>
  );
  const itemWithRole = (role: FolderRole) => <Show when={derived(() => folderWithRole(folders(), role))}>{itemOf}</Show>;
  return (
    <nav class="rail" aria-label={texts.menu.navigation}>
      <Show when={isWritable}>
        {() => (
          <Button
            kind="primary"
            icon="pencil"
            class="compose-btn"
            title={texts.compose}
            aria-keyshortcuts="C"
            onClick={() => {
              onLeave();
              void composing.startNew(mailbox());
            }}
          >
            <span>{texts.compose}</span>
            <kbd aria-hidden="true">C</kbd>
          </Button>
        )}
      </Show>
      <RailGroup title={texts.menu.mailboxes}>
        <Each of={listed} by={(each) => each.id}>
          {(each) => <MailboxItem mailbox={each} isActive={() => each().id === id()} onChoose={() => choose(each())} />}
        </Each>
        <Show when={hasManyMailboxes}>
          {() => (
            <Menu
              label={texts.menu.switchMailbox}
              trigger={(props) => (
                <button type="button" class="nav-item" title={texts.menu.switchMailbox} {...props}>
                  <Icon name="chevron-down" />
                  <span class="nav-label">{texts.menu.switchMailbox}</span>
                </button>
              )}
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
        </Show>
      </RailGroup>
      <RailGroup title={texts.menu.folders}>
        {itemWithRole('inbox')}
        <NavItem
          icon="star"
          label={() => texts.flagged}
          href={() => mailPath(id(), FLAGGED)}
          isActive={() => view() === FLAGGED}
          onLeave={onLeave}
        />
        <Show when={showsApprovals}>
          {() => (
            <NavItem
              icon="spark"
              label={() => texts.approvals}
              href={() => mailPath(id(), APPROVALS)}
              isActive={() => view() === APPROVALS}
              count={waiting}
              isUnread
              isAi
              onLeave={onLeave}
            />
          )}
        </Show>
        {timedItem('snoozed')}
        {itemWithRole('drafts')}
        {timedItem('scheduled')}
        {(['sent', 'archive', 'spam', 'trash'] as const).map(itemWithRole)}
        <Show when={showsHeld}>
          {() => (
            <NavItem
              icon="shield"
              label={() => texts.held.title}
              href={() => mailPath(id(), HELD)}
              isActive={() => view() === HELD}
              count={heldCount}
              isUnread
              onLeave={onLeave}
            />
          )}
        </Show>
      </RailGroup>
      <RailGroup title={texts.menu.ownFolders}>
        <Each of={own} by={(folder) => folder.id}>
          {itemOf}
        </Each>
        <Show when={isWritable}>
          {() => (
            <button type="button" class="nav-item" title={texts.menu.newFolder} onClick={() => openFolderDialog(app, { mailboxId: id() })}>
              <Icon name="plus" />
              <span class="nav-label">{texts.menu.newFolder}</span>
            </button>
          )}
        </Show>
      </RailGroup>
      <Show when={hasLabels}>
        {() => (
          <RailGroup title={texts.labels.title}>
            <Each of={ownLabels} by={(label) => label.id}>
              {labelItem}
            </Each>
          </RailGroup>
        )}
      </Show>
      <RailGroup title={texts.menu.mine}>
        <NavItem
          icon="calendar"
          label={() => texts.calendar.title}
          href={() => CALENDAR_PATH}
          isActive={() => personalPage === 'calendar'}
          onLeave={onLeave}
        />
        <NavItem
          icon="users"
          label={() => texts.contacts.title}
          href={() => CONTACTS_PATH}
          isActive={() => personalPage === 'contacts'}
          onLeave={onLeave}
        />
      </RailGroup>
      <RailGroup class="only-phone">
        <NavItem icon="settings" label={() => texts.menu.settings} href={() => settingsPath('general')} onLeave={onLeave} />
        <button type="button" class="nav-item" onClick={() => void session.signOut()}>
          <Icon name="sign-out" />
          <span class="nav-label">{texts.signIn.signOut}</span>
        </button>
      </RailGroup>
      <Quota mailbox={mailbox} />
    </nav>
  );
}

function Quota({ mailbox }: { mailbox: Live<Mailbox> }) {
  const texts = useText();
  const { bytes } = useFormats();
  const isLimited = derived(() => mailbox().quotaBytes > 0);
  return (
    <Show when={isLimited}>
      {() => (
        <div class="quota">
          <span>{() => texts.menu.storage(bytes(mailbox().usedBytes), bytes(mailbox().quotaBytes))}</span>
          <progress
            class="progress"
            max={() => mailbox().quotaBytes}
            value={() => mailbox().usedBytes}
            aria-label={texts.menu.storageUsed}
          />
        </div>
      )}
    </Show>
  );
}
