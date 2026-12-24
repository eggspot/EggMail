import { Show, action, classes, createRef, derived, focusWhenShown, onEnd, onShown, read, state, uniqueId } from 'eggmail-ui';
import type { Child, HtmlAttributes, Live, Loaded, May, State } from 'eggmail-ui';
import type { Pages } from '../lib/hooks';
import { Icon } from '../../../web-shared/components/Icon';
import type { IconName } from '../../../web-shared/components/Icon';
import { Menu, MenuItem, MenuLine } from '../../../web-shared/components/Menu';
import { initialsOf, tintOf } from '../../../web-shared/initials';
import { errorFootnote, friendlyMessage } from '../api/errorMessages';

export type Tone = 'ok' | 'warn' | 'bad' | 'info' | 'neutral';

export function Chip({ tone = 'neutral', children, title }: { tone?: Tone; children: Child; title?: string }) {
  return (
    <span class={classes('tag', tone !== 'neutral' && `tag-${tone}`)} title={title}>
      {children}
    </span>
  );
}

const STATUS_TONES: Record<string, Tone> = {
  verified: 'ok',
  ok: 'ok',
  delivered: 'ok',
  active: 'ok',
  available: 'ok',
  queued: 'info',
  pending: 'info',
  verifying: 'info',
  deferred: 'warn',
  temporary_failure: 'warn',
  suppressed: 'warn',
  possible_duplicate: 'warn',
  body_expired: 'warn',
  missing: 'bad',
  invalid: 'bad',
  failed: 'bad',
  bounced: 'bad',
  expired: 'bad',
  complained: 'bad',
  cancelled: 'neutral',
};

export function toneFor(status: string): Tone {
  return STATUS_TONES[status] ?? 'neutral';
}

export function StatusChip({ status, label }: { status: string; label?: string }) {
  const tone = toneFor(status);
  return <span class={classes('tag', 'tag-status', tone !== 'neutral' && `tag-${tone}`)}>{label ?? status.replace(/_/g, ' ')}</span>;
}

export function Loading({ label = 'Loading' }: { label?: string }) {
  return (
    <p class="loading" role="status">
      <span class="spinner" aria-hidden="true" /> {label}...
    </p>
  );
}

const NOTICE_ICONS: Record<Tone, IconName> = { ok: 'check', warn: 'alert', bad: 'alert', info: 'info', neutral: 'info' };

export function ErrorNotice({ error, onRetry, title }: { error: unknown; onRetry?: () => void; title?: string }) {
  const foot = errorFootnote(error);
  return (
    <div class="banner banner-bad" role="alert">
      <Icon name="alert" />
      <div class="banner-text">
        <strong class="banner-title">{title ?? 'Something went wrong'}</strong>
        <p>{friendlyMessage(error)}</p>
        {foot && <p class="small">{foot}</p>}
      </div>
      {onRetry && (
        <div class="banner-actions">
          <button type="button" class="btn" onClick={onRetry}>
            Try again
          </button>
        </div>
      )}
    </div>
  );
}

export function Problem({ of, onRetry, title }: { of: Live<unknown>; onRetry?: () => void; title?: string }): Child {
  return () => {
    const error = of();
    return error !== undefined && error !== null && <ErrorNotice error={error} onRetry={onRetry} title={title} />;
  };
}

export function WhenLoaded<T>({ of, children }: { of: Loaded<T>; children: (data: Live<T>) => Child }) {
  const isWaiting = derived(() => of.isLoading() && of.data() === undefined);
  return (
    <>
      {() => isWaiting() && <Loading />}
      <Problem of={of.error} onRetry={of.reload} />
      <Show when={of.data}>{children}</Show>
    </>
  );
}

export function Listed<T>({ items, empty, children }: { items: Live<T[] | undefined>; empty: () => Child; children: () => Child }) {
  const isKnown = derived(() => items() !== undefined);
  const hasSome = derived(() => (items()?.length ?? 0) > 0);
  return (
    <Show when={isKnown}>
      {() => (
        <Show when={hasSome} otherwise={empty}>
          {children}
        </Show>
      )}
    </Show>
  );
}

