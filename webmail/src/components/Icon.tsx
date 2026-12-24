import sprite from '../icons.svg';

export type IconName =
  | 'inbox' | 'send' | 'draft' | 'archive' | 'spam' | 'trash' | 'folder' | 'move' | 'star' | 'clip' | 'search' | 'settings'
  | 'menu' | 'close' | 'chevron-down' | 'chevron-up' | 'chevron-right' | 'chevron-left' | 'back' | 'reply' | 'reply-all'
  | 'forward' | 'more' | 'pencil' | 'check' | 'image' | 'image-off' | 'file' | 'download' | 'upload' | 'bold' | 'italic'
  | 'underline' | 'list' | 'list-numbered' | 'quote' | 'link' | 'minimize' | 'expand' | 'alert' | 'offline' | 'clock'
  | 'spark' | 'key' | 'users' | 'user' | 'shield' | 'plus' | 'refresh' | 'mail' | 'mail-open' | 'filter' | 'calendar'
  | 'copy' | 'help' | 'info' | 'eye' | 'sign-out' | 'signature' | 'device' | 'pause' | 'globe' | 'spinner';

export function Icon({ name, size, isFilled }: { name: IconName; size?: 'sm' | 'lg' | 'xl'; isFilled?: boolean }) {
  const classes = ['icon', size && `icon-${size}`, isFilled && 'icon-fill', name === 'spinner' && 'spin'];
  return (
    <svg class={classes.filter(Boolean).join(' ')} aria-hidden="true" focusable="false">
      <use href={`${sprite}#i-${name}`} />
    </svg>
  );
}
