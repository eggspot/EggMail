import { useEffect, useLayoutEffect, useRef, useState } from 'preact/hooks';
import { useVersion } from '../lib/observable';
import { COMPOSE_PATH } from '../lib/sanitize';
import { forwardKey } from '../lib/shortcuts';
import { useApp } from '../state/app';

const PAGES = `${import.meta.env.BASE_URL}frames/`;
const SMALLEST_SCALE = 0.45;

const BASE_STYLE = `
html { overflow: hidden; }
body { display: flow-root; margin: 0; overflow-x: auto; font: 15px/1.6 system-ui, -apple-system, 'Segoe UI', Roboto, sans-serif; overflow-wrap: anywhere; }
body > div > :first-child { margin-top: 0; }
body > div > :last-child { margin-bottom: 0; }
img { max-width: 100%; }
img[data-cid]:not([src]) { visibility: hidden; }
pre { white-space: pre-wrap; }
blockquote { margin: 0 0 12px; padding-left: 12px; border-left: 3px solid var(--line, #cfc8b8); }
details > summary { display: inline-block; margin: 8px 0; padding: 0 10px; border-radius: 9px; background: var(--well, #ece8de); color: var(--quiet, #46423a); line-height: 18px; cursor: pointer; list-style: none; }
details > summary::-webkit-details-marker { display: none; }
.eggmail-blocked-image { display: inline-flex; align-items: center; justify-content: center; box-sizing: border-box; min-width: 120px; max-width: 100%; min-height: 56px; padding: 8px 12px; border: 1px dashed #8c8473; border-radius: 10px; background: #f3efe6; color: #5e594f; font: 13px/1.5 system-ui, sans-serif; }
@media (max-width: 760px) { body { font-size: 16px; } }
`;

const THEMED = ['--text', '--accent', '--border', '--surface-2', '--muted'] as const;

function themeStyle(): string {
  const style = getComputedStyle(document.documentElement);
  const [text, accent, line, well, quiet] = THEMED.map((name) => style.getPropertyValue(name).trim());
  const scheme = style.colorScheme === 'dark' ? 'dark' : 'light';
  return `:root { color-scheme: ${scheme}; --line: ${line}; --well: ${well}; --quiet: ${quiet}; } body { color: ${text}; } a { color: ${accent}; } .eggmail-blocked-image { background: ${well}; color: ${quiet}; border-color: ${quiet}; }`;
}

interface MessageFrameProps {
  html: string;
  title: string;
  hasOwnColors: boolean;
  showsRemoteImages: boolean;
  imageAddresses: Map<string, string>;
  onCompose: (link: string) => void;
}

export function MessageFrame({ html, title, hasOwnColors, showsRemoteImages, imageAddresses, onCompose }: MessageFrameProps) {
  const { theme } = useApp();
  const themeRound = useVersion(theme);
  const frame = useRef<HTMLIFrameElement>(null);
  const [opened, setOpened] = useState<Document | null>(null);
  const compose = useRef(onCompose);
  compose.current = onCompose;
  const page = `${PAGES}${showsRemoteImages ? 'message-with-images' : 'message'}.html`;

  useLayoutEffect(() => {
    if (!opened) return;
    const base = opened.createElement('style');
    base.textContent = BASE_STYLE;
    const colors = opened.createElement('style');
    colors.dataset.theme = '';
    opened.head.append(base, colors);
    const onClick = (event: MouseEvent) => followLink(event, opened, compose.current);
    const onKey = (event: KeyboardEvent) => forwardKey(event);
    opened.addEventListener('click', onClick);
    opened.addEventListener('keydown', onKey);
    return () => {
      base.remove();
      colors.remove();
      opened.removeEventListener('click', onClick);
      opened.removeEventListener('keydown', onKey);
    };
  }, [opened]);

  useLayoutEffect(() => {
    const colors = opened?.querySelector<HTMLStyleElement>('style[data-theme]');
    if (colors) colors.textContent = hasOwnColors ? ':root { color-scheme: light; }' : themeStyle();
  }, [opened, hasOwnColors, themeRound]);

  useLayoutEffect(() => {
    const shown = frame.current;
    if (!opened || !shown) return;
    opened.body.innerHTML = html;
    let width = 0;
    const fit = () => {
      if (shown.clientWidth !== width) {
        width = shown.clientWidth;
        scaleToWidth(opened.body, width);
      }
      shown.setAttribute('height', String(Math.ceil(opened.body.offsetHeight)));
    };
    fit();
    if (!('ResizeObserver' in window)) return;
    const watcher = new ResizeObserver(fit);
    watcher.observe(opened.body);
    watcher.observe(shown);
    return () => watcher.disconnect();
  }, [opened, html]);

  useEffect(() => {
    for (const image of opened?.querySelectorAll<HTMLImageElement>('img[data-cid]') ?? []) {
      const address = imageAddresses.get(image.dataset.cid ?? '');
      if (address && image.src !== address) image.src = address;
    }
  }, [opened, html, imageAddresses]);

  return (
    <iframe
      key={page}
      ref={frame}
      class={`mail-frame${hasOwnColors ? ' has-own-colors' : ''}`}
      title={title}
      src={page}
      sandbox="allow-same-origin allow-popups allow-popups-to-escape-sandbox"
      height="60"
      onLoad={(event) => setOpened(event.currentTarget.contentDocument)}
    />
  );
}

function scaleToWidth(body: HTMLElement, width: number): void {
  const sheet = body.lastElementChild;
  if (!(sheet && 'style' in sheet)) return;
  const { style } = sheet as HTMLElement;
  style.setProperty('zoom', '1');
  const wanted = sheet.scrollWidth;
  if (width > 0 && wanted > width + 1) style.setProperty('zoom', String(Math.max(SMALLEST_SCALE, width / wanted)));
}

function followLink(event: MouseEvent, opened: Document, compose: (link: string) => void): void {
  const target = event.target as Element | null;
  const address = target?.closest?.('a, area')?.getAttribute('href') ?? '';
  if (address.startsWith(COMPOSE_PATH)) {
    event.preventDefault();
    compose(decodeURIComponent(address.slice(COMPOSE_PATH.length)));
  } else if (address.startsWith('#')) {
    event.preventDefault();
    const name = decodeURIComponent(address.slice(1));
    const place = name && (opened.getElementById(name) ?? opened.getElementsByName(name)[0]);
    if (place) place.scrollIntoView();
  }
}
