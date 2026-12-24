import { Each } from './flow';
import type { Child } from './elements';
import { createElement } from './elements';
import { onEnd } from './scope';
import { batch, derived, effect, onShown, state, untracked } from './state';
import type { Live } from './state';

const BLOCK = 25;
const BLOCKS_AROUND = 1;
const FIRST_GUESS = 80;

export interface WindowedHandle {
  reveal: (key: string | number) => void;
}

interface WindowedProps<T> {
  of: Live<readonly T[]>;
  by: (item: T) => string | number;
  scroller: () => HTMLElement | null;
  gap: string;
  handle?: (handle: WindowedHandle) => void;
  children: (item: Live<T>, index: Live<number>) => Child;
}

export function WindowedEach<T>({ of, by, scroller, gap, handle, children }: WindowedProps<T>): Child {
  const rowHeight = state(FIRST_GUESS);
  const view = state({ top: 0, height: 0 });
  const before = createElement(gap, { class: 'windowed-gap', 'aria-hidden': true }) as HTMLElement;
  const after = createElement(gap, { class: 'windowed-gap', 'aria-hidden': true }) as HTMLElement;

  const first = derived(() => {
    const block = Math.floor(view().top / (rowHeight() * BLOCK)) - BLOCKS_AROUND;
    const last = Math.max(0, Math.ceil(of().length / BLOCK) - 1);
    return Math.min(Math.max(0, block), last) * BLOCK;
  });
  const end = derived(() => {
    const { top, height } = view();
    const block = Math.ceil((top + height) / (rowHeight() * BLOCK)) + BLOCKS_AROUND;
    return Math.max(first() + BLOCK, block * BLOCK);
  });
  const drawn = derived(() => of().slice(first(), end()));

  effect(() => setHeight(before, first() * rowHeight()));
  effect(() => setHeight(after, Math.max(0, of().length - end()) * rowHeight()));

  onShown(() => {
    const box = scroller();
    if (!box) return;
    let frame = 0;
    const look = () => {
      frame = 0;
      const top = box.getBoundingClientRect().top - before.getBoundingClientRect().top;
      const height = after.getBoundingClientRect().top - before.getBoundingClientRect().bottom;
      const count = untracked(drawn).length;
      batch(() => {
        if (height > 0 && count > 0) rowHeight.set(Math.round((height / count) * 10) / 10);
        view.set({ top: Math.max(0, top), height: box.clientHeight });
      });
    };
    const lookSoon = () => {
      frame ||= requestAnimationFrame(look);
    };
    const sizes = typeof ResizeObserver === 'undefined' ? null : new ResizeObserver(lookSoon);
    sizes?.observe(box);
    box.addEventListener('scroll', lookSoon, { passive: true });
    look();
    onEnd(() => {
      sizes?.disconnect();
      box.removeEventListener('scroll', lookSoon);
      if (frame) cancelAnimationFrame(frame);
    });
  });

  handle?.({
    reveal(key) {
      const box = scroller();
      const index = untracked(of).findIndex((item) => by(item) === key);
      if (!box || index < 0) return;
      const row = untracked(rowHeight);
      const start = before.getBoundingClientRect().top - box.getBoundingClientRect().top + box.scrollTop + index * row;
      if (start < box.scrollTop) box.scrollTop = start;
      else if (start + row > box.scrollTop + box.clientHeight) box.scrollTop = start + row - box.clientHeight;
    },
  });

  const row = (item: Live<T>, index: Live<number>) => children(item, () => first() + index());
  return [before, Each({ of: drawn, by, children: row }), after];
}

function setHeight(element: HTMLElement, height: number): void {
  element.hidden = height === 0;
  element.style.height = `${height}px`;
}
