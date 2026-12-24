import type { Child, May } from 'eggmail-ui';
import { Field } from './ui';

interface AreaFieldProps {
  label: string;
  value: May<string>;
  onInput: (value: string) => void;
  error?: May<string | undefined>;
  hint?: Child;
  rows?: number;
  placeholder?: string;
}

export function AreaField({ label, value, onInput, error, hint, rows = 4, placeholder }: AreaFieldProps) {
  return (
    <Field label={label} error={error} hint={hint}>
      {({ id, describedBy, invalid }) => (
        <textarea
          id={id}
          rows={rows}
          placeholder={placeholder}
          value={value}
          aria-describedby={describedBy}
          aria-invalid={invalid}
          onInput={(e) => onInput(e.currentTarget.value)}
        />
      )}
    </Field>
  );
}