interface PagedListProps<T> {
  of: Pages<T>;
  empty: () => Child;
  children: (items: Live<T[]>) => Child;
}

export function PagedList<T>({ of, empty, children }: PagedListProps<T>) {
  const isWaiting = derived(() => of.isLoading() && of.items() === undefined);
  const items = derived(() => of.items() ?? []);
  return (
    <>
      {() => isWaiting() && <Loading />}
      <Problem of={of.error} onRetry={of.reload} />
      <Listed items={of.items} empty={empty}>
        {() => children(items)}
      </Listed>
      <Problem of={of.more.error} onRetry={() => void of.more.run()} />
      <LoadMore hasMore={of.hasMore} busy={of.more.isBusy} onClick={() => void of.more.run()} />
    </>
  );
}

interface NamedColumn {
  label: string;
  isNumeric?: boolean;
  isHidden?: boolean;
}

export type Column = string | NamedColumn;

export const numeric = (label: string): NamedColumn => ({ label, isNumeric: true });
export const ACTIONS: NamedColumn = { label: 'Actions', isHidden: true };

function markCells(row: HTMLTableRowElement, columns: Column[]): void {
  [...row.cells].forEach((cell, index) => {
    if (row.cells.length !== columns.length || /\bcell-/.test(cell.className)) return;
    const column = columns[index];
    const { label, isHidden } = typeof column === 'string' ? ({ label: column } as NamedColumn) : (column ?? { label: '' });
    if (index === 0) cell.classList.add('cell-main');
    else if (isHidden) cell.classList.add('cell-menu');
    else {
      cell.classList.add('cell-line');
      cell.dataset.label = label;
    }
  });
}

export function Table({ caption, columns, children, class: extra }: { caption: string; columns: Column[]; children: Child; class?: string }) {
  const body = createRef<HTMLTableSectionElement>();
  const headOf = (column: Column) => {
    const { label, isNumeric, isHidden } = typeof column === 'string' ? ({ label: column } as NamedColumn) : column;
    return (
      <th scope="col" class={isNumeric ? 'num' : undefined}>
        {isHidden ? <span class="sr-only">{label}</span> : label}
      </th>
    );
  };
  onShown(() => {
    const rows = body.current;
    if (!rows) return;
    const mark = () => [...rows.rows].forEach((row) => markCells(row, columns));
    mark();
    const watcher = new MutationObserver(mark);
    watcher.observe(rows, { childList: true });
    onEnd(() => watcher.disconnect());
  });
  return (
    <div class="table-wrap">
      <table class={classes('table', extra)}>
        <caption class="sr-only">{caption}</caption>
        <thead>
          <tr>{columns.map(headOf)}</tr>
        </thead>
        <tbody ref={body}>{children}</tbody>
      </table>
    </div>
  );
}

export function Person({ name, address, children }: { name?: string | null; address: string; children?: Child }) {
  const person = { name, address };
  return (
    <span class="cell-person">
      <span class={`avatar av-${tintOf(address)}`} aria-hidden="true">
        {initialsOf(person)}
      </span>
      <span class="cell-stack">
        <span class="cell-title">
          {name || address} {children}
        </span>
        {name && <span class="cell-sub">{address}</span>}
      </span>
    </span>
  );
}

export interface RowAction {
  label: string;
  name?: string;
  icon: IconName;
  onChoose: () => void;
  isDanger?: boolean;
  isDisabled?: boolean;
}

export function RowMenu({ about, actions }: { about: string; actions: (RowAction | false | null | undefined)[] }) {
  const offered = actions.filter((each): each is RowAction => !!each);
  const itemOf = (action: RowAction, close: () => void) => (
    <MenuItem
      icon={action.icon}
      label={action.label}
      name={action.name}
      isDanger={action.isDanger}
      isDisabled={action.isDisabled}
      onChoose={() => {
        close();
        action.onChoose();
      }}
    />
  );
  return (
    <Menu
      label={`Actions for ${about}`}
      align="end"
      trigger={(props) => (
        <button type="button" class="icon-btn" aria-label={`Actions for ${about}`} {...props}>
          <Icon name="more" />
        </button>
      )}
    >
      {(close) => (
        <>
          {offered.filter(({ isDanger }) => !isDanger).map((each) => itemOf(each, close))}
          {offered.some(({ isDanger }) => isDanger) && offered.some(({ isDanger }) => !isDanger) && <MenuLine />}
          {offered.filter(({ isDanger }) => isDanger).map((each) => itemOf(each, close))}
        </>
      )}
    </Menu>
  );
}

