export type SettingsTab = 'general' | 'signature' | 'apps' | 'import' | 'ai' | 'servers';

export type Place =
  | { page: 'start' }
  | { page: 'mail'; mailboxId: string; view: string; threadId: string | null }
  | { page: 'settings'; tab: SettingsTab }
  | { page: 'choose' }
  | { page: 'connect-ai' }
  | { page: 'connect-server' };

export const SETTINGS_TABS: SettingsTab[] = ['general', 'signature', 'apps', 'import', 'ai', 'servers'];
export const FLAGGED = 'flagged';
export const APPROVALS = 'approvals';
export const SEARCH = 'search';

const ROOT = '/mail/';
const ID = /^[0-9a-f]{32}$/;

export function placeOf(path: string): Place {
  const [first, second, third] = path.split('/').filter(Boolean).slice(1).map(decodeURIComponent);
  switch (first) {
    case undefined:
      return { page: 'start' };
    case 'choose':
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

export function settingsPath(tab: SettingsTab): string {
  return `${ROOT}settings/${tab}`;
}

export const START_PATH = ROOT;
export const CHOOSE_PATH = `${ROOT}choose`;
export const CONNECT_SERVER_PATH = `${ROOT}connect-server`;
