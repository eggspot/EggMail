import { action, derived, state } from 'eggmail-ui';
import type { Child } from 'eggmail-ui';
import { account } from '../../../web-shared/account';
import type { SecondStep } from '../../../web-shared/account';
import { answerWithPasskey, hasPasskeys, isRefusedByPerson } from '../../../web-shared/passkeys';
import type { Texts } from '../i18n';
import { useText } from '../i18n';
import { hasStatus, problemText } from '../lib/errors';
import { Banner } from './Banner';
import { Button } from './Button';
import { Field } from './Field';

type Way = 'code' | 'recovery' | 'passkey';

export function passkeyProblem(error: unknown, texts: Texts): string {
  return isRefusedByPerson(error) ? texts.secondStep.noPasskey : problemText(error, texts);
}

interface SecondStepProps {
  step: SecondStep;
  onDone: () => Promise<void>;
  onCancel: () => void;
}

export function SecondStepForm({ step, onDone, onCancel }: SecondStepProps) {
  const texts = useText();
  const { secondStep: words } = texts;
  const { passkey } = step;
  const canUsePasskey = passkey !== null && hasPasskeys();
  const canUseCode = step.kinds.includes('authenticator_app');
  const way = state<Way>(canUsePasskey ? 'passkey' : canUseCode ? 'code' : 'recovery');
  const code = state('');
  const finish = action(async () => {
    if (way() === 'passkey' && passkey) await account.finishSignIn({ passkey: await answerWithPasskey(passkey) });
    else if (way() === 'code') await account.finishSignIn({ code: code().replace(/\s/g, '') });
    else await account.finishSignIn({ recoveryCode: code().trim() });
    await onDone();
  });
  const refusal = derived(() => {
    const error = finish.error();
    if (error === undefined) return undefined;
    return hasStatus(error, 401) ? words.wrong : passkeyProblem(error, texts);
  });
  const choose = (next: Way) => {
    finish.clearError();
    code.set('');
    way.set(next);
  };
  const question = (): Child => {
    if (way() === 'passkey') return <p>{words.usePasskeyText}</p>;
    const isCode = way() === 'code';
    return (
      <Field
        label={isCode ? words.code : words.recoveryCode}
        hint={isCode ? undefined : words.recoveryHint}
        autocomplete={isCode ? 'one-time-code' : 'off'}
        inputMode={isCode ? 'numeric' : undefined}
        maxLength={40}
        autofocus
        value={code}
        onChangeText={code.set}
      />
    );
  };
  return (
    <form
      onSubmit={(event) => {
        event.preventDefault();
        void finish.run();
      }}
    >
      {() => refusal() && <Banner kind="bad">{refusal()}</Banner>}
      {question}
      <Button
        kind="primary"
        size="lg"
        class="btn-block"
        type="submit"
        isBusy={finish.isBusy}
        disabled={() => way() !== 'passkey' && !code().trim()}
      >
        {() => (way() === 'passkey' ? words.usePasskey : texts.signIn.submit)}
      </Button>
      {() => canUsePasskey && way() !== 'passkey' && <Button kind="ghost" onClick={() => choose('passkey')}>{words.usePasskey}</Button>}
      {() => canUseCode && way() !== 'code' && <Button kind="ghost" onClick={() => choose('code')}>{words.useCode}</Button>}
      {() => way() !== 'recovery' && <Button kind="ghost" onClick={() => choose('recovery')}>{words.useRecovery}</Button>}
      <Button kind="ghost" onClick={onCancel}>
        {words.startAgain}
      </Button>
    </form>
  );
}
