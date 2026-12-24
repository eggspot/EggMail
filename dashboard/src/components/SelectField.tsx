import { read } from 'eggmail-ui';
import type { Child, Live, May } from 'eggmail-ui';
import { Field } from './ui';

export interface Choice<T extends string> {
  value: T;
  label: string;
}

interface SelectFieldProps<T extends string> {
  label: string;
  value: Live<T>;
  choices: May<readonly Choice<T>[]>;
  onChange: (value: T) => void;
  error?: May<string | undefined>;
  hint?: Child;
}

export function SelectField<T extends string>({ label, value, choices, onChange, error, hint }: SelectFieldProps<T>) {
  const shownValue = () => {
    read(choices);
    return value();
  };
  return (
    <Field label={label} error={error} hint={hint}>
      {({ id, describedBy, invalid }) => (
        <select
          id={id}
          value={shownValue}
          aria-describedby={describedBy}
          aria-invalid={invalid}
          onChange={(e) => onChange(e.currentTarget.value as T)}
        >
          {() => read(choices).map((choice) => <option value={choice.value}>{choice.label}</option>)}
        </select>
      )}
    </Field>
  );
}
