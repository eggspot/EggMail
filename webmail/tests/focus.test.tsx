import { screen } from '@testing-library/dom';
import { state } from 'eggmail-ui';
import { show } from 'eggmail-ui/testing';
import { expect, it } from 'vitest';
import { RecipientField } from '../src/components/RecipientField';
import { SearchBox } from '../src/components/SearchBox';
import { AppContext, createApp } from '../src/state/app';

it('a recipient field that asks for the focus has it as soon as it is shown', () => {
  show(() => <RecipientField label="To" mailboxId={() => 'm'} recipients={() => []} isFocused onChange={() => {}} />);
  expect(document.activeElement).toBe(screen.getByRole('combobox'));
});

it('the search box has the focus as soon as it opens', () => {
  const isOpen = state(false);
  show(() => {
    AppContext.provide(createApp());
    return <SearchBox words={() => ''} isOpen={isOpen} onSearch={() => {}} onClear={() => {}} />;
  });
  expect(document.activeElement).toBe(document.body);
  isOpen.set(true);
  expect(document.activeElement).toBe(screen.getByRole('searchbox'));
});
