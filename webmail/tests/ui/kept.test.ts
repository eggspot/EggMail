import { expect, it } from 'vitest';
import { kept } from 'eggmail-ui';

const before = { items: [{ id: 'a', tags: ['x'] }, { id: 'b', tags: [] }], cursor: null };

it('an answer that says the same again is the object that was there', () => {
  expect(kept(before, structuredClone(before))).toBe(before);
});

it('only what differs is new', () => {
  const after = kept(before, { items: [{ id: 'c', tags: [] }, { id: 'a', tags: ['x'] }, { id: 'b', tags: ['y'] }], cursor: null });
  expect(after).toEqual({ items: [{ id: 'c', tags: [] }, { id: 'a', tags: ['x'] }, { id: 'b', tags: ['y'] }], cursor: null });
  expect(after.items[1]).toBe(before.items[0]);
  expect(after.items[2]).not.toBe(before.items[1]);
});

it('a field that is gone or new is noticed', () => {
  expect(kept({ a: 1, b: 2 }, { a: 1 })).toEqual({ a: 1 });
  expect(kept({ a: 1 }, { a: 1, b: undefined })).toEqual({ a: 1, b: undefined });
  expect(Object.keys(kept({ a: 1 }, { a: 1, b: undefined }))).toEqual(['a', 'b']);
});

it('dates and other special objects are taken as they come', () => {
  const at = new Date(0);
  expect(kept({ at: new Date(0) }, { at }).at).toBe(at);
});

it('a list without names is compared by position', () => {
  const list = [['a', 1], ['b', 2]];
  const after = kept(list, [['a', 1], ['b', 3]]);
  expect(after[0]).toBe(list[0]);
  expect(after[1]).toEqual(['b', 3]);
});
