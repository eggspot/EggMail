import { afterEach, describe, expect, it, vi } from 'vitest';
import { Each, Guard, Show, onEnd, state } from 'eggmail-ui';
import type { Child } from 'eggmail-ui';
import { clearPage, show } from '../../../web-shared/ui/testing';

afterEach(clearPage);

const query = <T extends Element>(place: Element, selector: string) => place.querySelector(selector) as T;

describe('an element', () => {
  it('is changed in place, never made again', () => {
    const [name, isOpen] = [state('Lan'), state(false)];
    const place = show(() => (
      <p class={() => (isOpen() ? 'open' : 'closed')} aria-expanded={isOpen}>
        Hello {name}!
      </p>
    ));
    const before = query(place, 'p');
    const text = before.childNodes[1];
    name.set('Mai');
    isOpen.set(true);
    expect(query(place, 'p')).toBe(before);
    expect(before.childNodes[1]).toBe(text);
    expect(before.outerHTML).toBe('<p class="open" aria-expanded="true">Hello Mai!</p>');
  });

  it('leaves out what is off, and says what is not', () => {
    const place = show(() => <button type="button" disabled={false} aria-pressed={false} title={null} hidden />);
    expect(place.innerHTML).toBe('<button type="button" aria-pressed="false" hidden=""></button>');
  });

  it('keeps what a person is typing, and its cursor', () => {
    const typed = state('ab');
    const place = show(() => <input value={typed} onInput={(event) => typed.set(event.currentTarget.value)} />);
    const input = query<HTMLInputElement>(place, 'input');
    input.focus();
    input.value = 'axb';
    input.setSelectionRange(2, 2);
    input.dispatchEvent(new InputEvent('input'));
    expect(typed()).toBe('axb');
    expect(input.selectionStart).toBe(2);
    expect(document.activeElement).toBe(input);
  });

  it('chooses the option of a list once the options are there', () => {
    const options = ['vi', 'en'].map((name) => <option value={name}>{name}</option>);
    const place = show(() => <select value="en">{options}</select>);
    expect(query<HTMLSelectElement>(place, 'select').value).toBe('en');
  });

  it('of a drawing belongs to the drawing', () => {
    const place = show(() => (
      <svg viewBox="0 0 8 8">
        <use href="#i-star" />
      </svg>
    ));
    expect(query(place, 'use').namespaceURI).toBe('http://www.w3.org/2000/svg');
    expect(query(place, 'svg').getAttribute('viewBox')).toBe('0 0 8 8');
  });

  it('never turns text into markup', () => {
    const place = show(() => <p>{() => '<img src=x onerror=alert(1)>'}</p>);
    expect(query(place, 'p').children).toHaveLength(0);
  });
});

describe('a part that comes and goes', () => {
  it('is made when it is wanted and ended when it is not', () => {
    const person = state<{ name: string } | null>(null);
    const ended = vi.fn();
    const Card = ({ name }: { name: () => string }): Child => {
      onEnd(ended);
      return <b>{name}</b>;
    };
    const place = show(() => (
      <Show when={person} otherwise={() => 'nobody'}>
        {(shown) => <Card name={() => shown().name} />}
      </Show>
    ));
    expect(place.textContent).toBe('nobody');
    person.set({ name: 'Lan' });
    const card = query(place, 'b');
    person.set({ name: 'Mai' });
    expect(query(place, 'b')).toBe(card);
    expect(place.textContent).toBe('Mai');
    person.set(null);
    expect(place.textContent).toBe('nobody');
    expect(ended).toHaveBeenCalledOnce();
  });

  it('that fails is replaced, and can be tried again', () => {
    const isBroken = state(true);
    const Fragile = (): Child => () => {
      if (isBroken()) throw new Error('broken');
      return 'fine';
    };
    let retry = () => {};
    const place = show(() => (
      <Guard
        failed={(_error, again) => {
          retry = again;
          return 'sorry';
        }}
      >
        {() => <Fragile />}
      </Guard>
    ));
    expect(place.textContent).toBe('sorry');
    isBroken.set(false);
    retry();
    expect(place.textContent).toBe('fine');
  });
});

