import { action, state } from 'eggmail-ui';
import { ApiError } from '../api/mail';
import { useText } from '../i18n';
import { problemText } from '../lib/errors';
import { useApp } from '../state/app';
import { ProblemBanner } from './Banner';
import { Button } from './Button';
import { PasswordField } from './Field';

const SHORTEST = 10;

function isAbout(error: unknown, field: string): boolean {
  return error instanceof ApiError && error.fieldErrors.some((each) => each.field === field);
}

export function PasswordForm({ onDone, onCancel }: { onDone: () => void; onCancel?: () => void }) {
  const { session } = useApp();
  const texts = useText();
  const { password } = texts;
  const current = state('');
  const next = state('');
  const again = state('');
  const isChecked = state(false);
  const save = action(async () => {
    await session.changePassword(current(), next());
    onDone();
  });
  const nextProblem = () => {
    if (next().length < SHORTEST) return password.tooShort;
    return next() === current() ? password.same : undefined;
  };
  const againProblem = () => (next() === again() ? undefined : password.different);
  const isWrong = () => isAbout(save.error(), 'currentPassword');
  const refusedNext = () => (isAbout(save.error(), 'newPassword') ? problemText(save.error(), texts) : undefined);
  const otherProblem = () => (isWrong() || refusedNext() ? undefined : save.error());
  return (
    <form
      onSubmit={(event) => {
        event.preventDefault();
        isChecked.set(true);
        if (current() && !nextProblem() && !againProblem()) void save.run();
      }}
    >
      <ProblemBanner error={otherProblem} />
      <PasswordField
        label={password.current}
        autocomplete="current-password"
        required
        value={current}
        problem={() => (isWrong() ? password.wrong : undefined)}
        onChangeText={current.set}
      />
      <PasswordField
        label={password.next}
        autocomplete="new-password"
        hint={password.tooShort}
        value={next}
        problem={() => (isChecked() ? (nextProblem() ?? refusedNext()) : undefined)}
        onChangeText={next.set}
      />
      <PasswordField
        label={password.again}
        autocomplete="new-password"
        value={again}
        problem={() => (isChecked() ? againProblem() : undefined)}
        onChangeText={again.set}
      />
      <div class="button-row button-row-end">
        {onCancel && <Button onClick={onCancel}>{texts.cancel}</Button>}
        <Button kind="primary" type="submit" isBusy={save.isBusy}>
          {password.submit}
        </Button>
      </div>
    </form>
  );
}
