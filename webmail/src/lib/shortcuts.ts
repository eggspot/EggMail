import { surroundings } from '../../../web-shared/surroundings';

export type Command =
  | 'next'
  | 'previous'
  | 'open'
  | 'back'
  | 'select'
  | 'archive'
  | 'delete'
  | 'reply'
  | 'replyAll'
  | 'forward'
  | 'flag'
  | 'unread'
  | 'move'
  | 'label'
  | 'snooze'
  | 'undo'
  | 'compose'
  | 'search'
  | 'help'
  | 'inbox'
  | 'drafts'
  | 'sent';

export const MODIFIER_KEY = /Mac|iPhone|iPad/.test(navigator.platform) ? '⌘' : 'Ctrl';

export type Handlers = Partial<Record<Command, () => void>>;

const KEYS: Record<string, Command> = {
  j: 'next',
  k: 'previous',
  o: 'open',
  Enter: 'open',
  u: 'back',
  x: 'select',
  e: 'archive',
  '#': 'delete',
  Delete: 'delete',
  r: 'reply',
  a: 'replyAll',
  f: 'forward',
  s: 'flag',
  U: 'unread',
  v: 'move',
  l: 'label',
  b: 'snooze',
  z: 'undo',
  c: 'compose',
  '/': 'search',
  '?': 'help',
};
const KEYS_AFTER_G: Record<string, Command> = { i: 'inbox', d: 'drafts', s: 'sent' };
const SECOND_KEY_WITHIN_MS = 1_500;
const TYPING = 'input:not([type="checkbox"]):not([type="radio"]), textarea, select, [contenteditable="true"]';
const HAS_OWN_KEYS = 'dialog, [data-menu]';
const PRESSED_BY_ENTER = 'button, a, summary, input';

export class Shortcuts {
  private readonly layers: Handlers[] = [];
  private afterG: ReturnType<typeof setTimeout> | undefined;

  start(): () => void {
    const keys: EventTarget = surroundings().isEmbedded ? surroundings().root : document;
    const onKey = (event: Event) => this.onKey(event as KeyboardEvent);
    keys.addEventListener('keydown', onKey);
    return () => keys.removeEventListener('keydown', onKey);
  }

  add(handlers: Handlers): () => void {
    this.layers.push(handlers);
    return () => {
      const position = this.layers.indexOf(handlers);
      if (position >= 0) this.layers.splice(position, 1);
    };
  }

  private readonly onKey = (event: KeyboardEvent) => {
    if (event.defaultPrevented || event.ctrlKey || event.metaKey || event.altKey || event.isComposing) return;
    const target = event.target instanceof Element ? event.target : null;
    if (target?.closest(TYPING) || surroundings().root.querySelector(HAS_OWN_KEYS)) return;
    if (event.key === 'Enter' && target?.closest(PRESSED_BY_ENTER)) return;
    const command = this.commandOf(event.key);
    const handler = command && this.layers.findLast((layer) => layer[command])?.[command];
    if (!handler) return;
    event.preventDefault();
    handler();
  };

  private commandOf(key: string): Command | undefined {
    if (this.afterG !== undefined) {
      clearTimeout(this.afterG);
      this.afterG = undefined;
      return KEYS_AFTER_G[key.toLowerCase()];
    }
    if (key === 'g' || key === 'G') {
      this.afterG = setTimeout(() => (this.afterG = undefined), SECOND_KEY_WITHIN_MS);
      return undefined;
    }
    return KEYS[key] ?? (key.length === 1 && key !== 'U' ? KEYS[key.toLowerCase()] : undefined);
  }
}

export function forwardKey(event: KeyboardEvent): void {
  const { key, code, shiftKey, ctrlKey, metaKey, altKey } = event;
  const copy = new KeyboardEvent('keydown', { key, code, shiftKey, ctrlKey, metaKey, altKey, cancelable: true });
  if (!surroundings().root.dispatchEvent(copy)) event.preventDefault();
}
