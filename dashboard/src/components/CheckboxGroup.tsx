import { classes, read, uniqueId } from 'eggmail-ui';
import type { Child, Live, May } from 'eggmail-ui';

interface CheckboxGroupProps {
  legend: string;
  options: readonly string[];
  selected: Live<string[]>;
  onChange: (next: string[]) => void;
  error?: May<string | undefined>;
  hint?: Child;
  describe?: (option: string) => string | undefined;
}

export function CheckboxGroup({ legend, options, selected, onChange, error, hint, describe }: CheckboxGroupProps) {
  const id = uniqueId();
  const problem = () => read(error);
  const described = classes(hint ? `${id}-hint` : null, () => problem() && `${id}-err`);
  const toggle = (option: string, isOn: boolean) =>
    onChange(isOn ? [...selected(), option] : selected().filter((other) => other !== option));
  return (
    <fieldset aria-describedby={() => described() || undefined} class={() => (problem() ? 'field-error' : undefined)}>
      <legend>{legend}</legend>
      <div class="stack">
        {options.map((option, i) => {
          const note = describe?.(option);
          return (
            <div class="check-field">
              <input
                type="checkbox"
                id={`${id}-${i}`}
                checked={() => selected().includes(option)}
                onChange={(e) => toggle(option, e.currentTarget.checked)}
              />
              <label for={`${id}-${i}`}>
                <code>{option}</code>
                {note && [' ', <span class="muted small">{note}</span>]}
              </label>
            </div>
          );
        })}
      </div>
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
    </fieldset>
  );
}
