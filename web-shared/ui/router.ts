import type { Child, Component } from './elements';
import { createContext, onEnd } from './scope';
import { batch, derived, onShown, state, untracked } from './state';
import type { Live } from './state';

export interface Location {
  url: Live<string>;
  path: Live<string>;
  query: Live<Readonly<Record<string, string>>>;
  route: (url: string, isReplacing?: boolean) => void;
  back: () => void;
}

const LocationContext = createContext<Location>('The location');

export const useLocation = LocationContext.use;

export function provideLocation(isOurs: (path: string) => boolean): Location {
  const read = () => window.location.pathname + window.location.search;
  const url = state(read());
  const parsed = derived(() => new URL(url(), window.location.origin));
  const location: Location = {
    url,
    path: derived(() => parsed().pathname),
    query: derived(() => Object.fromEntries(parsed().searchParams)),
    route(wanted, isReplacing = false) {
      const target = new URL(wanted, window.location.href);
      const address = target.pathname + target.search + target.hash;
      if (isReplacing) window.history.replaceState(null, '', address);
      else if (address !== window.location.pathname + window.location.search + window.location.hash)
        window.history.pushState(null, '', address);
      url.set(read());
    },
    back: () => window.history.back(),
  };
  const onClick = (event: MouseEvent) => {
    const link = linkToFollow(event);
    if (!link || !isOurs(link.pathname)) return;
    event.preventDefault();
    location.route(link.href);
  };
  const onMove = () => url.set(read());
  window.addEventListener('click', onClick);
  window.addEventListener('popstate', onMove);
  onEnd(() => {
    window.removeEventListener('click', onClick);
    window.removeEventListener('popstate', onMove);
  });
  LocationContext.provide(location);
  return location;
}

function linkToFollow(event: MouseEvent): HTMLAnchorElement | null {
  if (event.defaultPrevented || event.button || event.ctrlKey || event.metaKey || event.altKey || event.shiftKey) return null;
  const from = event.composedPath().find((target): target is HTMLAnchorElement => target instanceof HTMLAnchorElement);
  if (!from?.href || from.hasAttribute('download') || from.origin !== window.location.origin) return null;
  if (from.target && from.target !== '_self') return null;
  const isPlaceInPage = from.getAttribute('href')?.startsWith('#');
  return isPlaceInPage ? null : from;
}

type Module<P> = { default: Component<P> };

export function lazy<P>(load: () => Promise<Module<P>>, waiting: () => Child, failed: (error: unknown) => Child): Component<P> {
  let known: Component<P> | null = null;
  return (props) => {
    if (known) return known(props);
    const page = state<Component<P> | null>(null);
    const problem = state<unknown>(undefined);
    let isShown = true;
    onEnd(() => {
      isShown = false;
    });
    load().then(
      (module) => {
        known = module.default;
        if (isShown) batch(() => page.set(module.default));
      },
      (error: unknown) => {
        if (isShown) problem.set(error);
      },
    );
    return () => {
      const [draw, error] = [page(), problem()];
      return untracked(() => {
        if (error !== undefined) return failed(error);
        return draw ? draw(props) : waiting();
      });
    };
  };
}

export function focusWhenShown(element: () => HTMLElement | null | undefined): void {
  onShown(() => element()?.focus());
}
