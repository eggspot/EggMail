import { action, derived, state, useLocation } from 'eggmail-ui';
import { Icon } from '../../../web-shared/components/Icon';
import { account } from '../../../web-shared/account';
import type { SecondStep } from '../../../web-shared/account';
import { answerWithPasskey, hasPasskeys } from '../../../web-shared/passkeys';
import { api } from '../api/endpoints';
import { friendlyMessage, isCode } from '../api/errorMessages';
import { Button, TextField } from '../components/ui';
import { ThemeToggle } from '../components/Layout';
import { SecondStepForm, passkeyMessage } from '../components/SecondStep';
import { ApiError } from '../api/client';
import { pageTitle } from '../lib/hooks';
import { signInProblem, withoutSignInProblem } from '../lib/signInProblems';
import { useApp } from '../state/app';

export default function Login() {
  pageTitle('Sign in');
  const { login, enter, signInNotice, capabilities } = useApp();
  const { url, query } = useLocation();
  const user = state('');
  const password = state('');
  const step = state<SecondStep | null>(null);
  const isCompanyNeeded = (error: unknown) => error instanceof ApiError && error.reason === 'company_sign_in_required';
  const signIn = action(async () => {
    try {
      step.set(await login(user().trim(), password()));
    } catch (error) {
      if (!isCompanyNeeded(error)) throw error;
      window.location.assign(account.companySignInAddress(user().trim(), withoutSignInProblem(url())));
    }
  });
  const usePasskey = action(async () => {
    const question = await account.startPasskeySignIn();
    await account.signInWithPasskey(await answerWithPasskey(question));
    await enter();
  });
  const useCompany = action(async () => {
    const address = user().trim();
    try {
      await account.companySignIn(address);
    } catch (error) {
      throw isCode(error, 'not_found') ? new Error('This company signs in with a password here.') : error;
    }
    window.location.assign(account.companySignInAddress(address, withoutSignInProblem(url())));
  });
  const refusal = derived(() => {
    if (useCompany.error() !== undefined) return friendlyMessage(useCompany.error());
    if (usePasskey.error() !== undefined) return passkeyMessage(usePasskey.error());
    const error = signIn.error();
    if (error === undefined) return signInProblem(query());
    return isCode(error, 'unauthorized') ? 'The user name or password is not correct.' : friendlyMessage(error);
  });

  const submit = async (e: Event) => {
    e.preventDefault();
    usePasskey.clearError();
    useCompany.clearError();
    await signIn.run();
    if (signIn.error() !== undefined) password.set('');
  };
  const again = () => {
    password.set('');
    step.set(null);
  };

  const form = () => (
    <form onSubmit={submit} class="stack" noValidate>
      <TextField label="User" value={user} onInput={user.set} autocomplete="username webauthn" required autofocus />
      <TextField label="Password" type="password" value={password} onInput={password.set} autocomplete="current-password" required />
      {() =>
        refusal() && (
          <div class="banner banner-bad" role="alert">
            {refusal()}
          </div>
        )
      }
      <Button type="submit" variant="primary" busy={signIn.isBusy} disabled={() => !user() || !password()}>
        {() => (signIn.isBusy() ? 'Signing in...' : 'Sign in')}
      </Button>
      {hasPasskeys() && (
        <Button onClick={() => void usePasskey.run()} busy={usePasskey.isBusy}>
          Use a passkey
        </Button>
      )}
      <Button onClick={() => void useCompany.run()} busy={useCompany.isBusy} disabled={() => !user().includes('@')}>
        Use the sign-in of my company
      </Button>
      {() => {
        const external = capabilities()?.externalSignIn;
        return (
          external && (
            <a class="btn btn-outline" href={() => api.externalSignInAddress(withoutSignInProblem(url()))}>
              Sign in with {external.displayName}
            </a>
          )
        );
      }}
    </form>
  );

  return (
    <div class="login-wrap">
      <main class="login card" id="main">
        <div class="row between">
          <h1>
            <span class="brand-mark" aria-hidden="true">
              <Icon name="mail" />
            </span>
            EggMail
          </h1>
          <ThemeToggle />
        </div>
        <p class="muted">Sign in to the dashboard.</p>
        {() =>
          signInNotice() && (
            <div class="banner banner-warn" role="status">
              {signInNotice()}
            </div>
          )
        }
        {() => {
          const asked = step();
          return asked ? <SecondStepForm step={asked} onDone={enter} onCancel={again} /> : form();
        }}
      </main>
    </div>
  );
}
