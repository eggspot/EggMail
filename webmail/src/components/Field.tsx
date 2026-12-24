import type { ComponentChildren, InputHTMLAttributes } from 'preact';
import { useId, useState } from 'preact/hooks';
import { useText } from '../i18n';
import { IconButton } from './Button';

interface FieldProps extends Omit<InputHTMLAttributes<HTMLInputElement>, 'label' | 'onInput'> {
  label: string;
  hint?: ComponentChildren;
  problem?: string;
  onChangeText: (text: string) => void;
}

export function Field({ label, hint, problem, onChangeText, class: extra, ...input }: FieldProps) {
  const id = useId();
  const described = [hint && `${id}-hint`, problem && `${id}-problem`].filter(Boolean).join(' ');
  return (
    <div class={['field', problem && 'is-invalid', extra].filter(Boolean).join(' ')}>
      <label class="label" for={id}>
        {label}
      </label>
      <input
        class="input"
        type="text"
        {...input}
        id={id}
        aria-invalid={problem ? true : undefined}
        aria-describedby={described || undefined}
        onInput={(event) => onChangeText(event.currentTarget.value)}
      />
      <FieldNotes id={id} hint={hint} problem={problem} />
    </div>
  );
}

function FieldNotes({ id, hint, problem }: { id: string; hint?: ComponentChildren; problem?: string }) {
  return (
    <>
      {hint && (
        <span class="hint" id={`${id}-hint`}>
          {hint}
        </span>
      )}
      {problem && (
        <span class="error-text" id={`${id}-problem`} role="alert">
          {problem}
        </span>
      )}
    </>
  );
}

export function PasswordField({ label, hint, problem, onChangeText, ...input }: FieldProps) {
  const id = useId();
  const { signIn } = useText();
  const [isShown, setIsShown] = useState(false);
  return (
    <div class={`field${problem ? ' is-invalid' : ''}`}>
      <label class="label" for={id}>
        {label}
      </label>
      <div class="input-group">
        <input
          class="input"
          {...input}
          type={isShown ? 'text' : 'password'}
          id={id}
          aria-invalid={problem ? true : undefined}
          aria-describedby={problem ? `${id}-problem` : undefined}
          onInput={(event) => onChangeText(event.currentTarget.value)}
        />
        <IconButton
          icon="eye"
          label={isShown ? signIn.hidePassword : signIn.showPassword}
          aria-pressed={isShown}
          onClick={() => setIsShown(!isShown)}
        />
      </div>
      <FieldNotes id={id} hint={hint} problem={problem} />
    </div>
  );
}

export function CheckField({ label, hint, isOn, isDisabled, onChange }: {
  label: ComponentChildren;
  hint?: ComponentChildren;
  isOn: boolean;
  isDisabled?: boolean;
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
