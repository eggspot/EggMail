import type { Live } from 'eggmail-ui';
import type { Contact, Mailbox } from '../api/types';
import { initialsOf, tintOf } from '../lib/people';
import { Icon } from './Icon';

type Size = 'xs' | 'sm' | 'lg';

function looksOf(address: string, size: Size | undefined): string {
  return `avatar av-${tintOf(address)}${size ? ` avatar-${size}` : ''}`;
}

export function Avatar({ person, size }: { person: Contact | null; size?: Size }) {
  return (
    <span class={looksOf(person?.address ?? '?', size)} aria-hidden="true">
      {person ? initialsOf(person) : '?'}
    </span>
  );
}

export function LiveAvatar({ person }: { person: Live<Contact | null> }) {
  return (
    <span class={() => looksOf(person()?.address ?? '?', undefined)} aria-hidden="true">
      {() => {
        const shown = person();
        return shown ? initialsOf(shown) : '?';
      }}
    </span>
  );
}

export function MailboxAvatar({ mailbox, size }: { mailbox: Mailbox; size?: Size }) {
  if (!mailbox.isShared) return <Avatar person={personOf(mailbox)} size={size} />;
  return (
    <span class={looksOf(mailbox.address, size)} aria-hidden="true">
      <Icon name="users" size={size === 'xs' ? 'sm' : undefined} />
    </span>
  );
}

export function personOf(mailbox: Mailbox): Contact {
  return { name: mailbox.displayName, address: mailbox.address };
}

export function AiAvatar() {
  return (
    <span class="avatar av-ai" aria-hidden="true">
      <Icon name="spark" />
    </span>
  );
}
