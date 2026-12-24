import { Show, action, classes, createRef, derived, focusWhenShown, onEnd, onShown, read, state, uniqueId } from 'eggmail-ui';
import type { Child, HtmlAttributes, Live, Loaded, May, State } from 'eggmail-ui';
import type { Pages } from '../lib/hooks';
import { errorFootnote, friendlyMessage } from '../api/errorMessages';


export type Tone = 'ok' | 'warn' | 'bad' | 'info' | 'neutral';

export function Chip({ tone = 'neutral', children, title }: { tone?: Tone; children: Child; title?: string }) {
  return (
    <span class={`chip chip-${tone}`} title={title}>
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
  return <Chip tone={toneFor(status)}>{label ?? status.replace(/_/g, ' ')}</Chip>;
}


export function Loading({ label = 'Loading' }: { label?: string }) {
  return (
    <p class="loading" role="status">
      <span class="spinner" aria-hidden="true" /> {label}...
    </p>
  );
}

export function ErrorNotice({ error, onRetry, title }: { error: unknown; onRetry?: () => void; title?: string }) {
  const foot = errorFootnote(error);
  return (
    <div class="notice notice-bad" role="alert">
      <strong>{title ?? 'Something went wrong'}</strong>
      <p>{friendlyMessage(error)}</p>
      {foot && <p class="muted small">{foot}</p>}
      {onRetry && (
        <button type="button" class="btn" onClick={onRetry}>
          Try again
        </button>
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

export function Table({ caption, columns, children, class: extra }: { caption: string; columns: Column[]; children: Child; class?: string }) {
  const headOf = (column: Column) => {
    const { label, isNumeric, isHidden } = typeof column === 'string' ? ({ label: column } as NamedColumn) : column;
    return (
      <th scope="col" class={isNumeric ? 'num' : undefined}>
        {isHidden ? <span class="sr-only">{label}</span> : label}
      </th>
    );
  };
  return (
    <div class="table-wrap">
      <table class={extra}>
        <caption class="sr-only">{caption}</caption>
        <thead>
          <tr>{columns.map(headOf)}</tr>
        </thead>
        <tbody>{children}</tbody>
      </table>
    </div>
  );
}

export function EmptyState({ title, children, action }: { title: string; children?: Child; action?: Child }) {
  return (
    <div class="empty">
      <h2>{title}</h2>
      {children && <div class="muted">{children}</div>}
      {action && <div class="empty-action">{action}</div>}
    </div>
  );
}

export function Notice({ tone = 'info', title, children }: { tone?: Tone; title?: string; children: Child }) {
  return (
    <div class={`notice notice-${tone}`} role={tone === 'bad' ? 'alert' : 'status'}>
      {title && <strong>{title}</strong>}
      <div>{children}</div>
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

export function PageHeader({ title, actions, subtitle }: { title: Child; actions?: Child; subtitle?: Child }) {
  return (
    <header class="page-header">
      <div>
        <h1>{title}</h1>
        {subtitle && <p class="muted">{subtitle}</p>}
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
          {actions && <div class="card-actions">{actions}</div>}
        </div>
      )}
      {children}
    </section>
  );
}


interface FieldIds {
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
      <label for={id}>{label}</label>
      {children({ id, describedBy: () => described() || undefined, invalid: () => (problem() ? true : undefined) })}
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
  busy?: May<boolean | undefined>;
  disabled?: May<boolean | undefined>;
}

export function Button({ variant = 'default', busy, disabled, class: extra, children, ...rest }: ButtonProps) {
  return (
    <button
      type="button"
      {...rest}
      class={classes('btn', `btn-${variant}`, extra)}
      disabled={() => !!(read(disabled) || read(busy))}
      aria-busy={() => read(busy) || undefined}
    >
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
    <div class="check">
      <input
        id={id}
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

export function CopyButton({ text, label = 'Copy', what }: { text: string; label?: string; what?: string }) {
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
      <button type="button" class="btn btn-small" onClick={() => void copy()} aria-label={what ? `${label} ${what}` : undefined}>
        {() => shown[outcome()]}
      </button>
      <span class="sr-only" role="status">
        {() => said[outcome()]}
      </span>
    </>
  );
}

export function OneTimeSecret({ title, secret, onDone, hint }: { title: string; secret: string; onDone: () => void; hint?: Child }) {
  const notice = createRef<HTMLDivElement>();
  focusWhenShown(() => notice.current);
  return (
    <div
      class="notice notice-warn secret"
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

export function Dialog({ title, children, onClose }: { title: string; children: Child; onClose: () => void }) {
  const box = createRef<HTMLDivElement>();
  const titleId = uniqueId();
  onShown(() => {
    const previous = document.activeElement as HTMLElement | null;
    const first = box.current?.querySelector<HTMLElement>(FOCUSABLE);
    (first ?? box.current)?.focus();
    onEnd(() => previous?.focus?.());
  });
  const onKeyDown = (e: KeyboardEvent) => {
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
      <div class="dialog" role="dialog" aria-modal="true" aria-labelledby={titleId} tabIndex={-1} ref={box} onKeyDown={onKeyDown}>
        <h2 id={titleId}>{title}</h2>
        {children}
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
          class={classes('tab', () => active() === id && 'tab-active')}
          onClick={() => onChange(id)}
          onKeyDown={(e) => onKeyDown(e, i)}
        >
          {name}
        </button>
      ))}
    </div>
  );
}