export function IconButton({ icon, label, onClick, disabled }: { icon: IconName; label: string; onClick: () => void; disabled?: May<boolean | undefined> }) {
  return (
    <button type="button" class="icon-btn" aria-label={label} title={label} onClick={onClick} disabled={() => !!read(disabled)}>
      <Icon name={icon} />
    </button>
  );
}

export function SearchField({ label, value, onInput }: { label: string; value: May<string>; onInput: (value: string) => void }) {
  return (
    <span class="search-field">
      <Icon name="search" />
      <input class="input" type="search" aria-label={label} placeholder={label} value={value} autocomplete="off" onInput={(e) => onInput(e.currentTarget.value)} />
    </span>
  );
}

export function FilterChip({ label, count, isOn, onChoose }: { label: string; count?: Live<number>; isOn: Live<boolean>; onChoose: () => void }) {
  return (
    <button type="button" class={classes('chip', () => isOn() && 'is-on')} aria-pressed={isOn} onClick={onChoose}>
      {label}
      {count && <span class="chip-count">{count}</span>}
    </button>
  );
}

export function EmptyState({ title, children, action, icon = 'inbox' }: { title: string; children?: Child; action?: Child; icon?: IconName }) {
  return (
    <div class="empty">
      <span class="empty-mark" aria-hidden="true">
        <Icon name={icon} />
      </span>
      <h2>{title}</h2>
      {children && <div class="empty-text">{children}</div>}
      {action && <div class="empty-action">{action}</div>}
    </div>
  );
}

export function Notice({ tone = 'info', title, children }: { tone?: Tone; title?: string; children: Child }) {
  return (
    <div class={`banner banner-${tone}`} role={tone === 'bad' ? 'alert' : 'status'}>
      <Icon name={NOTICE_ICONS[tone]} />
      <div class="banner-text">
        {title && <strong class="banner-title">{title}</strong>}
        {children}
      </div>
    </div>
  );
}

export function DoneNote({ of }: { of: Live<string> }): Child {
  return () =>
    of() && (
      <Notice tone="ok">
        <span role="status">{of()}</span>
      </Notice>
    );
}

export interface Crumb {
  href: string;
  label: string;
}

interface PageHeaderProps {
  title: Child;
  mark?: Child;
  subtitle?: Child;
  actions?: Child;
  parent?: Crumb;
}

export function PageHeader({ title, mark, actions, subtitle, parent }: PageHeaderProps) {
  return (
    <header class={parent ? 'page-head' : 'page-head has-phone-title'}>
      <div class="page-head-text">
        {parent && (
          <nav class="crumbs" aria-label="Where you are">
            <Icon name="chevron-left" size="sm" />
            <a href={parent.href}>{parent.label}</a>
          </nav>
        )}
        <div class="page-title">
          <h1>{title}</h1>
          {mark}
        </div>
        {subtitle && <p>{subtitle}</p>}
      </div>
      {actions && <div class="page-actions">{actions}</div>}
    </header>
  );
}

export function Card({ title, children, actions, id }: { title?: Child; children: Child; actions?: Child; id?: string }) {
  const headingId = id ?? uniqueId();
  return (
    <section class="card" aria-labelledby={title ? headingId : undefined}>
      {(title || actions) && (
        <div class="card-head">
          {title && <h2 id={headingId}>{title}</h2>}
          {actions && <div class="card-head-end">{actions}</div>}
        </div>
      )}
      <div class="card-body">{children}</div>
    </section>
  );
}

export interface FieldIds {
  id: string;
  describedBy: Live<string | undefined>;
  invalid: Live<true | undefined>;
}

interface FieldProps {
  label: string;
  error?: May<string | undefined>;
  hint?: Child;
  children: (ids: FieldIds) => Child;
}

