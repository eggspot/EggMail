import { useEffect, useLayoutEffect, useRef, useState } from 'preact/hooks';
import { useText } from '../i18n';
import { useShortcuts } from '../state/app';
import { IconButton } from './Button';
import { Icon } from './Icon';

export const SEARCH_HINTS: [string, 'from' | 'attachment' | 'before' | 'in'][] = [
  ['from:', 'from'],
  ['has:attachment', 'attachment'],
  ['before:', 'before'],
  ['in:', 'in'],
];

interface SearchBoxProps {
  words: string;
  isOpen: boolean;
  onSearch: (words: string) => void;
  onClear: () => void;
}

export function SearchBox({ words, isOpen, onSearch, onClear }: SearchBoxProps) {
  const { search } = useText();
  const [typed, setTyped] = useState(words);
  const [hasFocus, setHasFocus] = useState(false);
  const input = useRef<HTMLInputElement>(null);
  useEffect(() => setTyped(words), [words]);
  useLayoutEffect(() => {
    if (isOpen && !words) input.current?.focus();
  }, [isOpen]);
  useShortcuts({
    search: () => {
      input.current?.focus();
      input.current?.select();
    },
  });
  const showsHints = hasFocus && !typed.trim();
  return (
    <form
      class={`search${isOpen ? '' : ' only-desktop'}`}
      role="search"
      onSubmit={(event) => {
        event.preventDefault();
        if (typed.trim() || isOpen) onSearch(typed.trim());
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
        aria-label={search.label}
        placeholder={search.label}
        value={typed}
        onInput={(event) => setTyped(event.currentTarget.value)}
        onFocus={() => setHasFocus(true)}
        onBlur={() => setHasFocus(false)}
        onKeyDown={(event) => {
          if (event.key === 'Escape') event.currentTarget.blur();
        }}
      />
      {typed || isOpen ? (
        <span class="search-clear">
          <IconButton
            icon="close"
            label={search.clear}
            onClick={() => {
              setTyped('');
              if (isOpen) onClear();
              else input.current?.focus();
            }}
          />
        </span>
      ) : (
        <kbd class="search-hint only-desktop">/</kbd>
      )}
      {showsHints && (
        <ul class="search-hints">
          {SEARCH_HINTS.map(([operator, hint]) => (
            <li key={operator}>
              <button
                type="button"
                class="nav-item"
                onPointerDown={(event) => event.preventDefault()}
                onClick={() => {
                  setTyped(operator.endsWith(':') ? operator : `${operator} `);
                  input.current?.focus();
                }}
              >
                <code>{operator}</code>
                <span class="nav-label">{search.hints[hint]}</span>
              </button>
            </li>
          ))}
        </ul>
      )}
    </form>
  );
}
