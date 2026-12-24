import { action, derived, state } from 'eggmail-ui';
import type { Child } from 'eggmail-ui';
import { account } from '../../../web-shared/account';
import type { SecondStep } from '../../../web-shared/account';
import { answerWithPasskey, hasPasskeys, isRefusedByPerson } from '../../../web-shared/passkeys';
import { friendlyMessage, isCode } from '../api/errorMessages';
import { Button, TextField } from './ui';

export function passkeyMessage(error: unknown): string {
  return isRefusedByPerson(error) ? 'No passkey was used. Try again, or choose another way.' : friendlyMessage(error);
}

export function SecondStepForm({ step, onDone, onCancel }: { step: SecondStep; onDone: () => Promise<void>; onCancel: () => void }) {
  const canUsePasskey = !!step.passkey && hasPasskeys();
  const canUseCode = step.kinds.includes('authenticator_app');
  const way = state<'code' | 'recovery' | 'passkey'>(canUsePasskey ? 'passkey' : canUseCode ? 'code' : 'recovery');
  const code = state('');
  const finish = action(async () => {
    if (way() === 'passkey' && step.passkey) await account.finishSignIn({ passkey: await answerWithPasskey(step.passkey) });
    else await account.finishSignIn(way() === 'code' ? { code: code().replace(/\s/g, '') } : { recoveryCode: code().trim() });
    await onDone();
  });
  const refusal = derived(() => {
    const error = finish.error();
    if (error === undefined) return undefined;
    return isCode(error, 'unauthorized') ? 'That is not correct, or it took too long. Try again.' : passkeyMessage(error);
  });
  const choose = (next: 'code' | 'recovery' | 'passkey') => {
    finish.clearError();
    code.set('');
    way.set(next);
  };
  const submit = async (e: Event) => {
    e.preventDefault();
    await finish.run();
    if (finish.error() !== undefined) code.set('');
  };
  const question = (): Child => {
    if (way() === 'passkey') return <p>Confirm with your passkey: a fingerprint, your face, the PIN of this device, or a security key.</p>;
    if (way() === 'code') {
      return (
        <TextField
          label="Code from your authenticator app"
          value={code}
          onInput={code.set}
          autocomplete="one-time-code"
          inputMode="numeric"
          maxLength={9}
          autofocus
        />
      );
    }
    return <TextField label="Recovery code" value={code} onInput={code.set} autocomplete="off" spellcheck={false} maxLength={40} autofocus hint="One of the codes you saved when you set up the second step. Each works once." />;
  };
  return (
    <form class="stack" onSubmit={submit} noValidate>
      <h2>Second step</h2>
      {question}
      {() => refusal() && (
        <div class="notice notice-bad" role="alert">
          {refusal()}
        </div>
      )}
      <Button type="submit" variant="primary" busy={finish.isBusy} disabled={() => way() !== 'passkey' && !code().trim()}>
        {() => (way() === 'passkey' ? 'Use passkey' : 'Sign in')}
      </Button>
      {() => canUsePasskey && way() !== 'passkey' && <Button onClick={() => choose('passkey')}>Use a passkey</Button>}
      {() => canUseCode && way() !== 'code' && <Button onClick={() => choose('code')}>Use a code from the app</Button>}
      {() => way() !== 'recovery' && <Button onClick={() => choose('recovery')}>Use a recovery code</Button>}
      <Button variant="ghost" onClick={onCancel}>
        Start again
      </Button>
    </form>
  );
}
