export type SettingsTab =
  | 'general'
  | 'security'
  | 'signature'
  | 'templates'
  | 'labels'
  | 'rules'
  | 'away'
  | 'senders'
  | 'apps'
  | 'import'
  | 'ai'
  | 'servers';

export type Place =
  | { page: 'start' }
  | { page: 'mail'; mailboxId: string; view: string; threadId: string | null }
  | { page: 'settings'; tab: SettingsTab }
  | { page: 'contacts' }
  | { page: 'calendar' }
  | { page: 'choose' }
  | { page: 'connect-ai' }
  | { page: 'connect-server' };

export const SETTINGS_TABS: SettingsTab[] = [
  'general',
  'security',
  'signature',
  'templates',
  'labels',
  'rules',
  'away',
  'senders',
  'apps',
  'import',
  'ai',
  'servers',
];
export const NEED_OUR_OWN_SIGN_IN: SettingsTab[] = ['security', 'apps', 'import', 'ai', 'servers'];
export const FLAGGED = 'flagged';
export const APPROVALS = 'approvals';
export const SEARCH = 'search';
export const HELD = 'held';
const LABEL = 'label-';

const ROOT = '/mail/';
const ID = /^[0-9a-f]{32}$/;

export function placeOf(path: string): Place {
  const [first, second, third] = path.split('/').filter(Boolean).slice(1).map(decodeURIComponent);
  switch (first) {
    case undefined:
      return { page: 'start' };
    case 'choose':
    case 'contacts':
    case 'calendar':
    case 'connect-ai':
    case 'connect-server':
      return { page: first };
    case 'settings':
      return { page: 'settings', tab: SETTINGS_TABS.find((tab) => tab === second) ?? 'general' };
    default:
      if (!ID.test(first)) return { page: 'start' };
      return { page: 'mail', mailboxId: first, view: second ?? 'inbox', threadId: third && ID.test(third) ? third : null };
  }
}

export function mailPath(mailboxId: string, view = 'inbox', threadId?: string | null, query = ''): string {
  const thread = threadId ? `/${threadId}` : '';
  return `${ROOT}${mailboxId}/${encodeURIComponent(view)}${thread}${query && `?${query}`}`;
}

export const labelView = (labelId: string) => `${LABEL}${labelId}`;

export function labelOfView(view: string): string | null {
  return view.startsWith(LABEL) ? view.slice(LABEL.length) : null;
}

export function settingsPath(tab: SettingsTab): string {
  return `${ROOT}settings/${tab}`;
}

export const START_PATH = ROOT;
export const CHOOSE_PATH = `${ROOT}choose`;
export const CONTACTS_PATH = `${ROOT}contacts`;
export type Book = 'own' | 'company' | (string & {});

export function contactsPath(book: Book, who?: string): string {
  const query = new URLSearchParams({ ...(book === 'own' ? {} : { book }), ...(who ? { who } : {}) }).toString();
  return `${CONTACTS_PATH}${query && `?${query}`}`;
}

export const CALENDAR_PATH = `${ROOT}calendar`;
export const CONNECT_SERVER_PATH = `${ROOT}connect-server`;
