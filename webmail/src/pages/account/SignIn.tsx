import { useState } from 'preact/hooks';
import { useLocation } from 'preact-iso';
import { session as sessionApi } from '../../api/mail';
import { AuthPage } from '../../components/AuthPage';
import { Banner } from '../../components/Banner';
import { Button } from '../../components/Button';
import { CheckField, Field, PasswordField } from '../../components/Field';
import { Icon } from '../../components/Icon';
import { useText } from '../../i18n';
import { hasStatus, problemText } from '../../lib/errors';
import { useAction, useTitle } from '../../lib/hooks';
import { useObserved } from '../../lib/observable';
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
  const external = useObserved(session, (state) => state.capabilities?.externalSignIn);
  const [user, setUser] = useState(session.me?.user ?? '');
  const [password, setPassword] = useState('');
  const [isRemembered, setIsRemembered] = useState(true);
  const [isChecked, setIsChecked] = useState(false);
  const submit = useAction(() => session.signIn(user.trim(), password, isRemembered));
  useTitle(signIn.title);
  const returnedWith = query[PROBLEM];
  const isWrong = hasStatus(submit.error, 401);
  const passwordProblem = isWrong ? signIn.wrong : isChecked && !password ? signIn.needsPassword : undefined;
  return (
    <AuthPage>
      <div>
        <h1>{isAgain ? signIn.again : signIn.title}</h1>
        <p class="muted">{isAgain ? signIn.againIntro : signIn.intro}</p>
      </div>
      {returnedWith && !submit.error && (
        <Banner kind="bad">{signIn.problems[returnedWith] ?? signIn.problems.refused}</Banner>
      )}
      {!!submit.error && !isWrong && <Banner kind="bad">{problemText(submit.error, texts)}</Banner>}
      <form
        onSubmit={(event) => {
          event.preventDefault();
          setIsChecked(true);
          if (user.trim() && password) void submit.run();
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
          problem={isChecked && !user.trim() ? signIn.needsUser : undefined}
          onChangeText={setUser}
        />
        <PasswordField
          label={signIn.password}
          autocomplete="current-password"
          autofocus={isAgain}
          value={password}
          problem={passwordProblem}
          onChangeText={(typed) => {
            setPassword(typed);
            submit.clearError();
          }}
        />
        <CheckField label={signIn.remember} isOn={isRemembered} onChange={setIsRemembered} />
        <Button kind="primary" size="lg" class="btn-block" type="submit" isBusy={submit.isBusy}>
          {signIn.submit}
        </Button>
      </form>
      {external && (
        <>
          <div class="divider-text">{texts.or}</div>
          <a
            class="btn btn-secondary btn-lg btn-block"
            href={sessionApi.externalSignInAddress(pageWithoutProblem(url), isRemembered)}
          >
            <Icon name="key" />
            {signIn.with(external.displayName)}
          </a>
        </>
      )}
      {isAgain && (
        <Button kind="ghost" class="btn-block" icon="sign-out" onClick={() => window.location.assign('/mail/')}>
          {signIn.signOut}
        </Button>
      )}
    </AuthPage>
  );
}
