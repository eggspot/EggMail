import { classes, state } from 'eggmail-ui';
import type { Child, Live } from 'eggmail-ui';
import { Icon } from '../../../web-shared/components/Icon';
import { Button } from './ui';

export interface SetFilter {
  label: string;
  clear: () => void;
}

interface FilterBarProps {
  label: string;
  set: Live<SetFilter[]>;
  onSearch: () => void;
  children: Child;
  actions?: Child;
  class?: string;
}

export function FilterBar({ label, set, onSearch, children, actions, class: extra }: FilterBarProps) {
  const isOpen = state(false);
  const submit = (e: Event) => {
    e.preventDefault();
    isOpen.set(false);
    onSearch();
  };
  return (
    <>
      <div class="filter-summary">
        <button type="button" class={classes('chip', () => set().length > 0 && 'is-on')} aria-expanded={isOpen} onClick={() => isOpen.update((was) => !was)}>
          <Icon name="filter" size="sm" />
          Filters {() => set().length > 0 && <span class="chip-count">{set().length}</span>}
        </button>
        {() =>
          set().map((filter) => (
            <button type="button" class="chip" onClick={filter.clear} aria-label={`Clear ${filter.label}`}>
              {filter.label} <Icon name="close" size="sm" />
            </button>
          ))
        }
      </div>
      <form class={classes('filter-bar', extra, () => isOpen() && 'is-open')} role="search" aria-label={label} onSubmit={submit} noValidate>
        {children}
        <div class="row filter-actions">
          <Button type="submit" variant="primary">
            Search
          </Button>
          {actions}
        </div>
      </form>
    </>
  );
}
