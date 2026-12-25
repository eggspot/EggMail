import { classes, read, uniqueId } from 'eggmail-ui';
import type { Action, Child, Live, May } from 'eggmail-ui';
import type { Choice } from './SelectField';
import { Button, Problem } from './ui';
import type { FieldIds } from './ui';

interface SectionProps {
  title: string;
  about?: Child;
  children: Child;
}

export function SettingsSection({ title, about, children }: SectionProps) {
  const headingId = uniqueId();
  return (
    <section class="settings-section" aria-labelledby={headingId}>
      <div class="settings-intro">
        <h2 id={headingId}>{title}</h2>
        {about && <p>{about}</p>}
      </div>
      <div class="card">{children}</div>
    </section>
  );
}

interface SettingsFormProps extends SectionProps {
  save: Action<[], unknown>;
  changeCount: Live<number>;
  onDiscard: () => void;
  isExplained?: Live<boolean>;
  note?: Live<string | null>;
}

export function SettingsForm({ title, about, children, save, changeCount, onDiscard, isExplained, note }: SettingsFormProps) {
  const discard = () => {
    save.clearError();
    onDiscard();
  };
  const submit = (e: Event) => {
    e.preventDefault();
    void save.run();
  };
  return (
    <SettingsSection title={title} about={about}>
      <form onSubmit={submit} noValidate aria-label={title}>
        {children}
        <Problem of={() => (isExplained?.() ? undefined : save.error())} />
        <div class="card-foot">
          <span class="hint" role="status">
            {() => (changeCount() > 0 ? `Not saved yet: ${changeCount()} ${changeCount() === 1 ? 'change' : 'changes'}` : note?.())}
          </span>
          <div class="row card-foot-end">
            {() =>
              changeCount() > 0 && (
                <Button variant="ghost" onClick={discard}>
                  Discard
                </Button>
              )
            }
            <Button type="submit" variant="primary" busy={save.isBusy} disabled={() => changeCount() === 0}>
              Save
            </Button>
          </div>
        </div>
      </form>
    </SettingsSection>
  );
}

interface SettingRowProps {
  label: string;
  title?: string;
  hint?: Child;
  error?: May<string | undefined>;
  size?: 'small' | 'stacked';
  children: (ids: FieldIds) => Child;
}

export function SettingRow({ label, title, hint, error, size, children }: SettingRowProps) {
  const id = uniqueId();
  const problem = () => read(error);
  const described = classes(hint ? `${id}-hint` : null, () => problem() && `${id}-err`);
  return (
    <div class={classes('setting-row', size === 'stacked' && 'is-stacked', () => problem() && 'field-error')}>
      <div class="setting-text">
        {title && <span class="label">{title}</span>}
        <label class={title ? 'setting-key' : 'label'} for={id}>
          {label}
        </label>
        {hint && (
          <span class="hint" id={`${id}-hint`}>
            {hint}
          </span>
        )}
        {() =>
          problem() && (
            <span class="error-text" id={`${id}-err`}>
              {problem()}
            </span>
          )
        }
      </div>
      <div class={classes('setting-control', size && `is-${size}`)}>
        {children({ id, describedBy: () => described() || undefined, invalid: () => (problem() ? true : undefined) })}
      </div>
    </div>
  );
}

interface SwitchRowProps {
  label: string;
  hint?: Child;
  checked: May<boolean>;
  onChange: (isOn: boolean) => void;
  disabled?: May<boolean | undefined>;
}

export function SwitchRow({ label, hint, checked, onChange, disabled }: SwitchRowProps) {
  return (
    <SettingRow label={label} hint={hint} size="small">
      {({ id, describedBy }) => (
        <input
          id={id}
          type="checkbox"
          role="switch"
          class="switch"
          checked={checked}
          disabled={() => !!read(disabled)}
          aria-describedby={describedBy}
          onChange={(e) => onChange(e.currentTarget.checked)}
        />
      )}
    </SettingRow>
  );
}

interface SelectRowProps<T extends string> {
  label: string;
  hint?: Child;
  value: Live<T>;
  choices: readonly Choice<T>[];
  onChange: (value: T) => void;
}

export function SelectRow<T extends string>({ label, hint, value, choices, onChange }: SelectRowProps<T>) {
  return (
    <SettingRow label={label} hint={hint}>
      {({ id, describedBy }) => (
        <select id={id} class="select" value={value} aria-describedby={describedBy} onChange={(e) => onChange(e.currentTarget.value as T)}>
          {choices.map((choice) => (
            <option value={choice.value}>{choice.label}</option>
          ))}
        </select>
      )}
    </SettingRow>
  );
}

interface NumberRowProps {
  label: string;
  unit: string;
  hint?: Child;
  value: May<string>;
  min?: number;
  max?: number;
  onInput: (value: string) => void;
  error?: May<string | undefined>;
}

export function NumberRow({ label, unit, hint, value, min, max, onInput, error }: NumberRowProps) {
  return (
    <SettingRow label={label} hint={hint} error={error}>
      {({ id, describedBy, invalid }) => (
        <span class="input-group">
          <input
            id={id}
            class="input"
            type="number"
            min={min}
            max={max}
            value={value}
            aria-describedby={describedBy}
            aria-invalid={invalid}
            onInput={(e) => onInput(e.currentTarget.value)}
          />
          <span class="input-affix">{unit}</span>
        </span>
      )}
    </SettingRow>
  );
}
