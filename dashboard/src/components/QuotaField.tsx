import type { May } from 'eggmail-ui';
import { TextField } from './ui';

interface QuotaFieldProps {
  label?: string;
  value: May<string>;
  onInput: (text: string) => void;
  error?: May<string | undefined>;
  hint: string;
}

export function QuotaField({ label = 'Storage limit in GiB (optional)', ...field }: QuotaFieldProps) {
  return <TextField label={label} {...field} inputMode="decimal" autocomplete="off" placeholder="50" />;
}
