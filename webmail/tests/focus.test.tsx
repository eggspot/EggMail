import { screen } from '@testing-library/preact';
import { render as draw } from 'preact';
import { afterEach, beforeEach, expect, it } from 'vitest';
import { RecipientField } from '../src/components/RecipientField';
import { SearchBox } from '../src/components/SearchBox';
import { AppContext, createApp } from '../src/state/app';

let place: HTMLElement;

beforeEach(() => {
  place = document.body.appendChild(document.createElement('div'));
});

afterEach(() => {
  draw(null, place);
  place.remove();
});

it('a recipient field that asks for the focus has it as soon as it is shown', () => {
  draw(<RecipientField label="To" mailboxId="m" recipients={[]} autoFocus onChange={() => {}} />, place);
  expect(document.activeElement).toBe(screen.getByRole('combobox'));
});

it('the search box has the focus as soon as it opens', () => {
  const box = <SearchBox words="" isOpen onSearch={() => {}} onClear={() => {}} />;
  draw(<AppContext.Provider value={createApp()}>{box}</AppContext.Provider>, place);
  expect(document.activeElement).toBe(screen.getByRole('searchbox'));
});
