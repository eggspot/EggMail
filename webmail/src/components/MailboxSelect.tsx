import { Each, Show, derived } from 'eggmail-ui';
import type { Live } from 'eggmail-ui';
import type { Mailbox } from '../api/types';

interface MailboxSelectProps {
  label: string;
  mailboxes: Live<Mailbox[]>;
  value: Live<string>;
  onChoose: (mailbox: Mailbox) => void;
}

export function MailboxSelect({ label, mailboxes, value, onChoose }: MailboxSelectProps) {
  const isChoice = derived(() => mailboxes().length > 1);
  const choose = (id: string) => {
    const chosen = mailboxes().find((mailbox) => mailbox.id === id);
    if (chosen) onChoose(chosen);
  };
  return (
    <Show when={isChoice}>
      {() => (
        <select
          class="select select-inline"
          aria-label={label}
          value={value}
          onChange={(event) => choose(event.currentTarget.value)}
        >
          <Each of={mailboxes} by={(mailbox) => mailbox.id}>
            {(mailbox) => (
              <option value={mailbox().id}>
                {() => (mailbox().displayName ? `${mailbox().displayName} <${mailbox().address}>` : mailbox().address)}
              </option>
            )}
          </Each>
        </select>
      )}
    </Show>
  );
}
