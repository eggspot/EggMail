import { afterEach, describe, expect, it, vi } from 'vitest';
import { Show, action, lazy, loaded, provideLocation, state } from 'eggmail-ui';
import type { Action, Location } from 'eggmail-ui';
import { clearPage, show } from '../../../web-shared/ui/testing';

afterEach(clearPage);

describe('loading', () => {
  it('starts again when what it asked for changes, and stops the request before', async () => {
    const id = state(1);
    const signals: AbortSignal[] = [];
    const place = show(() => {
      const mail = loaded((signal) => {
        signals.push(signal);
        return Promise.resolve(`mail ${id()}`);
      });
      return <p>{() => mail.data() ?? 'waiting'}</p>;
    });
    expect(place.textContent).toBe('waiting');
    await vi.waitFor(() => expect(place.textContent).toBe('mail 1'));
    id.set(2);
    expect(signals.map((signal) => signal.aborted)).toEqual([true, false]);
    await vi.waitFor(() => expect(place.textContent).toBe('mail 2'));
  });

  it('ends with the part that asked', () => {
    const isOpen = state(true);
    let signal: AbortSignal | undefined;
    const Part = () => {
      loaded((given) => {
        signal = given;
        return new Promise(() => {});
      });
      return 'part';
    };
    show(() => <Show when={isOpen}>{() => <Part />}</Show>);
    isOpen.set(false);
    expect(signal?.aborted).toBe(true);
  });
});

it('an action says that it runs and what went wrong', async () => {
  const started: Action<[], never>[] = [];
  show(() => {
    const saving = action((): Promise<never> => Promise.reject(new Error('refused')));
    started.push(saving);
    return () => (saving.isBusy() ? 'busy' : String(saving.error() ?? 'idle'));
  });
  const running = started[0]?.run();
  expect(document.body.textContent).toBe('busy');
  await running;
  expect(document.body.textContent).toBe('Error: refused');
});

describe('the address', () => {
  function open(): Location {
    let location: Location | undefined;
    show(() => {
      location = provideLocation((path) => path.startsWith('/mail'));
      return [
        <a id="ours" href="/mail/settings/general?from=menu">
          <b id="inside">Settings</b>
        </a>,
        <a id="other" href="/admin">Dashboard</a>,
        <a id="new" href="/mail/x" target="_blank">New</a>,
      ];
    });
    return location as Location;
  }
  const click = (id: string, init: MouseEventInit = {}) => {
    const event = new MouseEvent('click', { bubbles: true, cancelable: true, composed: true, ...init });
    window.addEventListener('click', (seen) => seen.preventDefault(), { once: true, capture: false });
    document.getElementById(id)?.dispatchEvent(event);
  };

  it('follows a link of ours without loading the page', () => {
    const { path, query } = open();
    click('inside');
    expect([path(), query().from]).toEqual(['/mail/settings/general', 'menu']);
  });

  it('leaves other links and other tabs to the browser', () => {
    const { path } = open();
    const before = path();
    click('other');
    click('new');
    click('ours', { ctrlKey: true });
    expect(path()).toBe(before);
  });

  it('is replaced without a step back when asked', () => {
    const { route, path } = open();
    const steps = window.history.length;
    route('/mail/choose', true);
    expect([path(), window.history.length]).toEqual(['/mail/choose', steps]);
  });
});

it('a page loaded when it is needed is drawn once, whatever it reads', async () => {
  const count = state(1);
  const drawn = vi.fn();
  const Page = () => {
    drawn(count());
    return <p>{count}</p>;
  };
  const Lazy = lazy(() => Promise.resolve({ default: Page }), () => 'waiting', String);
  const place = show(() => <Lazy />);
  expect(place.textContent).toBe('waiting');
  await vi.waitFor(() => expect(place.textContent).toBe('1'));
  count.set(2);
  expect(place.textContent).toBe('2');
  expect(drawn).toHaveBeenCalledOnce();
});
