import { read, uniqueId } from 'eggmail-ui';
import type { Live, May } from 'eggmail-ui';

export interface Option<T extends string> {
  value: T;
  label: string;
  about?: string;
}

interface ChoiceListProps<T extends string> {
  label: string;
  value: Live<T>;
  choices: readonly Option<T>[];
  onChange: (value: T) => void;
  error?: May<string | undefined>;
}

export function ChoiceList<T extends string>({ label, value, choices, onChange, error }: ChoiceListProps<T>) {
  const name = uniqueId();
  return (
    <fieldset class="choice-list" aria-invalid={() => !!read(error) || undefined}>
      <legend class="label">{label}</legend>
      {choices.map((choice) => (
        <label class="choice">
          <input
            type="radio"
            name={name}
            value={choice.value}
            aria-label={choice.label}
            checked={() => value() === choice.value}
            onChange={() => onChange(choice.value)}
          />
          <span>
            <span class="choice-title">{choice.label}</span>
            {choice.about && <span class="hint">{choice.about}</span>}
          </span>
        </label>
      ))}
      {() => read(error) && <div class="error-text">{read(error)}</div>}
    </fieldset>
  );
}