export function Field({ label, error, hint, children }: FieldProps) {
  const id = uniqueId();
  const problem = () => read(error);
  const described = classes(hint ? `${id}-hint` : null, () => problem() && `${id}-err`);
  return (
    <div class={classes('field', () => problem() && 'field-error')}>
      <label class="label" for={id}>
        {label}
      </label>
      {children({ id, describedBy: () => described() || undefined, invalid: () => (problem() ? true : undefined) })}
      <div class="field-notes">
        {hint && (
          <div class="hint" id={`${id}-hint`}>
            {hint}
          </div>
        )}
        {() =>
          problem() && (
            <div class="error-text" id={`${id}-err`}>
              {problem()}
            </div>
          )
        }
      </div>
    </div>
  );
}

interface TextFieldProps extends Omit<HtmlAttributes<HTMLInputElement>, 'value' | 'onInput' | 'type' | 'label' | 'id'> {
  label: string;
  value: May<string>;
  onInput: (v: string) => void;
  error?: May<string | undefined>;
  hint?: Child;
  type?: string;
}

export function TextField({ label, value, onInput, error, hint, type = 'text', ...rest }: TextFieldProps) {
  return (
    <Field label={label} error={error} hint={hint}>
      {({ id, describedBy, invalid }) => (
        <input
          {...rest}
          id={id}
          type={type}
          value={value}
          aria-describedby={describedBy}
          aria-invalid={invalid}
          onInput={(e) => onInput(e.currentTarget.value)}
        />
      )}
    </Field>
  );
}

interface ButtonProps extends Omit<HtmlAttributes<HTMLButtonElement>, 'disabled'> {
  variant?: 'default' | 'primary' | 'danger' | 'ghost';
  icon?: IconName;
  busy?: May<boolean | undefined>;
  disabled?: May<boolean | undefined>;
}

const BUTTON_LOOKS = { default: 'btn-outline', primary: 'btn-primary', danger: 'btn-danger', ghost: '' };

export function Button({ variant = 'default', icon, busy, disabled, class: extra, children, ...rest }: ButtonProps) {
  return (
    <button
      type="button"
      {...rest}
      class={classes('btn', BUTTON_LOOKS[variant], extra)}
      disabled={() => !!(read(disabled) || read(busy))}
      aria-busy={() => read(busy) || undefined}
    >
      {icon && <Icon name={icon} />}
      {children}
    </button>
  );
}

export function CheckField({ label, hint, checked, onChange }: {
  label: Child;
  hint?: Child;
  checked: May<boolean>;
  onChange: (checked: boolean) => void;
}) {
  const id = uniqueId();
  const hintId = `${id}-hint`;
  return (
    <div class="check-field">
      <input
        id={id}
        class="check"
        type="checkbox"
        checked={checked}
        aria-describedby={hint ? hintId : undefined}
        onChange={(e) => onChange(e.currentTarget.checked)}
      />
      <div>
        <label for={id}>{label}</label>
        {hint && (
          <div class="hint" id={hintId}>
            {hint}
          </div>
        )}
      </div>
    </div>
  );
}

export async function copyText(text: string): Promise<boolean> {
  try {
    if (navigator.clipboard?.writeText) {
      await navigator.clipboard.writeText(text);
      return true;
    }
  } catch {
  }
  try {
    const ta = document.createElement('textarea');
    ta.value = text;
    ta.setAttribute('readonly', '');
    ta.className = 'offscreen';
    document.body.appendChild(ta);
    ta.select();
    const ok = document.execCommand('copy');
    ta.remove();
    return ok;
  } catch {
    return false;
  }
}

const COPIED_MS = 2000;

export function CopyButton({ text, label = 'Copy', what, isIcon }: { text: string; label?: string; what?: string; isIcon?: boolean }) {
  const outcome = state<'idle' | 'copied' | 'failed'>('idle');
  let timer: ReturnType<typeof setTimeout> | undefined;
  onEnd(() => clearTimeout(timer));
  const copy = async () => {
    outcome.set((await copyText(text)) ? 'copied' : 'failed');
    clearTimeout(timer);
    timer = setTimeout(() => outcome.set('idle'), COPIED_MS);
  };
  const shown = { idle: label, copied: 'Copied', failed: 'Copy failed' };
  const said = { idle: '', copied: 'Copied to clipboard', failed: 'Copy failed, select the text and copy it manually' };
  return (
    <>
      <button type="button" class={isIcon ? 'icon-btn icon-btn-sm' : 'btn btn-outline btn-small'} onClick={() => void copy()} aria-label={what ? `${label} ${what}` : undefined}>
        <Icon name={() => (outcome() === 'copied' ? 'check' : 'copy')} size="sm" />
        {!isIcon && (() => shown[outcome()])}
      </button>
      <span class="sr-only" role="status">
        {() => said[outcome()]}
      </span>
    </>
  );
}

