import { afterEach, describe, expect, it, vi } from 'vitest';
import { fireEvent, screen, waitFor } from '@testing-library/dom';
import { state } from 'eggmail-ui';
import { show } from 'eggmail-ui/testing';
import { ErrorBoundary } from '../src/components/ErrorBoundary';
import type { Page } from '../src/api/types';
import { cooldown, loadedPages, poll } from '../src/lib/hooks';

afterEach(() => {
  vi.useRealTimers();
});

describe('loadedPages', () => {
  const PAGES: Record<string, Page<string>> = {
    first: { items: ['a', 'b'], next_cursor: 'second' },
    second: { items: ['c'], next_cursor: 'third' },
    third: { items: ['d'], next_cursor: null },
  };

  function List({ load }: { load: (cursor?: string) => Promise<Page<string>> }) {
    const { items, hasMore, more, reload } = loadedPages(load);
    return (
      <div>
        <p data-testid="items">{() => items()?.join('') ?? 'none'}</p>
        <p data-testid="error">{() => (more.error() ? 'failed' : 'fine')}</p>
        {() => hasMore() && <button onClick={() => void more.run()}>more</button>}
        <button onClick={reload}>reload</button>
      </div>
    );
  }
  const shows = (text: string) => waitFor(() => expect(screen.getByTestId('items').textContent).toBe(text));

  it('adds each page to the ones before it until there is no more', async () => {
    show(() => <List load={async (cursor = 'first') => PAGES[cursor]} />);
    await shows('ab');
    fireEvent.click(screen.getByText('more'));
    await shows('abc');
    fireEvent.click(screen.getByText('more'));
    await shows('abcd');
    expect(screen.queryByText('more')).toBeNull();
  });

  it('starts again with the first page after a reload that brings something new, or another filter', async () => {
    const filter = state('x');
    let newest = 'a';
    const load = async (cursor = 'first') => {
      const wanted = filter();
      const page = PAGES[cursor];
      return cursor === 'first' ? { ...page, items: [newest, 'b', ...(wanted === 'y' ? ['!'] : [])] } : page;
    };
    show(() => <List load={load} />);
    await shows('ab');
    fireEvent.click(screen.getByText('more'));
    await shows('abc');
    newest = 'z';
    fireEvent.click(screen.getByText('reload'));
    await shows('zb');
    fireEvent.click(screen.getByText('more'));
    await shows('zbc');
    filter.set('y');
    await shows('zb!');
  });

  it('keeps what is shown when the next page fails', async () => {
    const load = async (cursor = 'first') => {
      if (cursor !== 'first') throw new Error('offline');
      return PAGES.first;
    };
    show(() => <List load={load} />);
    await shows('ab');
    fireEvent.click(screen.getByText('more'));
    await waitFor(() => expect(screen.getByTestId('error').textContent).toBe('failed'));
    expect(screen.getByTestId('items').textContent).toBe('ab');
    expect(screen.getByText('more')).toBeTruthy();
  });
});

describe('cooldown', () => {
  it('counts down in whole seconds and returns to zero', async () => {
    vi.useFakeTimers();
    function Host() {
      const { remaining, start } = cooldown();
      return (
        <div>
          <button onClick={() => start(3)}>go</button>
          <p data-testid="r">{remaining}</p>
        </div>
      );
    }
    show(() => <Host />);
    const remaining = () => screen.getByTestId('r').textContent;
    expect(remaining()).toBe('0');
    fireEvent.click(screen.getByText('go'));
    expect(remaining()).toBe('3');
    await vi.advanceTimersByTimeAsync(1100);
    expect(remaining()).toBe('2');
    await vi.advanceTimersByTimeAsync(2500);
    expect(remaining()).toBe('0');
  });
});

describe('poll', () => {
  function Host({ callback, isOn }: { callback: () => boolean | Promise<boolean>; isOn?: () => boolean }) {
    poll(callback, 1000, isOn);
    return <p>poll</p>;
  }

  it('asks until the callback returns false', async () => {
    vi.useFakeTimers();
    const callback = vi.fn().mockResolvedValueOnce(true).mockResolvedValueOnce(false).mockResolvedValue(true);
    show(() => <Host callback={callback} />);
    await vi.advanceTimersByTimeAsync(5500);
    expect(callback).toHaveBeenCalledTimes(2);
  });

  it('asks only while it is on', async () => {
    vi.useFakeTimers();
    const callback = vi.fn().mockReturnValue(true);
    const isOn = state(false);
    show(() => <Host callback={callback} isOn={isOn} />);
    await vi.advanceTimersByTimeAsync(3000);
    expect(callback).not.toHaveBeenCalled();
    isOn.set(true);
    await vi.advanceTimersByTimeAsync(2500);
    expect(callback).toHaveBeenCalledTimes(2);
    isOn.set(false);
    await vi.advanceTimersByTimeAsync(3000);
    expect(callback).toHaveBeenCalledTimes(2);
  });
});

describe('ErrorBoundary', () => {
  it('shows a message instead of a blank page and tries again when asked', () => {
    vi.spyOn(console, 'error').mockImplementation(() => {});
    let explodes = true;
    function Bomb() {
      if (explodes) throw new Error('kaput');
      return <p>recovered</p>;
    }
    show(() => <ErrorBoundary>{() => <Bomb />}</ErrorBoundary>);
    expect(screen.getByRole('alert').textContent).toContain('This page crashed');
    expect(screen.getByRole('alert').textContent).toContain('kaput');
    explodes = false;
    fireEvent.click(screen.getByRole('button', { name: 'Try again' }));
    expect(screen.getByText('recovered')).toBeTruthy();
  });
});
