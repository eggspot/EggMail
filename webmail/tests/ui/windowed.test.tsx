import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { WindowedEach, state } from 'eggmail-ui';
import type { WindowedHandle } from 'eggmail-ui';
import { clearPage, show } from '../../../web-shared/ui/testing';

const ROW = 80;
const SCREEN = 800;

beforeEach(() => {
  vi.stubGlobal('requestAnimationFrame', (work: () => void) => {
    work();
    return 0;
  });
  vi.spyOn(HTMLElement.prototype, 'clientHeight', 'get').mockReturnValue(SCREEN);
  vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockImplementation(function rect(this: HTMLElement) {
    const list = this.closest('ul') ?? this;
    const heights = [...list.children].map((child) => heightOf(child as HTMLElement));
    const index = [...list.children].indexOf(this);
    const top = this === list ? 0 : heights.slice(0, index).reduce((sum, height) => sum + height, 0) - list.scrollTop;
    return new DOMRect(0, top, 0, this === list ? SCREEN : heightOf(this));
  });
});

afterEach(clearPage);

const heightOf = (element: HTMLElement) =>
  element.className === 'windowed-gap' ? (element.hidden ? 0 : Number.parseFloat(element.style.height)) : ROW;

function list(count: number) {
  const items = state(Array.from({ length: count }, (_, id) => id));
  let handle: WindowedHandle | undefined;
  let box: HTMLElement | null = null;
  const place = show(() => (
    <ul
      ref={(element) => {
        box = element;
      }}
    >
      <WindowedEach of={items} by={(id) => id} gap="li" scroller={() => box} handle={(made) => (handle = made)}>
        {(id) => <li data-row={id}>{id}</li>}
      </WindowedEach>
    </ul>
  ));
  const element = place.firstElementChild as HTMLElement;
  const rows = () => [...element.querySelectorAll('[data-row]')].map((row) => Number(row.textContent));
  const scrollTo = (top: number) => {
    element.scrollTop = top;
    element.dispatchEvent(new Event('scroll'));
  };
  return { items, element, rows, scrollTo, reveal: (id: number) => handle?.reveal(id) };
}

it('a list of ten thousand holds only the rows near the screen', () => {
  const { element, rows, scrollTo } = list(10_000);
  expect(rows()[0]).toBe(0);
  expect(rows().length).toBeLessThanOrEqual(75);
  scrollTo(5_000 * ROW);
  expect(rows()).toContain(5_000);
  expect(rows()).toContain(5_009);
  expect(rows().length).toBeLessThanOrEqual(100);
  const whole = [...element.children].reduce((sum, child) => sum + heightOf(child as HTMLElement), 0);
  expect(whole).toBe(10_000 * ROW);
});

it('a short list is there as a whole', () => {
  expect(list(12).rows()).toHaveLength(12);
});

it('new mail at the top keeps the rows that are shown', () => {
  const { items, element, rows } = list(30);
  const known = element.querySelector('[data-row="0"]');
  items.update((before) => [-1, ...before]);
  expect(rows()[0]).toBe(-1);
  expect(element.querySelector('[data-row="0"]')).toBe(known);
});

it('a row far away can be brought to the screen', () => {
  const { element, reveal } = list(1_000);
  reveal(900);
  expect(element.scrollTop).toBe(901 * ROW - SCREEN);
});
