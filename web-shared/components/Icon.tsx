import { classes, read } from 'eggmail-ui';
import type { May } from 'eggmail-ui';
import sprite from '../icons.svg';
import { surroundings } from '../surroundings';

export type IconName =
  | 'inbox' | 'send' | 'draft' | 'archive' | 'spam' | 'trash' | 'folder' | 'move' | 'star' | 'clip' | 'search' | 'settings'
  | 'menu' | 'close' | 'chevron-down' | 'chevron-up' | 'chevron-right' | 'chevron-left' | 'back' | 'reply' | 'reply-all'
  | 'forward' | 'more' | 'pencil' | 'check' | 'image' | 'image-off' | 'file' | 'download' | 'upload' | 'bold' | 'italic'
  | 'underline' | 'list' | 'list-numbered' | 'quote' | 'link' | 'minimize' | 'expand' | 'alert' | 'offline' | 'clock'
  | 'spark' | 'key' | 'users' | 'user' | 'shield' | 'plus' | 'refresh' | 'mail' | 'mail-open' | 'filter' | 'calendar'
  | 'copy' | 'help' | 'info' | 'eye' | 'sign-out' | 'signature' | 'device' | 'pause' | 'globe' | 'spinner' | 'label'
  | 'bell' | 'block'
  | 'home' | 'group' | 'mailbox' | 'hourglass' | 'log' | 'chart' | 'flask' | 'sign-in' | 'plug' | 'disk' | 'pulse'
  | 'building' | 'route' | 'lock' | 'certificate' | 'switch' | 'sun' | 'moon' | 'contacts' | 'phone' | 'pin' | 'repeat'
  | 'text' | 'external' | 'server';

interface IconProps {
  name: May<IconName>;
  size?: 'sm' | 'lg' | 'xl';
  isFilled?: May<boolean | undefined>;
}

export function Icon({ name, size, isFilled }: IconProps) {
  const looks = classes('icon', size && `icon-${size}`, () => !!read(isFilled) && 'icon-fill', () => read(name) === 'spinner' && 'spin');
  return (
    <svg class={looks} aria-hidden="true" focusable="false">
      <use href={() => `${surroundings().isEmbedded ? '' : sprite}#i-${read(name)}`} />
    </svg>
  );
}
