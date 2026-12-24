import { classes, createRef, derived, effect, focusWhenShown, state } from 'eggmail-ui';
import type { Live } from 'eggmail-ui';
import { useText } from '../i18n';
import { useShortcuts } from '../state/app';
import { IconButton } from './Button';
import { Icon } from './Icon';

export const SEARCH_HINTS: [string, 'from' | 'attachment' | 'before' | 'in' | 'label'][] = [
  ['from:', 'from'],
  ['has:attachment', 'attachment'],
  ['before:', 'before'],
  ['in:', 'in'],
  ['label:', 'label'],
];

interface SearchBoxProps {
  words: Live<string>;
  isOpen: Live<boolean>;
  label?: string;
  hasHints?: boolean;
  onType?: (words: string) => void;
  onSearch: (words: string) => void;
  onClear: () => void;
}

export function SearchBox({ words, isOpen, label, hasHints = true, onType, onSearch, onClear }: SearchBoxProps) {
  const { search } = useText();
  const shownLabel = label ?? search.label;
  const typed = state(words());
  const hasFocus = state(false);
  const input = createRef<HTMLInputElement>();
  const showsHints = derived(() => hasHints && hasFocus() && !typed().trim());
  const isClearable = derived(() => typed() !== '' || isOpen());
  effect(() => typed.set(words()));
  effect(() => {
    if (isOpen()) focusWhenShown(() => (words() ? null : input.current));
  });
  useShortcuts({
    search: () => {
      input.current?.focus();
      input.current?.select();
    },
  });
  const clear = () => {
    typed.set('');
    onType?.('');
    if (isOpen()) onClear();
    else input.current?.focus();
  };
  return (
    <form
      class={classes('search', () => !isOpen() && 'only-desktop')}
      role="search"
      onSubmit={(event) => {
        event.preventDefault();
        const wanted = typed().trim();
        if (wanted || isOpen()) onSearch(wanted);
        input.current?.blur();
      }}
    >
      <Icon name="search" />
      <input
        ref={input}
        class="search-input"
        type="search"
        enterkeyhint="search"
        autocomplete="off"
        maxLength={500}
        aria-label={shownLabel}
        placeholder={shownLabel}
        value={typed}
        onInput={(event) => {
          typed.set(event.currentTarget.value);
          onType?.(event.currentTarget.value);
        }}
        onFocus={() => hasFocus.set(true)}
        onBlur={() => hasFocus.set(false)}
        onKeyDown={(event) => {
          if (event.key === 'Escape') event.currentTarget.blur();
        }}
      />
      {() =>
        isClearable() ? (
          <span class="search-clear">
            <IconButton icon="close" label={search.clear} onClick={clear} />
          </span>
        ) : (
          <kbd class="search-hint only-desktop">/</kbd>
        )
      }
      {() =>
        showsHints() && (
          <ul class="search-hints">
            {SEARCH_HINTS.map(([operator, hint]) => (
              <li>
                <button
                  type="button"
                  class="nav-item"
                  onPointerDown={(event) => event.preventDefault()}
                  onClick={() => {
                    typed.set(operator.endsWith(':') ? operator : `${operator} `);
                    input.current?.focus();
                  }}
                >
                  <code>{operator}</code>
                  <span class="nav-label">{search.hints[hint]}</span>
                </button>
              </li>
            ))}
          </ul>
        )
      }
    </form>
  );
}
