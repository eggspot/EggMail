import { TextField } from './ui';

export function QuotaField({ label = 'Storage limit in GiB (optional)', value, onInput, error, hint }: { label?: string; value: string; onInput: (text: string) => void; error?: string; hint: string }) {
  return <TextField label={label} value={value} onInput={onInput} error={error} hint={hint} inputMode="decimal" autocomplete="off" placeholder="50" />;
}
