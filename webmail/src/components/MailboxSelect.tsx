import type { Mailbox } from '../api/types';

interface MailboxSelectProps {
  label: string;
  mailboxes: Mailbox[];
  value: string;
  onChoose: (mailbox: Mailbox) => void;
}

export function MailboxSelect({ label, mailboxes, value, onChoose }: MailboxSelectProps) {
  if (mailboxes.length < 2) return null;
  return (
    <select
      class="select select-inline"
      aria-label={label}
      value={value}
      onChange={(event) => {
        const chosen = mailboxes.find((mailbox) => mailbox.id === event.currentTarget.value);
        if (chosen) onChoose(chosen);
      }}
    >
      {mailboxes.map((mailbox) => (
        <option key={mailbox.id} value={mailbox.id}>
          {mailbox.displayName ? `${mailbox.displayName} <${mailbox.address}>` : mailbox.address}
        </option>
      ))}
    </select>
  );
}
