import type { Contact, Mailbox } from '../api/types';
import { initialsOf, tintOf } from '../lib/people';
import { Icon } from './Icon';

type Size = 'xs' | 'sm' | 'lg';

export function Avatar({ person, size }: { person: Contact | null; size?: Size }) {
  const shown = person ?? { address: '?' };
  return (
    <span class={`avatar av-${tintOf(shown.address)}${size ? ` avatar-${size}` : ''}`} aria-hidden="true">
      {person ? initialsOf(person) : '?'}
    </span>
  );
}

export function MailboxAvatar({ mailbox, size }: { mailbox: Mailbox; size?: Size }) {
  if (!mailbox.isShared) return <Avatar person={personOf(mailbox)} size={size} />;
  return (
    <span class={`avatar av-${tintOf(mailbox.address)}${size ? ` avatar-${size}` : ''}`} aria-hidden="true">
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
