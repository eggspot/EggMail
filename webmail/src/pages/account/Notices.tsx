import { action } from 'eggmail-ui';
import { surroundings } from '../../../../web-shared/surroundings';
import { AuthPage } from '../../components/AuthPage';
import { Button } from '../../components/Button';
import { DialogView } from '../../components/DialogView';
import { PasswordForm } from '../../components/PasswordForm';
import { Placeholder } from '../../components/Placeholder';
import { SecondFactors } from '../../components/SecondFactors';
import { useText } from '../../i18n';
import { pageTitle } from '../../lib/hooks';
import { useApp } from '../../state/app';

function SignOutButton() {
  const { session } = useApp();
  const { signIn } = useText();
  if (surroundings().isEmbedded) return null;
  const signOut = action(() => session.signOut());
  return (
    <Button kind="ghost" class="btn-block" icon="sign-out" isBusy={signOut.isBusy} onClick={() => void signOut.run()}>
      {signIn.signOut}
    </Button>
  );
}

export function PasswordChange() {
  const { toasts } = useApp();
  const { password } = useText();
  pageTitle(password.title);
  return (
    <AuthPage>
      <div>
        <h1>{password.title}</h1>
        <p class="muted">{password.intro}</p>
      </div>
      <PasswordForm onDone={() => toasts.show(password.changed)} />
      <SignOutButton />
    </AuthPage>
  );
}

export function SecondStepSetup() {
  const { session } = useApp();
  const { security } = useText();
  pageTitle(security.needed);
  return (
    <AuthPage isWide>
      <div>
        <h1>{security.needed}</h1>
        <p class="muted">{security.neededText}</p>
      </div>
      <SecondFactors onChanged={() => void session.load()} />
      <SignOutButton />
      <DialogView />
    </AuthPage>
  );
}

export function Unreachable({ onRetry }: { onRetry: () => void }) {
  const { unreachable, tryAgain } = useText();
  pageTitle(unreachable.title);
  return (
    <AuthPage>
      <Placeholder icon="offline" title={unreachable.title} text={unreachable.text}>
        <Button kind="primary" onClick={onRetry}>
          {tryAgain}
        </Button>
      </Placeholder>
    </AuthPage>
  );
}

export function Administrator() {
  const { administrator } = useText();
  pageTitle(administrator.title);
  return (
    <AuthPage>
      <Placeholder icon="shield" title={administrator.title} text={administrator.text}>
        <a class="btn btn-primary" href="/">
          {administrator.open}
        </a>
      </Placeholder>
      <SignOutButton />
    </AuthPage>
  );
}

export function NoMailbox() {
  const { store } = useApp();
  const { noMailbox } = useText();
  const check = action(() => store.reloadMailboxes());
  pageTitle(noMailbox.title);
  return (
    <AuthPage>
      <Placeholder icon="mail" title={noMailbox.title} text={noMailbox.text}>
        <Button kind="primary" isBusy={check.isBusy} onClick={() => void check.run()}>
          {noMailbox.check}
        </Button>
      </Placeholder>
      <SignOutButton />
    </AuthPage>
  );
}
