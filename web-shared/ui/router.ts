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

export interface InnerPages {
  start: string;
  root: HTMLElement | ShadowRoot;
  onDownload: (address: string) => void;
  onMove: (url: string) => void;
  onReady: (route: (url: string) => void) => void;
}

export function provideInnerLocation(isOurs: (path: string) => boolean, pages: InnerPages): Location {
  const visited = [pages.start];
  const url = state(pages.start);
  const move = (wanted: string) => {
    url.set(wanted);
    pages.onMove(wanted);
  };
  const { origin } = window.location;
  const route = (wanted: string, isReplacing = false) => {
    const target = new URL(wanted, new URL(untracked(url), origin));
    const address = target.pathname + target.search;
    if (isReplacing) visited.pop();
    if (isReplacing || address !== visited.at(-1)) visited.push(address);
    move(address);
  };
  const back = () => {
    if (visited.length < 2) return;
    visited.pop();
    move(visited.at(-1) ?? pages.start);
  };
  const onClick = (event: Event) => {
    if (!(event instanceof MouseEvent)) return;
    const link = event.composedPath().find((target): target is HTMLAnchorElement => target instanceof HTMLAnchorElement);
    if (link?.hasAttribute('download') && !link.href.startsWith('blob:')) {
      event.preventDefault();
      pages.onDownload(link.href);
      return;
    }
    const followed = linkToFollow(event);
    if (!followed || !isOurs(followed.pathname)) return;
    event.preventDefault();
    route(followed.href);
  };
  pages.root.addEventListener('click', onClick);
  pages.onReady(route);
  onEnd(() => pages.root.removeEventListener('click', onClick));
  return provided(url, route, back);
}

function provided(url: Live<string>, route: Location['route'], back: () => void): Location {
  const parsed = derived(() => new URL(url(), window.location.origin));
  const path = derived(() => parsed().pathname);
  const query = derived(() => Object.fromEntries(parsed().searchParams));
  const location: Location = { url, path, query, route, back };
  LocationContext.provide(location);
  return location;
}

export function provideLocation(isOurs: (path: string) => boolean): Location {
  const read = () => window.location.pathname + window.location.search;
  const url = state(read());
  const route = (wanted: string, isReplacing = false) => {
    const target = new URL(wanted, window.location.href);
    const address = target.pathname + target.search + target.hash;
    if (isReplacing) window.history.replaceState(null, '', address);
    else if (address !== window.location.pathname + window.location.search + window.location.hash)
      window.history.pushState(null, '', address);
    url.set(read());
  };
  const onClick = (event: MouseEvent) => {
    const link = linkToFollow(event);
    if (!link || !isOurs(link.pathname)) return;
    event.preventDefault();
    route(link.href);
  };
  const onMove = () => url.set(read());
  window.addEventListener('click', onClick);
  window.addEventListener('popstate', onMove);
  onEnd(() => {
    window.removeEventListener('click', onClick);
    window.removeEventListener('popstate', onMove);
  });
  return provided(url, route, () => window.history.back());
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
