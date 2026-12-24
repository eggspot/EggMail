import { describe, expect, it } from 'vitest';
import { hasAddress, initialsOf, isComplete, recipientsOf, tintOf, without, written } from '../src/lib/people';
import { mailbox } from './samples';

describe('reading typed recipients', () => {
  it('splits a pasted list and keeps the names', () => {
    const typed = 'Lan Trần <lan@example.com>, "Minh, Sales" <minh@example.com>; huong@example.com\nyuki@example.jp';
    expect(recipientsOf(typed)).toEqual([
      { name: 'Lan Trần', address: 'lan@example.com', isValid: true },
      { name: 'Minh, Sales', address: 'minh@example.com', isValid: true },
      { address: 'huong@example.com', isValid: true },
      { address: 'yuki@example.jp', isValid: true },
    ]);
  });

  it('keeps an unfinished address and marks it', () => {
    expect(recipientsOf('lan@example')).toEqual([{ address: 'lan@example', isValid: false }]);
  });

  it.each(['lan@example.com', 'a+b@sub.example.org', 'thư@tênmiền.vn'])('accepts %s', (address) => {
    expect(isComplete(address)).toBe(true);
  });

  it.each(['lan', 'lan@', '@example.com', 'a b@example.com', 'lan@example.', 'lan@@example.com'])('refuses %s', (address) => {
    expect(isComplete(address)).toBe(false);
  });
});

describe('writing recipients', () => {
  it('quotes a name only when it has to', () => {
    expect(written({ address: 'lan@example.com' })).toBe('lan@example.com');
    expect(written({ name: 'Trần Thị Lan', address: 'lan@example.com' })).toBe('Trần Thị Lan <lan@example.com>');
    expect(written({ name: 'Lan "Boss", CEO', address: 'lan@example.com' })).toBe('"Lan \\"Boss\\", CEO" <lan@example.com>');
  });

  it('gives back what was typed', () => {
    const people = [{ name: 'Minh, "Sales"', address: 'minh@example.com' }];
    expect(recipientsOf(people.map(written).join(', '))).toEqual([{ ...people[0], isValid: true }]);
  });
});

describe('showing people', () => {
  it.each([
    ['Trần Thị Lan', 'TL'],
    ['minh.nguyen@example.com', 'MN'],
    ['Giao Nhanh 24', 'GN'],
    ['lan', 'LA'],
    ['24', '2'],
  ])('writes %s as %s', (name, initials) => {
    expect(initialsOf({ name, address: 'x@example.com' })).toBe(initials);
  });

  it('gives an address the same tint every time', () => {
    expect(tintOf('Lan@Example.com')).toBe(tintOf('lan@example.com'));
    expect(tintOf('lan@example.com')).toBeGreaterThanOrEqual(1);
    expect(tintOf('lan@example.com')).toBeLessThanOrEqual(6);
  });
});

it('knows the addresses of a mailbox whatever their case', () => {
  const shop = mailbox({ address: 'shop@example.com', aliases: ['sales@example.com'] });
  expect(hasAddress(shop, 'SALES@example.com')).toBe(true);
  expect(hasAddress(shop, 'lan@example.com')).toBe(false);
});

it('names nobody twice', () => {
  const people = [{ address: 'a@example.com' }, { address: 'A@example.com' }, { address: 'b@example.com' }];
  expect(without(people, ({ address }) => address.startsWith('b'))).toEqual([{ address: 'a@example.com' }]);
});
