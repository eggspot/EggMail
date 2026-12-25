import { classes, createRef, effect, listenTo, onShown, read, state, untracked } from 'eggmail-ui';
import type { Child, Live, May, Ref } from 'eggmail-ui';
import { focused } from '../surroundings';
import { Icon } from './Icon';
import type { IconName } from './Icon';

const GAP = 4;
const EDGE = 8;

export interface TriggerProps {
  ref: Ref<HTMLButtonElement>;
  onClick: (event: MouseEvent) => void;
  'aria-haspopup': 'menu' | 'dialog';
  'aria-expanded': Live<boolean>;
}

interface MenuProps {
  label: string;
  trigger: (props: TriggerProps) => Child;
  children: (close: () => void) => Child;
  role?: 'menu' | 'dialog';
  align?: 'start' | 'end';
  openRequest?: Live<number>;
}

function placeBeside(menu: HTMLElement, button: HTMLElement, align: 'start' | 'end'): void {
  const anchor = button.getBoundingClientRect();
  const size = menu.getBoundingClientRect();
  const wanted = align === 'end' ? anchor.right - size.width : anchor.left;
  const left = Math.max(EDGE, Math.min(wanted, window.innerWidth - size.width - EDGE));
  const below = anchor.bottom + GAP;
  const isAbove = below + size.height > window.innerHeight - EDGE && anchor.top - GAP - size.height > EDGE;
  const top = isAbove ? anchor.top - GAP - size.height : Math.max(EDGE, Math.min(below, window.innerHeight - size.height - EDGE));
  menu.style.setProperty('--menu-left', `${Math.round(left)}px`);
  menu.style.setProperty('--menu-top', `${Math.round(top)}px`);
}

function choicesIn(menu: HTMLElement | null): HTMLElement[] {
  return [...(menu?.querySelectorAll<HTMLElement>('[role^="menuitem"]:not([disabled])') ?? [])];
}

export function Menu({ label, trigger, children, role = 'menu', align = 'start', openRequest }: MenuProps) {
  const isOpen = state(false);
  const button = createRef<HTMLButtonElement>();
  const menu = createRef<HTMLDivElement>();

  const close = () => {
    if (menu.current?.contains(focused())) button.current?.focus();
    isOpen.set(false);
  };

  if (openRequest) {
    let answered = openRequest();
    effect(() => {
      const asked = openRequest();
      if (asked === answered) return;
      answered = asked;
      isOpen.set(true);
    });
  }

  const onKeyDown = (event: KeyboardEvent) => {
    if (event.key === 'Escape') {
      event.preventDefault();
      event.stopPropagation();
      return close();
    }
    if (event.key === 'Tab' && role === 'menu') return close();
    if (event.key !== 'ArrowDown' && event.key !== 'ArrowUp') return;
    const choices = choicesIn(menu.current);
    if (!choices.length) return;
    event.preventDefault();
    const step = event.key === 'ArrowDown' ? 1 : -1;
    const current = choices.indexOf(focused() as HTMLElement);
    const next = current < 0 ? (step > 0 ? 0 : -1) : (current + step) % choices.length;
    choices.at(next)?.focus();
  };

  const open = () => {
    const leave = (event: Event) => {
      const target = event.target as Node;
      if (!menu.current?.contains(target) && !button.current?.contains(target)) isOpen.set(false);
    };
    const move = () => {
      if (menu.current && button.current) placeBeside(menu.current, button.current, align);
    };
    listenTo(document, 'pointerdown', leave, { capture: true });
    listenTo(window, 'blur', close);
    listenTo(window, 'resize', move);
    onShown(() => {
      const shown = menu.current;
      if (!shown) return;
      shown.showPopover?.();
      move();
      const first = shown.querySelector<HTMLElement>('[autofocus], input') ?? choicesIn(shown)[0];
      (first ?? shown).focus();
    });
    return (
      <div
        class="menu"
        data-menu
        popover="manual"
        role={role}
        aria-label={label}
        tabIndex={-1}
        ref={menu}
        onKeyDown={onKeyDown}
        onClick={(event) => {
          const target = event.target as Element;
          if (target === event.currentTarget || target.closest('a')) isOpen.set(false);
        }}
      >
        <div class="menu-content">{children(close)}</div>
      </div>
    );
  };

  return (
    <>
      {trigger({
        ref: button,
        onClick: (event) => {
          event.stopPropagation();
          isOpen.update((wasOpen) => !wasOpen);
        },
        'aria-haspopup': role,
        'aria-expanded': isOpen,
      })}
      {() => isOpen() && untracked(open)}
    </>
  );
}

interface MenuItemProps {
  icon?: IconName;
  label: string;
  name?: string;
  hint?: May<string | undefined>;
  isChosen?: May<boolean>;
  isDanger?: boolean;
  isDisabled?: May<boolean>;
  onChoose: () => void;
}

export function MenuItem({ icon, label, name, hint, isChosen, isDanger, isDisabled, onChoose }: MenuItemProps) {
  const isChoice = isChosen !== undefined;
  return (
    <button
      type="button"
      class={classes('nav-item', isDanger && 'is-danger')}
      role={isChoice ? 'menuitemradio' : 'menuitem'}
      aria-checked={isChosen}
      aria-label={name}
      disabled={isDisabled}
      onClick={onChoose}
    >
      {isChoice ? <Icon name="check" /> : icon && <Icon name={icon} />}
      <span class="nav-label">{label}</span>
      {() => read(hint) && <span class="nav-count">{read(hint)}</span>}
    </button>
  );
}

export function MenuLink({ icon, label, href, isDownload }: { icon?: IconName; label: string; href: string; isDownload?: boolean }) {
  return (
    <a class="nav-item" role="menuitem" href={href} download={isDownload || undefined}>
      {icon && <Icon name={icon} />}
      <span class="nav-label">{label}</span>
    </a>
  );
}

export function MenuLine() {
  return <div class="menu-line" role="separator" />;
}
