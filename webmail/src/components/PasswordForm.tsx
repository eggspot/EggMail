import { useState } from 'preact/hooks';
import { ApiError } from '../api/mail';
import { useText } from '../i18n';
import { problemText } from '../lib/errors';
import { useAction } from '../lib/hooks';
import { useApp } from '../state/app';
import { Banner } from './Banner';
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
  const [current, setCurrent] = useState('');
  const [next, setNext] = useState('');
  const [again, setAgain] = useState('');
  const [isChecked, setIsChecked] = useState(false);
  const save = useAction(async () => {
    await session.changePassword(current, next);
    onDone();
  });
  const nextProblem = next.length < SHORTEST ? password.tooShort : next === current ? password.same : undefined;
  const againProblem = next === again ? undefined : password.different;
  const isWrong = isAbout(save.error, 'currentPassword');
  const refusedNext = isAbout(save.error, 'newPassword') ? problemText(save.error, texts) : undefined;
  return (
    <form
      onSubmit={(event) => {
        event.preventDefault();
        setIsChecked(true);
        if (current && !nextProblem && !againProblem) void save.run();
      }}
    >
      {!!save.error && !isWrong && !refusedNext && <Banner kind="bad">{problemText(save.error, texts)}</Banner>}
      <PasswordField
        label={password.current}
        autocomplete="current-password"
        required
        value={current}
        problem={isWrong ? password.wrong : undefined}
        onChangeText={setCurrent}
      />
      <PasswordField
        label={password.next}
        autocomplete="new-password"
        hint={password.tooShort}
        value={next}
        problem={isChecked ? (nextProblem ?? refusedNext) : undefined}
        onChangeText={setNext}
      />
      <PasswordField
        label={password.again}
        autocomplete="new-password"
        value={again}
        problem={isChecked ? againProblem : undefined}
        onChangeText={setAgain}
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
