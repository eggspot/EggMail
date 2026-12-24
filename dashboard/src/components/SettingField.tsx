import type { Live, May } from 'eggmail-ui';
import type { SettingItem } from '../api/types';
import { Chip, Field } from './ui';

export const KEEP_FOREVER_KEYS = [
  'Retention:MetadataDays',
  'Webhooks:OutboxRetentionDays',
  'Webhooks:AttemptLogDays',
  'Stats:HourlyRetentionDays',
  'Stats:DailyRetentionDays',
  'Retention:UsageDays',
];

export type DraftValue = string | number | boolean | null;

export function validateSetting(item: SettingItem, value: DraftValue): string | undefined {
  if (item.type === 'number') {
    const text = String(value ?? '').trim();
    if (!/^\d+$/.test(text)) return 'Enter a whole number, 0 or greater.';
    const n = Number(text);
    if (item.key === 'Content:RetentionDays' && (n < 6 || n > 30)) return 'Content retention must be between 6 and 30 days. There is no unlimited value.';
  }
  if (item.type === 'enum' && item.options && !item.options.includes(String(value))) return `Choose one of: ${item.options.join(', ')}.`;
  return undefined;
}

export function isKeepForever(item: SettingItem, value: DraftValue): boolean {
  return KEEP_FOREVER_KEYS.includes(item.key) && String(value).trim() === '0';
}

interface SettingFieldProps {
  item: SettingItem;
  value: Live<DraftValue>;
  onChange: (v: DraftValue) => void;
  error?: May<string | undefined>;
}

export function SettingField({ item, value, onChange, error }: SettingFieldProps) {
  const locked = !!item.locked;
  const text = () => String(value() ?? '');
  const lockNote = locked && <Chip tone="neutral">Locked by deployment configuration</Chip>;
  const hint = (
    <>
      {item.description}
      {locked && <> This value is set by deployment configuration and cannot be changed here.</>}
      {item.requiresRestart && !locked && <> Takes effect the next time the server starts.</>}
    </>
  );

  const control = ({ id, describedBy, invalid }: { id: string; describedBy: Live<string | undefined>; invalid: Live<true | undefined> }) => {
    const common = { id, 'aria-describedby': describedBy, 'aria-invalid': invalid };
    if (item.type === 'boolean') {
      return (
        <div class="check">
          <input {...common} type="checkbox" checked={() => value() === true} disabled={locked} onChange={(e) => onChange(e.currentTarget.checked)} />
          <span>{() => (value() === true ? 'Enabled' : 'Disabled')}</span>
          {lockNote}
        </div>
      );
    }
    if (item.type === 'enum') {
      return [
        <select {...common} value={text} disabled={locked} onChange={(e) => onChange(e.currentTarget.value)}>
          {(item.options ?? []).map((option) => (
            <option value={option}>{option}</option>
          ))}
        </select>,
        lockNote,
      ];
    }
    const numeric = item.type === 'number' ? { type: 'number', min: 0, inputMode: 'numeric' } : { type: 'text' };
    return [
      <input {...common} {...numeric} value={text} readOnly={locked} onInput={(e) => onChange(e.currentTarget.value)} />,
      lockNote,
      () =>
        isKeepForever(item, value()) && (
          <div class="notice notice-warn" role="status">
            0 keeps data forever; disk use grows without bound and cleanup is manual.
          </div>
        ),
    ];
  };

  return (
    <div class="setting">
      <Field label={item.key} error={error} hint={hint}>
        {control}
      </Field>
    </div>
  );
}
