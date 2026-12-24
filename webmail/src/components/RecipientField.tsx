import { Each, Show, createRef, derived, effect, focusWhenShown, onEnd, state, uniqueId } from 'eggmail-ui';
import type { Live } from 'eggmail-ui';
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
  placeholder?: string;
  mailboxId: Live<string>;
  recipients: Live<Recipient[]>;
  isFocused?: boolean;
  focusRequest?: Live<number>;
  onChange: (recipients: Recipient[]) => void;
}

function suggestionsFor(mailboxId: Live<string>, typed: Live<string>, chosen: Live<Recipient[]>): Live<Contact[]> {
  const found = state<Contact[]>([]);
  const wanted = derived(() => typed().trim());
  effect(() => {
    const [id, words] = [mailboxId(), wanted()];
    if (!words) return found.set([]);
    const stop = new AbortController();
    const timer = setTimeout(() => {
      mail.contacts(id, words, stop.signal).then(found.set, () => undefined);
    }, ASK_AFTER_MS);
    onEnd(() => {
      clearTimeout(timer);
      stop.abort();
    });
  });
  return derived(() => {
    if (!wanted()) return [];
    const known = new Set(chosen().map((person) => person.address.toLowerCase()));
    return found().filter((person) => !known.has(person.address.toLowerCase()));
  });
}

export function RecipientField({ label, placeholder, mailboxId, recipients, isFocused, focusRequest, onChange }: RecipientFieldProps) {
  const { composer } = useText();
  const id = uniqueId();
  const input = createRef<HTMLInputElement>();
  const typed = state('');
  const position = state(0);
  const suggestions = suggestionsFor(mailboxId, typed, recipients);
  const isOpen = derived(() => suggestions().length > 0);
  const invalid = derived(() => recipients().find((recipient) => !recipient.isValid)?.address);
  const focus = () => input.current?.focus();

  if (isFocused) focusWhenShown(() => input.current);
  if (focusRequest) {
    effect(() => {
      if (focusRequest()) focusWhenShown(() => input.current);
    });
  }
  effect(() => {
    typed();
    position.set(0);
  });

  const add = (added: Recipient[]) => {
    typed.set('');
    if (added.length) onChange(without([...recipients(), ...added], () => false) as Recipient[]);
  };
  const commit = () => add(recipientsOf(typed()));
  const choose = (person: Contact) => add([{ ...person, isValid: true }]);
  const remove = (recipient: Recipient) => onChange(recipients().filter((other) => other !== recipient));
  const edit = (recipient: Recipient) => {
    remove(recipient);
    typed.set(written(recipient));
    focus();
  };
  const isTypedAddress = () => recipientsOf(typed())[0]?.isValid ?? false;

  const onKeyDown = (event: KeyboardEvent) => {
    if (event.isComposing) return;
    const suggestion = suggestions()[position()];
    if (isOpen() && (event.key === 'ArrowDown' || event.key === 'ArrowUp')) {
      event.preventDefault();
      const count = suggestions().length;
      const step = event.key === 'ArrowDown' ? 1 : count - 1;
      position.update((at) => (at + step) % count);
    } else if (event.key === 'Enter' && (event.ctrlKey || event.metaKey)) {
      commit();
    } else if (event.key === 'Enter' || (event.key === 'Tab' && !event.shiftKey && typed().trim())) {
      event.preventDefault();
      if (suggestion && !isTypedAddress()) choose(suggestion);
      else commit();
    } else if (event.key === ',' || event.key === ';' || (event.key === ' ' && isTypedAddress())) {
      event.preventDefault();
      commit();
    } else if (event.key === 'Escape' && isOpen()) {
      event.stopPropagation();
      commit();
    } else if (event.key === 'Backspace' && !typed()) {
      const last = recipients().at(-1);
      if (last && !last.isValid) edit(last);
      else if (last) onChange(recipients().slice(0, -1));
    }
  };

  return (
    <div class="composer-value" onClick={(event) => event.target === event.currentTarget && focus()}>
      <Each of={recipients} by={(recipient) => recipient.address}>
        {(recipient) => (
          <span
            class={() => `recipient${recipient().isValid ? '' : ' is-invalid'}`}
            title={() => written(recipient())}
            onDblClick={() => edit(recipient())}
          >
            {() => (recipient().isValid ? <Avatar person={recipient()} size="xs" /> : <Icon name="alert" size="sm" />)}
            <span>{() => nameOf(recipient())}</span>
            <button
              type="button"
              aria-label={() => composer.removeRecipient(nameOf(recipient()))}
              onClick={() => remove(recipient())}
            >
              <Icon name="close" size="sm" />
            </button>
          </span>
        )}
      </Each>
      <input
        ref={input}
        class="composer-input"
        type="text"
        inputMode="email"
        autocomplete="off"
        autocapitalize="off"
        spellcheck={false}
        placeholder={() => (recipients().length ? undefined : placeholder)}
        role="combobox"
        aria-label={`${label}: ${composer.addRecipient}`}
        aria-autocomplete="list"
        aria-expanded={isOpen}
        aria-controls={`${id}-list`}
        aria-activedescendant={() => (isOpen() ? `${id}-${position()}` : undefined)}
        value={typed}
        onInput={(event) => typed.set(event.currentTarget.value)}
        onKeyDown={onKeyDown}
        onBlur={commit}
        onPaste={(event) => {
          const text = event.clipboardData?.getData('text') ?? '';
          if (!/[,;\n]/.test(text)) return;
          event.preventDefault();
          add(recipientsOf(`${typed()}${text}`));
        }}
      />
      {() =>
        invalid() !== undefined && (
          <span class="error-text" role="alert">
            {composer.invalid(invalid() ?? '')}
          </span>
        )
      }
      <Show when={isOpen}>
        {() => (
          <ul class="suggestions" id={`${id}-list`} role="listbox" aria-label={composer.suggestions}>
            <Each of={suggestions} by={(person) => person.address}>
              {(person, index) => (
                <li
                  id={() => `${id}-${index()}`}
                  role="option"
                  aria-selected={() => index() === position()}
                  class={() => (index() === position() ? 'is-active' : undefined)}
                  onPointerDown={(event) => event.preventDefault()}
                  onClick={() => choose(person())}
                >
                  <Avatar person={person()} size="sm" />
                  <span class="mailbox-text">
                    <span class="mailbox-name">{nameOf(person())}</span>
                    {person().name && <span class="mailbox-address">{person().address}</span>}
                  </span>
                </li>
              )}
            </Each>
          </ul>
        )}
      </Show>
    </div>
  );
}