export function CodeValue({ text, what, testId }: { text: string; what: string; testId?: string }) {
  return (
    <span class="code-value">
      <code data-testid={testId}>{text}</code>
      <CopyButton text={text} what={what} isIcon />
    </span>
  );
}

export function OneTimeSecret({ title, secret, onDone, hint }: { title: string; secret: string; onDone: () => void; hint?: Child }) {
  const notice = createRef<HTMLDivElement>();
  focusWhenShown(() => notice.current);
  return (
    <div
      class="card secret"
      role="alertdialog"
      aria-labelledby="secret-title"
      aria-describedby="secret-warning"
      tabIndex={-1}
      ref={notice}
    >
      <strong id="secret-title">{title}</strong>
      <p id="secret-warning">
        <strong>Copy it now.</strong> This secret is shown only once and cannot be retrieved later. If you lose it, create a new one and revoke this one.
      </p>
      <div class="secret-row">
        <code class="secret-value" data-testid="secret-value">
          {secret}
        </code>
        <CopyButton text={secret} what="secret" />
      </div>
      {hint && <div class="muted small">{hint}</div>}
      <button type="button" class="btn btn-primary" onClick={onDone}>
        I have saved it
      </button>
    </div>
  );
}

const FOCUSABLE = 'a[href],button:not([disabled]),input:not([disabled]),select:not([disabled]),textarea:not([disabled]),[tabindex]:not([tabindex="-1"])';

export function Dialog({ title, children, onClose, isWide }: { title: string; children: Child; onClose: () => void; isWide?: boolean }) {
  const box = createRef<HTMLDivElement>();
  const body = createRef<HTMLDivElement>();
  const titleId = uniqueId();
  onShown(() => {
    const previous = document.activeElement as HTMLElement | null;
    const first = body.current?.querySelector<HTMLElement>(FOCUSABLE);
    (first ?? box.current)?.focus();
    onEnd(() => previous?.focus?.());
  });
  const onKeyDown = (e: KeyboardEvent) => {
    if (e.defaultPrevented) return;
    if (e.key === 'Escape') {
      e.stopPropagation();
      onClose();
      return;
    }
    if (e.key !== 'Tab' || !box.current) return;
    const items = [...box.current.querySelectorAll<HTMLElement>(FOCUSABLE)];
    const [first, last] = [items[0], items.at(-1)];
    if (e.shiftKey && document.activeElement === first) {
      e.preventDefault();
      last?.focus();
    } else if (!e.shiftKey && document.activeElement === last) {
      e.preventDefault();
      first?.focus();
    }
  };
  return (
    <div class="dialog-backdrop" onMouseDown={(e) => e.target === e.currentTarget && onClose()}>
      <div class={classes('dialog', isWide && 'dialog-wide')} role="dialog" aria-modal="true" aria-labelledby={titleId} tabIndex={-1} ref={box} onKeyDown={onKeyDown}>
        <div class="dialog-head">
          <h2 id={titleId}>{title}</h2>
          <IconButton icon="close" label="Close" onClick={onClose} />
        </div>
        <div class="dialog-body" ref={body}>
          {children}
        </div>
      </div>
    </div>
  );
}

interface ConfirmDialogProps {
  title: string;
  children: Child;
  confirmLabel: Child;
  onConfirm: () => void;
  onCancel: () => void;
  danger?: boolean;
  busy?: May<boolean | undefined>;
  error?: Live<unknown>;
  requirePhrase?: string;
  dismissLabel?: string;
  confirmDisabled?: May<boolean>;
}

