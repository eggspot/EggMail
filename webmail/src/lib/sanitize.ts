import createDOMPurify from 'dompurify';
import type { Config, DOMPurify, WindowLike } from 'dompurify';
import { cleanRoom } from './cleanRoom';

export const QUOTE_CLASS = 'eggmail-quote';
export const SIGNATURE_CLASS = 'eggmail-signature';
export const COMPOSE_PATH = '/mail/?compose=';

const NEVER_IN_MAIL = [
  'form', 'input', 'button', 'select', 'option', 'textarea', 'iframe', 'frame', 'frameset', 'object', 'embed', 'applet',
  'link', 'meta', 'base', 'script', 'noscript', 'template', 'audio', 'video', 'source', 'track', 'dialog', 'svg', 'math',
  'portal', 'marquee',
];
const NEVER_ON_ELEMENTS = [
  'srcset', 'action', 'formaction', 'ping', 'autofocus', 'tabindex', 'accesskey', 'contenteditable', 'popover',
  'popovertarget', 'usemap', 'is', 'slot', 'part',
];
const MAIL_ADDRESSES = /^(?:https?:|\/\/|#|mailto:|tel:|cid:|blob:|data:image\/(?:png|gif|jpe?g|webp);base64,)/i;
const PLAIN_VALUES = /^(?:(?:https?|mailto|tel|cid|blob):|[^a-z]|[a-z+.-]+(?:[^a-z+.:-]|$))/i;
const HOLDING_ADDRESSES = new Set(['href', 'src', 'background', 'cite', 'longdesc', 'poster', 'data', 'xlink:href']);
const IGNORED_IN_ADDRESSES = /[\s\p{Cc}]/gu;
const QUOTES = `.${QUOTE_CLASS}, .gmail_quote, .gmail_quote_container, .yahoo_quoted, blockquote[type='cite']`;
const REMOTE = /^(?:https?:|\/\/)/i;
const STYLE_IMPORT = /@import\s*(?:url\s*\([^)]*\)|"[^"]*"|'[^']*')?[^;]*;?/gi;
const REMOTE_STYLE = /url\s*\(\s*(['"]?)\s*(?!data:|blob:|#)[^)]*\)/gi;
const BACKGROUND = /(?:^|[;{\s])background(?:-color)?\s*:\s*(?!\s*(?:none|transparent|inherit|initial))/i;
const TEXT_COLOR = /(?:^|[;{\s])color\s*:/i;

const DISPLAYED: Config = {
  WHOLE_DOCUMENT: true,
  FORBID_TAGS: NEVER_IN_MAIL,
  FORBID_ATTR: NEVER_ON_ELEMENTS,
  ALLOW_DATA_ATTR: false,
  ALLOW_ARIA_ATTR: false,
  ALLOW_UNKNOWN_PROTOCOLS: false,
  ALLOWED_URI_REGEXP: PLAIN_VALUES,
  ADD_ATTR: ['target', 'background', 'bgcolor'],
  ADD_TAGS: ['style'],
};

const EDITED: Config = {
  ALLOWED_TAGS: [
    'a', 'b', 'strong', 'i', 'em', 'u', 's', 'del', 'strike', 'sub', 'sup', 'code', 'pre', 'br', 'div', 'p', 'span', 'blockquote',
    'ul', 'ol', 'li', 'img', 'h1', 'h2', 'h3', 'h4', 'h5', 'h6', 'hr', 'table', 'thead', 'tbody', 'tfoot', 'tr', 'td', 'th',
  ],
  ALLOWED_ATTR: ['href', 'src', 'alt', 'width', 'height', 'colspan', 'rowspan', 'class', 'dir', 'start', 'data-cid'],
  ALLOWED_URI_REGEXP: PLAIN_VALUES,
  RETURN_DOM_FRAGMENT: true,
};

export interface CleanMail {
  html: string;
  hasOwnColors: boolean;
  blockedImages: number;
  inlineImages: string[];
}

export interface CleaningOptions {
  allowRemoteImages: boolean;
  blockedLabel: (fileName: string) => string;
}

function purifierIn(room: Window): DOMPurify {
  const purifier = createDOMPurify(room as unknown as WindowLike);
  purifier.addHook('uponSanitizeAttribute', (_element, attribute) => {
    if (!HOLDING_ADDRESSES.has(attribute.attrName)) return;
    attribute.keepAttr = MAIL_ADDRESSES.test(attribute.attrValue.replace(IGNORED_IN_ADDRESSES, ''));
  });
  return purifier;
}

function fileNameIn(address: string): string {
  try {
    const path = new URL(address, 'https://mail.invalid').pathname;
    return decodeURIComponent(path.slice(path.lastIndexOf('/') + 1)).slice(0, 60);
  } catch {
    return '';
  }
}

function isRemote(address: string): boolean {
  return REMOTE.test(address.replace(IGNORED_IN_ADDRESSES, ''));
}

function isTrackingPixel(image: Element): boolean {
  const sizes = [image.getAttribute('width'), image.getAttribute('height')];
  return sizes.some((size) => size !== null && Number.parseInt(size, 10) <= 2);
}

function blockImage(image: Element, label: (fileName: string) => string): void {
  const address = image.getAttribute('src') ?? '';
  image.removeAttribute('src');
  if (isTrackingPixel(image)) return image.remove();
  const placeholder = image.ownerDocument.createElement('span');
  placeholder.className = 'eggmail-blocked-image';
  placeholder.textContent = image.getAttribute('alt')?.trim() || label(fileNameIn(address));
  image.replaceWith(placeholder);
}

function safeLink(link: Element): void {
  const address = link.getAttribute('href')?.trim() ?? '';
  if (!address || address.startsWith('#')) return;
  if (/^mailto:/i.test(address)) link.setAttribute('href', COMPOSE_PATH + encodeURIComponent(address));
  link.setAttribute('target', '_blank');
  link.setAttribute('rel', 'noopener noreferrer nofollow');
}

function withoutRemoteStyles(css: string): string {
  return css.replace(REMOTE_STYLE, 'none');
}

function choosesColors(body: Element, styles: string): boolean {
  if (body.hasAttribute('bgcolor') || body.querySelector('[bgcolor], [background], font[color]')) return true;
  const inline = [body, ...body.querySelectorAll('[style]')].map((element) => element.getAttribute('style') ?? '');
  return [styles, ...inline].some((style) => BACKGROUND.test(style) || TEXT_COLOR.test(style));
}

function isAfterText(quote: Element, body: Element): boolean {
  const range = body.ownerDocument.createRange();
  range.setStart(body, 0);
  range.setEndBefore(quote);
  return range.toString().trim() !== '';
}

function isLast(quote: Element, body: Element): boolean {
  const range = body.ownerDocument.createRange();
  range.setStartAfter(quote);
  range.setEnd(body, body.childNodes.length);
  return range.toString().trim() === '';
}

function collapseQuote(body: Element): void {
  const quote = body.querySelector(QUOTES);
  if (!quote || !isAfterText(quote, body) || !isLast(quote, body)) return;
  const details = body.ownerDocument.createElement('details');
  const summary = body.ownerDocument.createElement('summary');
  summary.textContent = '•••';
  quote.replaceWith(details);
  details.append(summary, quote);
}

export async function cleanMail(html: string, options: CleaningOptions): Promise<CleanMail> {
  return cleanMailIn(await cleanRoom(), html, options);
}

export function cleanMailIn(room: Window, html: string, { allowRemoteImages, blockedLabel }: CleaningOptions): CleanMail {
  const root = purifierIn(room).sanitize(html, { ...DISPLAYED, RETURN_DOM: true }) as unknown as HTMLElement;
  const body = root.querySelector('body') ?? root;
  for (const style of root.querySelectorAll('style')) style.textContent = style.textContent.replace(STYLE_IMPORT, '');
  let blockedImages = 0;
  const inlineImages = new Set<string>();

  for (const link of root.querySelectorAll('a[href], area[href]')) safeLink(link);
  for (const image of root.querySelectorAll('img')) {
    const address = image.getAttribute('src')?.trim() ?? '';
    if (/^cid:/i.test(address)) {
      const contentId = contentIdOf(address);
      inlineImages.add(contentId);
      image.removeAttribute('src');
      image.setAttribute('data-cid', contentId);
    } else if (isRemote(address) && !allowRemoteImages) {
      if (!isTrackingPixel(image)) blockedImages += 1;
      blockImage(image, blockedLabel);
    }
  }
  for (const element of root.querySelectorAll('[background]')) {
    if (allowRemoteImages || !isRemote(element.getAttribute('background') ?? '')) continue;
    element.removeAttribute('background');
    blockedImages += 1;
  }
  const hasOwnColors = choosesColors(body, [...root.querySelectorAll('style')].map((style) => style.textContent).join('\n'));
  if (!allowRemoteImages) {
    for (const style of root.querySelectorAll('style')) {
      const css = withoutRemoteStyles(style.textContent ?? '');
      if (css !== style.textContent) blockedImages += 1;
      style.textContent = css;
    }
    for (const element of root.querySelectorAll('[style]')) {
      const style = element.getAttributeNode('style');
      const safe = withoutRemoteStyles(style?.value ?? '');
      if (!style || safe === style.value) continue;
      blockedImages += 1;
      style.value = safe;
    }
  }

  collapseQuote(body);
  const styles = [...root.querySelectorAll('head style')].map((style) => style.outerHTML).join('');
  const sheet = body.ownerDocument.createElement('div');
  for (const name of ['style', 'bgcolor', 'background', 'dir', 'class']) {
    const value = body.getAttribute(name);
    if (value !== null) sheet.setAttribute(name, value);
  }
  sheet.append(...body.childNodes);
  return { html: styles + sheet.outerHTML, hasOwnColors, blockedImages, inlineImages: [...inlineImages] };
}

export function contentIdOf(address: string): string {
  const id = address.trim().slice('cid:'.length);
  try {
    return decodeURIComponent(id);
  } catch {
    return id;
  }
}

export async function cleanQuote(html: string): Promise<string> {
  const room = await cleanRoom();
  const root = purifierIn(room).sanitize(html, { ...DISPLAYED, RETURN_DOM: true }) as unknown as HTMLElement;
  const styles = [...root.querySelectorAll('head style')].map((style) => style.outerHTML).join('');
  return styles + (root.querySelector('body') ?? root).innerHTML;
}

export function editableFragment(html: string, room: Window): DocumentFragment {
  const fragment = purifierIn(room).sanitize(html, EDITED) as unknown as DocumentFragment;
  for (const image of fragment.querySelectorAll('img')) {
    if (!/^(?:blob|data|cid):/i.test(image.getAttribute('src') ?? '')) image.remove();
  }
  return document.importNode(fragment, true);
}

export interface SplitDraft {
  html: string;
  quote: string | null;
}

export async function splitDraft(html: string): Promise<SplitDraft> {
  const room = await cleanRoom();
  const root = purifierIn(room).sanitize(html, { ...DISPLAYED, RETURN_DOM: true }) as unknown as HTMLElement;
  const body = root.querySelector('body') ?? root;
  const quote = body.querySelector(`.${QUOTE_CLASS}`);
  const quoted = quote?.innerHTML ?? null;
  quote?.remove();
  return { html: body.innerHTML, quote: quoted };
}
