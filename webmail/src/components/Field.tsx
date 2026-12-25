import { classes, read, state, uniqueId } from 'eggmail-ui';
import type { Child, HtmlAttributes, Live, May } from 'eggmail-ui';
import { useText } from '../i18n';
import { IconButton } from './Button';

interface FieldProps extends Omit<HtmlAttributes<HTMLInputElement>, 'label' | 'onInput' | 'class' | 'id'> {
  label: string;
  hint?: Child;
  problem?: May<string | undefined>;
  class?: string;
  onChangeText: (text: string) => void;
}

export function Field({ label, hint, problem, onChangeText, class: extra, ...input }: FieldProps) {
  const id = uniqueId();
  const problemShown = () => read(problem);
  const described = classes(hint ? `${id}-hint` : null, () => problemShown() && `${id}-problem`);
  return (
    <div class={classes('field', () => problemShown() && 'is-invalid', extra)}>
      <label class="label" for={id}>
        {label}
      </label>
      <input
        class="input"
        type="text"
        {...input}
        id={id}
        aria-invalid={() => (problemShown() ? true : undefined)}
        aria-describedby={() => described() || undefined}
        onInput={(event) => onChangeText(event.currentTarget.value)}
      />
      <FieldNotes id={id} hint={hint} problem={problemShown} />
    </div>
  );
}

interface TextAreaProps extends Omit<HtmlAttributes<HTMLTextAreaElement>, 'label' | 'onInput' | 'class' | 'id'> {
  label: string;
  hint?: Child;
  problem?: May<string | undefined>;
  onChangeText: (text: string) => void;
}

export function TextArea({ label, hint, problem, onChangeText, ...input }: TextAreaProps) {
  const id = uniqueId();
  const problemShown = () => read(problem);
  const described = classes(hint ? `${id}-hint` : null, () => problemShown() && `${id}-problem`);
  return (
    <div class={classes('field', () => problemShown() && 'is-invalid')}>
      <label class="label" for={id}>
        {label}
      </label>
      <textarea
        class="textarea"
        {...input}
        id={id}
        aria-invalid={() => (problemShown() ? true : undefined)}
        aria-describedby={() => described() || undefined}
        onInput={(event) => onChangeText(event.currentTarget.value)}
      />
      <FieldNotes id={id} hint={hint} problem={problemShown} />
    </div>
  );
}

function FieldNotes({ id, hint, problem }: { id: string; hint?: Child; problem: Live<string | undefined> }) {
  return (
    <>
      {hint && (
        <span class="hint" id={`${id}-hint`}>
          {hint}
        </span>
      )}
      {() =>
        problem() && (
          <span class="error-text" id={`${id}-problem`} role="alert">
            {problem()}
          </span>
        )
      }
    </>
  );
}

export function PasswordField({ label, hint, problem, onChangeText, ...input }: Omit<FieldProps, 'class'>) {
  const id = uniqueId();
  const { signIn } = useText();
  const isShown = state(false);
  const problemShown = () => read(problem);
  return (
    <div class={classes('field', () => problemShown() && 'is-invalid')}>
      <label class="label" for={id}>
        {label}
      </label>
      <div class="input-group">
        <input
          class="input"
          {...input}
          type={() => (isShown() ? 'text' : 'password')}
          id={id}
          aria-invalid={() => (problemShown() ? true : undefined)}
          aria-describedby={() => (problemShown() ? `${id}-problem` : undefined)}
          onInput={(event) => onChangeText(event.currentTarget.value)}
        />
        <IconButton
          icon="eye"
          label={() => (isShown() ? signIn.hidePassword : signIn.showPassword)}
          aria-pressed={isShown}
          onClick={() => isShown.update((was) => !was)}
        />
      </div>
      <FieldNotes id={id} hint={hint} problem={problemShown} />
    </div>
  );
}

export function CheckField({ label, hint, isOn, isDisabled, onChange }: {
  label: Child;
  hint?: Child;
  isOn: May<boolean>;
  isDisabled?: May<boolean>;
  onChange: (isOn: boolean) => void;
}) {
  return (
    <label class="check">
      <input
        type="checkbox"
        checked={isOn}
        disabled={isDisabled}
        onChange={(event) => onChange(event.currentTarget.checked)}
      />
      <span class="check-text">
        <span>{label}</span>
        {hint && <span class="hint">{hint}</span>}
      </span>
    </label>
  );
}
