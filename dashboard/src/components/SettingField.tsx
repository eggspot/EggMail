import type { Live, May } from 'eggmail-ui';
import type { SettingItem } from '../api/types';
import { SettingRow } from './settings';
import { Chip } from './ui';
import type { FieldIds } from './ui';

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

const ABBREVIATIONS = /\b(?:tls|smtp|mx|dns|ip|url)\b/gi;

function titleOf(key: string): string {
  const words = (key.split(':').at(-1) ?? key).replace(/([a-z])([A-Z])/g, '$1 $2').toLowerCase();
  return `${words.charAt(0).toUpperCase()}${words.slice(1)}`.replace(ABBREVIATIONS, (word) => word.toUpperCase());
}

interface SettingFieldProps {
  item: SettingItem;
  value: Live<DraftValue>;
  onChange: (v: DraftValue) => void;
  error?: May<string | undefined>;
}

export function SettingField({ item, value, onChange, error }: SettingFieldProps) {
  const locked = !!item.locked;
  const title = titleOf(item.key);
  const text = () => String(value() ?? '');
  const lockNote = locked && <Chip tone="neutral">Locked by deployment configuration</Chip>;
  const hint = (
    <>
      {item.description}
      {item.requiresRestart && !locked && <> Takes effect the next time the server starts.</>}
    </>
  );

  if (item.type === 'boolean') {
    return (
      <SettingRow title={title} label={item.key} hint={hint} error={error} size="small">
        {({ id, describedBy }) => (
          <>
            {lockNote}
            <input
              id={id}
              type="checkbox"
              role="switch"
              class="switch"
              checked={() => value() === true}
              disabled={locked}
              aria-describedby={describedBy}
              onChange={(e) => onChange(e.currentTarget.checked)}
            />
          </>
        )}
      </SettingRow>
    );
  }
  const control = ({ id, describedBy, invalid }: FieldIds) => {
    const common = { id, 'aria-describedby': describedBy, 'aria-invalid': invalid };
    if (item.type === 'enum') {
      return (
        <select {...common} class="select" value={text} disabled={locked} onChange={(e) => onChange(e.currentTarget.value)}>
          {(item.options ?? []).map((option) => (
            <option value={option}>{option}</option>
          ))}
        </select>
      );
    }
    const numeric = item.type === 'number' ? { type: 'number', min: 0, inputMode: 'numeric' } : { type: 'text' };
    return <input {...common} {...numeric} class="input" value={text} readOnly={locked} onInput={(e) => onChange(e.currentTarget.value)} />;
  };
  return (
    <SettingRow title={title} label={item.key} hint={hint} error={error}>
      {(ids) => (
        <div class="stack-tight">
          {control(ids)}
          {lockNote}
          {() =>
            isKeepForever(item, value()) && (
              <p class="hint" role="status">
                0 keeps data forever; disk use grows without bound and cleanup is manual.
              </p>
            )
          }
        </div>
      )}
    </SettingRow>
  );
}