describe('a list', () => {
  interface Mail {
    id: number;
    subject: string;
  }
  const mails = (...ids: number[]): Mail[] => ids.map((id) => ({ id, subject: `mail ${id}` }));
  const List = ({ of }: { of: () => Mail[] }) => (
    <ul>
      <Each of={of} by={(mail) => mail.id} empty={() => <li>empty</li>}>
        {(mail, index) => (
          <li>
            {() => index() + 1}. {() => mail().subject}
          </li>
        )}
      </Each>
    </ul>
  );
  const rows = (place: Element) => [...place.querySelectorAll('li')];

  it('keeps the rows it has and adds only the new one', () => {
    const inbox = state(mails(2, 1));
    const place = show(() => <List of={inbox} />);
    const [second, first] = rows(place);
    inbox.set(mails(3, 2, 1));
    expect(rows(place).map((row) => row.textContent)).toEqual(['1. mail 3', '2. mail 2', '3. mail 1']);
    expect(rows(place).slice(1)).toEqual([second, first]);
  });

  it('changes one row without touching the others', () => {
    const inbox = state(mails(3, 2, 1));
    const place = show(() => <List of={inbox} />);
    const changes: Node[] = [];
    const watcher = new MutationObserver((records) => changes.push(...records.map((record) => record.target)));
    watcher.observe(place, { subtree: true, childList: true, characterData: true, attributes: true });
    inbox.update((before) => before.map((mail) => (mail.id === 2 ? { ...mail, subject: 'changed' } : mail)));
    changes.push(...watcher.takeRecords().map((record) => record.target));
    expect(changes.map((node) => (node as Text).data)).toEqual(['changed']);
  });

  it('moves, removes and says when nothing is left', () => {
    const inbox = state(mails(1, 2, 3));
    const place = show(() => <List of={inbox} />);
    const last = rows(place)[2];
    inbox.set(mails(3, 1));
    expect(rows(place)[0]).toBe(last);
    expect(place.textContent).toBe('1. mail 32. mail 1');
    inbox.set([]);
    expect(place.textContent).toBe('empty');
  });

  it('shows an item that is there twice, twice', () => {
    const inbox = state(mails(2, 1, 1));
    const place = show(() => <List of={inbox} />);
    expect(rows(place)).toHaveLength(3);
    inbox.set(mails(1, 2));
    expect(rows(place).map((row) => row.textContent)).toEqual(['1. mail 1', '2. mail 2']);
  });

  it('leaves the focus where it is when mail arrives', () => {
    const inbox = state(mails(1));
    const place = show(() => (
      <Each of={inbox} by={(mail) => mail.id}>
        {() => <input />}
      </Each>
    ));
    const input = query<HTMLInputElement>(place, 'input');
    input.focus();
    inbox.set(mails(2, 1));
    expect(document.activeElement).toBe(input);
  });
});

it('a page used all day holds no more than at the start', () => {
  const add = vi.spyOn(EventTarget.prototype, 'addEventListener');
  const remove = vi.spyOn(EventTarget.prototype, 'removeEventListener');
  const open = state<number | null>(null);
  let living = 0;
  const Reader = ({ id }: { id: () => number }): Child => {
    living += 1;
    const onKey = () => {};
    window.addEventListener('keydown', onKey);
    onEnd(() => {
      living -= 1;
      window.removeEventListener('keydown', onKey);
    });
    return <article>{() => `conversation ${id()}`}</article>;
  };
  const place = show(() => <Show when={open}>{(id) => <Reader id={id} />}</Show>);
  const nodes = place.childNodes.length;
  for (let id = 1; id <= 500; id += 1) {
    open.set(id);
    open.set(null);
  }
  const kept = add.mock.calls.length - remove.mock.calls.length;
  expect({ living, kept, nodes: place.childNodes.length }).toEqual({ living: 0, kept: 0, nodes });
});
