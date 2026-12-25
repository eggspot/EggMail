import { effect, mount } from 'eggmail-ui';
import { saveFile, useServer } from '../../../web-shared/client';
import { embedIn } from '../../../web-shared/surroundings';
import { Webmail } from '../../../webmail/src/app';
import { LANGUAGES } from '../../../webmail/src/i18n';
import type { Language } from '../../../webmail/src/i18n';
import { CALENDAR_PATH, CONTACTS_PATH, START_PATH, mailPath, settingsPath } from '../../../webmail/src/lib/places';
import { createApp } from '../../../webmail/src/state/app';
import { icons, lightStyles, styles } from 'virtual:eggmail-looks';
import { styleOf } from './theme';
import type { MailTheme } from './theme';

export type { MailTheme, ThemeColors } from './theme';

export type Part = 'mail' | 'calendar' | 'contacts';

export type Place =
  | { page: Part | 'settings' }
  | { page: 'mail'; mailboxId: string; messageThreadId?: string };

export interface MailMessage {
  id: string;
  threadId: string;
  subject: string | null;
  from: { name?: string; address: string } | null;
  receivedAt: string;
  attachmentCount: number;
}

export interface MailAction {
  id: string;
  title: string;
  isShown?: (message: MailMessage) => boolean;
  run: (mailboxId: string, message: MailMessage) => void;
}

export interface MailOptions {
  server: string;
  person: { id: string; name: string };
  getToken: (isRefused: boolean) => Promise<string>;
  theme?: MailTheme;
  mode?: 'system' | 'light' | 'dark';
  language?: Language;
  parts?: Part[];
  start?: Place;
  actions?: MailAction[];
  onUnreadCount?: (count: number) => void;
  onPlace?: (address: string) => void;
}

export interface MountedMail {
  open: (place: Place) => void;
  compose: (message: { to?: string; subject?: string; body?: string }) => void;
  setTheme: (theme: MailTheme) => void;
  setMode: (mode: 'system' | 'light' | 'dark') => void;
  unmount: () => void;
}

const ALL_PARTS: Part[] = ['mail', 'calendar', 'contacts'];
let mounted: Element | null = null;

function addressOf(place: Place): string {
  if ('mailboxId' in place) return mailPath(place.mailboxId, 'inbox', place.messageThreadId);
  switch (place.page) {
    case 'calendar':
      return CALENDAR_PATH;
    case 'contacts':
      return CONTACTS_PATH;
    case 'settings':
      return settingsPath('general');
    default:
      return START_PATH;
  }
}

function styleElement(content: string): HTMLStyleElement {
  const style = document.createElement('style');
  style.textContent = content;
  return style;
}

export function mountMail(element: HTMLElement, options: MailOptions): MountedMail {
  if (mounted) throw new Error('EggMail is shown on this page already. Unmount it first.');
  const { server, person, getToken, theme, mode = 'system', language, parts = ALL_PARTS, actions = [] } = options;
  const host = document.createElement('div');
  host.className = 'eggmail-host';
  host.dataset.parts = parts.join(' ');
  const root = host.attachShadow({ mode: 'open' });
  const looks = styleElement(theme ? styleOf(theme) : '');
  const page = document.createElement('div');
  page.className = 'eggmail';
  const sprite = document.createElement('div');
  sprite.hidden = true;
  sprite.innerHTML = icons;
  root.append(styleElement(styles), looks, sprite, page);
  const outside = styleElement(lightStyles);
  document.head.append(outside);
  element.replaceChildren(host);
  mounted = host;

  const leaveServer = useServer(server, getToken);
  const leaveSurroundings = embedIn(host, root);
  const app = createApp({ visitor: person, actions });
  if (language && language in LANGUAGES) app.language.choose(language);
  const setMode = (wanted: 'system' | 'light' | 'dark') => app.theme.choose(wanted);
  setMode(mode);
  let unread = -1;
  const countUnread = () => {
    const count = app.store.mailboxes.reduce((sum, mailbox) => sum + mailbox.unseenCount, 0);
    if (count === unread) return;
    unread = count;
    options.onUnreadCount?.(count);
  };
  let route: (address: string) => void = () => undefined;
  const pages = {
    start: addressOf(options.start ?? { page: parts[0] ?? 'mail' }),
    root,
    onDownload: (address: string) => void saveFile(address).catch(() => undefined),
    onMove: (address: string) => options.onPlace?.(address),
    onReady: (move: (address: string) => void) => {
      route = move;
    },
  };
  const stop = mount(page, () => {
    effect(() => {
      app.store.follow();
      countUnread();
    });
    return Webmail({ app, pages });
  });
  return {
    open: (place) => route(addressOf(place)),
    compose: ({ to = '', subject = '', body = '' }) => {
      const link = `mailto:${encodeURIComponent(to)}?${new URLSearchParams({ subject, body }).toString().replaceAll('+', '%20')}`;
      route(`${START_PATH}?compose=${encodeURIComponent(link)}`);
    },
    setTheme: (wanted) => {
      looks.textContent = styleOf(wanted);
    },
    setMode,
    unmount: () => {
      stop();
      leaveSurroundings();
      leaveServer();
      outside.remove();
      host.remove();
      mounted = null;
    },
  };
}
