import { action, derived, state, useLocation } from 'eggmail-ui';
import { session as sessionApi } from '../../api/mail';
import { AuthPage } from '../../components/AuthPage';
import { Banner, ProblemBanner } from '../../components/Banner';
import { Button } from '../../components/Button';
import { CheckField, Field, PasswordField } from '../../components/Field';
import { Icon } from '../../components/Icon';
import { useText } from '../../i18n';
import { hasStatus } from '../../lib/errors';
import { pageTitle } from '../../lib/hooks';
import { observed } from '../../lib/observable';
import { useApp } from '../../state/app';

const PROBLEM = 'signInError';

function pageWithoutProblem(url: string): string {
  const [path = '/mail/', query = ''] = url.split('?', 2);
  const kept = new URLSearchParams(query);
  kept.delete(PROBLEM);
  const text = kept.toString();
  return text ? `${path}?${text}` : path;
}

export function SignIn({ isAgain }: { isAgain?: boolean }) {
  const { session } = useApp();
  const texts = useText();
  const { signIn } = texts;
  const { url, query } = useLocation();
  const external = observed(session, ({ capabilities }) => capabilities?.externalSignIn);
  const user = state(session.me?.user ?? '');
  const password = state('');
  const isRemembered = state(true);
  const isChecked = state(false);
  const submit = action(() => session.signIn(user().trim(), password(), isRemembered()));
  pageTitle(signIn.title);
  const isWrong = derived(() => hasStatus(submit.error(), 401));
  const returnedWith = derived(() => (submit.error() === undefined ? query()[PROBLEM] : undefined));
  const passwordProblem = () => {
    if (isWrong()) return signIn.wrong;
    return isChecked() && !password() ? signIn.needsPassword : undefined;
  };
  return (
    <AuthPage>
      <div>
        <h1>{isAgain ? signIn.again : signIn.title}</h1>
        <p class="muted">{isAgain ? signIn.againIntro : signIn.intro}</p>
      </div>
      {() => {
        const reason = returnedWith();
        return reason && <Banner kind="bad">{signIn.problems[reason] ?? signIn.problems.refused}</Banner>;
      }}
      <ProblemBanner error={() => (isWrong() ? undefined : submit.error())} />
      <form
        onSubmit={(event) => {
          event.preventDefault();
          isChecked.set(true);
          if (user().trim() && password()) void submit.run();
        }}
      >
        <Field
          label={signIn.user}
          autocomplete="username"
          autocapitalize="none"
          spellcheck={false}
          readOnly={isAgain}
          autofocus={!isAgain}
          value={user}
          problem={() => (isChecked() && !user().trim() ? signIn.needsUser : undefined)}
          onChangeText={user.set}
        />
        <PasswordField
          label={signIn.password}
          autocomplete="current-password"
          autofocus={isAgain}
          value={password}
          problem={passwordProblem}
          onChangeText={(typed) => {
            password.set(typed);
            submit.clearError();
          }}
        />
        <CheckField label={signIn.remember} isOn={isRemembered} onChange={isRemembered.set} />
        <Button kind="primary" size="lg" class="btn-block" type="submit" isBusy={submit.isBusy}>
          {signIn.submit}
        </Button>
      </form>
      {() => {
        const provider = external();
        if (!provider) return null;
        return (
          <>
            <div class="divider-text">{texts.or}</div>
            <a
              class="btn btn-secondary btn-lg btn-block"
              href={() => sessionApi.externalSignInAddress(pageWithoutProblem(url()), isRemembered())}
            >
              <Icon name="key" />
              {signIn.with(provider.displayName)}
            </a>
          </>
        );
      }}
      {isAgain && (
        <Button kind="ghost" class="btn-block" icon="sign-out" onClick={() => window.location.assign('/mail/')}>
          {signIn.signOut}
        </Button>
      )}
    </AuthPage>
  );
}
