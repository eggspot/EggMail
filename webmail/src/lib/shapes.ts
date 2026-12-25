import type { Folder, FolderRole } from '../api/types';

export const TIMED_ROLES: FolderRole[] = ['snoozed', 'scheduled'];

export const STANDARD_ORDER: FolderRole[] = ['inbox', 'drafts', 'sent', 'archive', 'spam', 'trash'];

export function folderWithRole(folders: Folder[], role: FolderRole): Folder | undefined {
  return folders.find((folder) => folder.role === role);
}

export function folderNamed(folders: Folder[], segment: string): Folder | undefined {
  return folders.find((folder) => folder.role === segment || folder.id === segment);
}

export function segmentOf(folder: Folder): string {
  return folder.role ?? folder.id;
}

export function ownFolders(folders: Folder[]): Folder[] {
  return folders.filter((folder) => folder.role === null).sort((a, b) => a.name.localeCompare(b.name));
}

export function randomId(): string {
  const bytes = crypto.getRandomValues(new Uint8Array(16));
  return Array.from(bytes, (byte) => byte.toString(16).padStart(2, '0')).join('');
}

export function grouped<T>(items: Iterable<T>, keyOf: (item: T) => string): Map<string, T[]> {
  const groups = new Map<string, T[]>();
  for (const item of items) {
    const key = keyOf(item);
    const group = groups.get(key);
    if (group) group.push(item);
    else groups.set(key, [item]);
  }
  return groups;
}
