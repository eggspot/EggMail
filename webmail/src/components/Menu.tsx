import type { ComponentChildren, JSX, Ref } from 'preact';
import { useCallback, useEffect, useLayoutEffect, useRef, useState } from 'preact/hooks';
import { Icon } from './Icon';
import type { IconName } from './Icon';

const GAP = 4;
const EDGE = 8;

export interface TriggerProps {
  buttonRef: Ref<HTMLButtonElement>;
  onClick: (event: MouseEvent) => void;
  'aria-haspopup': 'menu' | 'dialog';
  'aria-expanded': boolean;
}

interface MenuProps {
  label: string;
  trigger: (props: TriggerProps) => ComponentChildren;
  children: (close: () => void) => ComponentChildren;
  role?: 'menu' | 'dialog';
  align?: 'start' | 'end';
  openRequest?: number;
}

function place(menu: HTMLElement, button: HTMLElement, align: 'start' | 'end'): void {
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

export function Menu({ label, trigger, children, role = 'menu', align = 'start', openRequest = 0 }: MenuProps) {
  const [isOpen, setIsOpen] = useState(false);
  const button = useRef<HTMLButtonElement>(null);
  const menu = useRef<HTMLDivElement>(null);
  const answered = useRef(openRequest);

  const close = useCallback(() => {
    if (menu.current?.contains(document.activeElement)) button.current?.focus();
    setIsOpen(false);
  }, []);

  useEffect(() => {
    if (openRequest === answered.current) return;
    answered.current = openRequest;
    setIsOpen(true);
  }, [openRequest]);

  useLayoutEffect(() => {
    if (!isOpen || !menu.current || !button.current) return;
    menu.current.showPopover?.();
    place(menu.current, button.current, align);
    const first = menu.current.querySelector<HTMLElement>('[autofocus], input') ?? choicesIn(menu.current)[0];
    (first ?? menu.current).focus();
  }, [isOpen, align]);

  useEffect(() => {
    if (!isOpen) return;
    const leave = (event: Event) => {
      const target = event.target as Node;
      if (!menu.current?.contains(target) && !button.current?.contains(target)) setIsOpen(false);
    };
    const move = () => {
      if (menu.current && button.current) place(menu.current, button.current, align);
    };
    document.addEventListener('pointerdown', leave, true);
    window.addEventListener('blur', close);
    window.addEventListener('resize', move);
    return () => {
      document.removeEventListener('pointerdown', leave, true);
      window.removeEventListener('blur', close);
      window.removeEventListener('resize', move);
    };
  }, [isOpen, align, close]);

  const onKeyDown = (event: JSX.TargetedKeyboardEvent<HTMLDivElement>) => {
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
    const current = choices.indexOf(document.activeElement as HTMLElement);
    const next = current < 0 ? (step > 0 ? 0 : -1) : (current + step) % choices.length;
    choices.at(next)?.focus();
  };

  return (
    <>
      {trigger({
        buttonRef: button,
        onClick: (event) => {
          event.stopPropagation();
          setIsOpen((wasOpen) => !wasOpen);
        },
        'aria-haspopup': role,
        'aria-expanded': isOpen,
      })}
      {isOpen && (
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
            if (target === event.currentTarget || target.closest('a')) setIsOpen(false);
          }}
        >
          <div class="menu-content">{children(close)}</div>
        </div>
      )}
    </>
  );
}

interface MenuItemProps {
  icon?: IconName;
  label: string;
  hint?: string;
  isChosen?: boolean;
  isDanger?: boolean;
  isDisabled?: boolean;
  onChoose: () => void;
}

export function MenuItem({ icon, label, hint, isChosen, isDanger, isDisabled, onChoose }: MenuItemProps) {
  const isChoice = isChosen !== undefined;
  return (
    <button
      type="button"
      class={`nav-item${isDanger ? ' is-danger' : ''}`}
      role={isChoice ? 'menuitemradio' : 'menuitem'}
      aria-checked={isChoice ? isChosen : undefined}
      disabled={isDisabled}
      onClick={onChoose}
    >
      {isChoice ? <Icon name="check" /> : icon && <Icon name={icon} />}
      <span class="nav-label">{label}</span>
      {hint && <span class="nav-count">{hint}</span>}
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
