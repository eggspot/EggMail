import type { Folder, FolderRole } from '../api/types';
import type { Texts } from '../i18n';
import type { IconName } from './Icon';

const ICONS: Record<FolderRole, IconName> = {
  inbox: 'inbox',
  sent: 'send',
  drafts: 'draft',
  archive: 'archive',
  spam: 'spam',
  trash: 'trash',
  snoozed: 'clock',
  scheduled: 'calendar',
};

export function folderIcon(folder: Folder): IconName {
  return folder.role ? ICONS[folder.role] : 'folder';
}

export function folderName(folder: Pick<Folder, 'role' | 'name'>, texts: Texts): string {
  return folder.role ? texts.folderNames[folder.role] : folder.name;
}
