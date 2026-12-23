import { useEffect, useId, useLayoutEffect, useRef, useState } from 'preact/hooks';
import { mail } from '../api/mail';
import type { Contact } from '../api/types';
import { useText } from '../i18n';
import { nameOf, recipientsOf, without, written } from '../lib/people';
import type { Recipient } from '../lib/people';
import { Avatar } from './Avatar';
import { Icon } from './Icon';

const ASK_AFTER_MS = 150;

interface RecipientFieldProps {
  label: string;
  mailboxId: string;
  recipients: Recipient[];
  autoFocus?: boolean;
  focusRequest?: number;
  onChange: (recipients: Recipient[]) => void;
}

function useSuggestions(mailboxId: string, typed: string, chosen: Recipient[]): Contact[] {
  const [found, setFound] = useState<Contact[]>([]);
  const wanted = typed.trim();
  useEffect(() => {
    if (!wanted) return setFound([]);
    const stop = new AbortController();
    const timer = setTimeout(() => {
      mail.contacts(mailboxId, wanted, stop.signal).then(setFound, () => undefined);
    }, ASK_AFTER_MS);
    return () => {
      clearTimeout(timer);
      stop.abort();
    };
  }, [mailboxId, wanted]);
  if (!wanted) return [];
  const known = new Set(chosen.map((person) => person.address.toLowerCase()));
  return found.filter((person) => !known.has(person.address.toLowerCase()));
}

export function RecipientField(props: RecipientFieldProps) {
  const { label, mailboxId, recipients, autoFocus, focusRequest = 0, onChange } = props;
  const { composer } = useText();
  const id = useId();
  const input = useRef<HTMLInputElement>(null);
  const [typed, setTyped] = useState('');
  const [position, setPosition] = useState(0);
  const suggestions = useSuggestions(mailboxId, typed, recipients);
  const isOpen = suggestions.length > 0;
  const invalid = recipients.find((recipient) => !recipient.isValid);

  useLayoutEffect(() => {
    if (autoFocus || focusRequest) input.current?.focus();
  }, [focusRequest]);
  useEffect(() => setPosition(0), [typed]);

  const add = (added: Recipient[]) => {
    setTyped('');
    if (added.length) onChange(without([...recipients, ...added], () => false) as Recipient[]);
  };
  const commit = () => add(recipientsOf(typed));
  const choose = (person: Contact) => add([{ ...person, isValid: true }]);
  const edit = (recipient: Recipient) => {
    onChange(recipients.filter((other) => other !== recipient));
    setTyped(written(recipient));
    input.current?.focus();
  };

  const onKeyDown = (event: KeyboardEvent) => {
    if (event.isComposing) return;
    const suggestion = suggestions[position];
    if (isOpen && (event.key === 'ArrowDown' || event.key === 'ArrowUp')) {
      event.preventDefault();
      const step = event.key === 'ArrowDown' ? 1 : suggestions.length - 1;
      setPosition((position + step) % suggestions.length);
    } else if (event.key === 'Enter' && (event.ctrlKey || event.metaKey)) {
      commit();
    } else if (event.key === 'Enter' || (event.key === 'Tab' && !event.shiftKey && typed.trim())) {
      event.preventDefault();
      if (suggestion && !recipientsOf(typed)[0]?.isValid) choose(suggestion);
      else commit();
    } else if (event.key === ',' || event.key === ';' || (event.key === ' ' && recipientsOf(typed)[0]?.isValid)) {
      event.preventDefault();
      commit();
    } else if (event.key === 'Escape' && isOpen) {
      event.stopPropagation();
      commit();
    } else if (event.key === 'Backspace' && !typed) {
      const last = recipients.at(-1);
      if (last && !last.isValid) edit(last);
      else if (last) onChange(recipients.slice(0, -1));
    }
  };

  return (
    <div class="composer-value" onClick={(event) => event.target === event.currentTarget && input.current?.focus()}>
      {recipients.map((recipient) => (
        <span
          key={recipient.address}
          class={`recipient${recipient.isValid ? '' : ' is-invalid'}`}
          title={written(recipient)}
          onDblClick={() => edit(recipient)}
        >
          {recipient.isValid ? <Avatar person={recipient} size="xs" /> : <Icon name="alert" size="sm" />}
          <span>{nameOf(recipient)}</span>
          <button
            type="button"
            aria-label={composer.removeRecipient(nameOf(recipient))}
            onClick={() => onChange(recipients.filter((other) => other !== recipient))}
          >
            <Icon name="close" size="sm" />
          </button>
        </span>
      ))}
      <input
        ref={input}
        class="composer-input"
        type="text"
        inputMode="email"
        autocomplete="off"
        autocapitalize="off"
        spellcheck={false}
        role="combobox"
        aria-label={`${label}: ${composer.addRecipient}`}
        aria-autocomplete="list"
        aria-expanded={isOpen}
        aria-controls={`${id}-list`}
        aria-activedescendant={isOpen ? `${id}-${position}` : undefined}
        value={typed}
        onInput={(event) => setTyped(event.currentTarget.value)}
        onKeyDown={onKeyDown}
        onBlur={commit}
        onPaste={(event) => {
          const text = event.clipboardData?.getData('text') ?? '';
          if (!/[,;\n]/.test(text)) return;
          event.preventDefault();
          add(recipientsOf(`${typed}${text}`));
        }}
      />
      {invalid && (
        <span class="error-text" role="alert">
          {composer.invalid(invalid.address)}
        </span>
      )}
      {isOpen && (
        <ul class="suggestions" id={`${id}-list`} role="listbox" aria-label={composer.suggestions}>
          {suggestions.map((person, index) => (
            <li
              key={person.address}
              id={`${id}-${index}`}
              role="option"
              aria-selected={index === position}
              class={index === position ? 'is-active' : undefined}
              onPointerDown={(event) => event.preventDefault()}
              onClick={() => choose(person)}
            >
              <Avatar person={person} size="sm" />
              <span class="mailbox-text">
                <span class="mailbox-name">{nameOf(person)}</span>
                {person.name && <span class="mailbox-address">{person.address}</span>}
              </span>
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}