export function ConfirmDialog(props: ConfirmDialogProps) {
  const { title, children, confirmLabel, onConfirm, onCancel, danger = true, busy, error, requirePhrase, dismissLabel = 'Cancel' } = props;
  const typed = state('');
  const isBlocked = () => !!read(props.confirmDisabled) || (requirePhrase !== undefined && typed().trim() !== requirePhrase);
  return (
    <Dialog title={title} onClose={onCancel}>
      <div class="stack">
        {children}
        {requirePhrase && (
          <TextField label={`Type "${requirePhrase}" to confirm`} value={typed} onInput={typed.set} autocomplete="off" spellcheck={false} />
        )}
        {error && <Problem of={error} />}
        <div class="row end">
          <Button onClick={onCancel}>{dismissLabel}</Button>
          <Button variant={danger ? 'danger' : 'primary'} onClick={onConfirm} disabled={isBlocked} busy={busy}>
            {confirmLabel}
          </Button>
        </div>
      </div>
    </Dialog>
  );
}

interface ConfirmationProps<T> {
  about: State<T | null>;
  title: (item: T) => string;
  confirmLabel: string | ((item: T) => string);
  danger?: boolean | ((item: T) => boolean);
  requirePhrase?: (item: T) => string | undefined;
  act: (item: T) => Promise<unknown>;
  onDone?: (item: T) => void;
  children: (item: T) => Child;
}

export function Confirmation<T>({ about, title, confirmLabel, danger, requirePhrase, act, onDone, children }: ConfirmationProps<T>): Child {
  const run = action(async (item: T) => {
    await act(item);
    about.set(null);
    onDone?.(item);
  });
  const cancel = () => {
    run.clearError();
    about.set(null);
  };
  return () => {
    const item = about();
    if (item === null) return null;
    return (
      <ConfirmDialog
        title={title(item)}
        confirmLabel={typeof confirmLabel === 'string' ? confirmLabel : confirmLabel(item)}
        danger={typeof danger === 'function' ? danger(item) : danger}
        requirePhrase={requirePhrase?.(item)}
        busy={run.isBusy}
        error={run.error}
        onCancel={cancel}
        onConfirm={() => void run.run(item)}
      >
        {children(item)}
      </ConfirmDialog>
    );
  };
}

export function LoadMore({ hasMore, busy, onClick }: { hasMore: Live<boolean>; busy: Live<boolean>; onClick: () => void }) {
  return (
    <Show when={hasMore}>
      {() => (
        <div class="row center">
          <Button onClick={onClick} busy={busy}>
            {() => (busy() ? 'Loading...' : 'Load more')}
          </Button>
        </div>
      )}
    </Show>
  );
}

export function KeyValue({ items }: { items: [string, Child][] }) {
  return (
    <dl class="kv">
      {items.map(([k, v]) => (
        <div>
          <dt>{k}</dt>
          <dd>{v}</dd>
        </div>
      ))}
    </dl>
  );
}

interface TabsProps {
  tabs: { id: string; label: string }[];
  active: Live<string>;
  onChange: (id: string) => void;
  label: string;
}

export function Tabs({ tabs, active, onChange, label }: TabsProps) {
  const onKeyDown = (e: KeyboardEvent, i: number) => {
    const places: Record<string, number> = { ArrowRight: i + 1, ArrowLeft: i - 1 + tabs.length, Home: 0, End: tabs.length - 1 };
    const next = tabs[(places[e.key] ?? -1) % tabs.length];
    if (!next) return;
    e.preventDefault();
    onChange(next.id);
    document.getElementById(`tab-${next.id}`)?.focus();
  };
  return (
    <div class="tabs" role="tablist" aria-label={label}>
      {tabs.map(({ id, label: name }, i) => (
        <button
          type="button"
          role="tab"
          id={`tab-${id}`}
          aria-selected={() => active() === id}
          aria-controls={`panel-${id}`}
          tabIndex={() => (active() === id ? 0 : -1)}
          class={classes('tab', () => active() === id && 'is-active')}
          onClick={() => onChange(id)}
          onKeyDown={(e) => onKeyDown(e, i)}
        >
          {name}
        </button>
      ))}
    </div>
  );
}
