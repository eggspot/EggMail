import { action, derived, state, useLocation } from 'eggmail-ui';
import { api } from '../api/endpoints';
import { friendlyMessage, isCode } from '../api/errorMessages';
import { Button, TextField } from '../components/ui';
import { ThemeToggle } from '../components/Layout';
import { WarningBanner } from '../components/WarningBanner';
import { pageTitle } from '../lib/hooks';
import { signInProblem, withoutSignInProblem } from '../lib/signInProblems';
import { useApp } from '../state/app';

export default function Login() {
  pageTitle('Sign in');
  const { login, signInNotice, capabilities } = useApp();
  const { url, query } = useLocation();
  const user = state('');
  const password = state('');
  const signIn = action(() => login(user().trim(), password()));
  const refusal = derived(() => {
    const error = signIn.error();
    if (error === undefined) return signInProblem(query());
    return isCode(error, 'unauthorized') ? 'The user name or password is not correct.' : friendlyMessage(error);
  });

  const submit = async (e: Event) => {
    e.preventDefault();
    await signIn.run();
    if (signIn.error() !== undefined) password.set('');
  };

  return (
    <div class="login-wrap">
      <WarningBanner />
      <main class="login card" id="main">
        <div class="row between">
          <h1>
            <span class="brand-egg" aria-hidden="true" /> EggMail
          </h1>
          <ThemeToggle />
        </div>
        <p class="muted">Sign in to the dashboard.</p>
        {() =>
          signInNotice() && (
            <div class="notice notice-warn" role="status">
              {signInNotice()}
            </div>
          )
        }
        <form onSubmit={submit} class="stack" noValidate>
          <TextField label="User" value={user} onInput={user.set} autocomplete="username" required autofocus />
          <TextField label="Password" type="password" value={password} onInput={password.set} autocomplete="current-password" required />
          {() =>
            refusal() && (
              <div class="notice notice-bad" role="alert">
                {refusal()}
              </div>
            )
          }
          <Button type="submit" variant="primary" busy={signIn.isBusy} disabled={() => !user() || !password()}>
            {() => (signIn.isBusy() ? 'Signing in...' : 'Sign in')}
          </Button>
          {() => {
            const external = capabilities()?.externalSignIn;
            return (
              external && (
                <a class="btn" href={() => api.externalSignInAddress(withoutSignInProblem(url()))}>
                  Sign in with {external.displayName}
                </a>
              )
            );
          }}
        </form>
      </main>
    </div>
  );
}
