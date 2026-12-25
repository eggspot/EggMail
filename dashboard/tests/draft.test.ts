import { state } from 'eggmail-ui';
import { describe, expect, it } from 'vitest';
import { draftOf } from '../src/lib/draft';

describe('what is not saved yet', () => {
  it('is only what differs, and can be taken back', () => {
    const saved = state({ name: 'Anna', rights: ['read'], isOn: true });
    const draft = draftOf(saved);
    draft.set('name')('Bao');
    draft.set('rights')(['read']);
    expect(draft.changes()).toEqual({ name: 'Bao' });
    expect(draft.get('name')()).toBe('Bao');
    draft.set('name')('Anna');
    expect(draft.count()).toBe(0);
    draft.set('isOn')(false);
    draft.discard();
    expect(draft.get('isOn')()).toBe(true);
  });

  it('follows what the server stored', () => {
    const saved = state({ name: 'Anna', isOn: true });
    const draft = draftOf(saved);
    draft.set('isOn')(false);
    saved.set({ name: 'Lan', isOn: true });
    expect(draft.get('name')()).toBe('Lan');
    expect(draft.changes()).toEqual({ isOn: false });
  });
});
