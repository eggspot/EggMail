import { action, derived, loaded, state } from 'eggmail-ui';
import { api } from '../api/endpoints';
import { fieldErrors } from '../api/errorMessages';
import type { DashboardUser } from '../api/types';
import { Button, Dialog, Loading, Problem, TextField } from './ui';

interface ExternalLoginsDialogProps {
  user: DashboardUser;
  provider: string;
  providerName: string;
  onClose: () => void;
}

export function ExternalLoginsDialog({ user, provider, providerName, onClose }: ExternalLoginsDialogProps) {
  const details = loaded(() => api.user(user.id));
  const subject = state('');
  const linked = derived(() => details.data()?.externalLogins?.find((login) => login.provider === provider));
  const isWaiting = derived(() => details.data() === undefined && details.error() === undefined);
  const isUnlinked = derived(() => details.data() !== undefined && linked() === undefined);
  const link = action(async () => {
    await api.linkExternalLogin(user.id, provider, subject().trim());
    subject.set('');
    details.reload();
  });
  const unlink = action(async () => {
    await api.unlinkExternalLogin(user.id, provider);
    details.reload();
  });
  const subjectError = () => fieldErrors(link.error()).subject;
  return (
    <Dialog title={`${providerName} account of ${user.userName}`} onClose={onClose}>
      <form
        class="stack"
        noValidate
        onSubmit={(e) => {
          e.preventDefault();
          void link.run();
        }}
      >
        {() => isWaiting() && <Loading />}
        <Problem of={details.error} onRetry={details.reload} />
        {() => isUnlinked() && <p>Not linked yet: {user.userName} can sign in here only with a password.</p>}
        {() => {
          const login = linked();
          if (!login) return null;
          return (
            <div class="row between">
              <span>
                Linked to <code>{login.subject}</code>
              </span>
              <Button class="btn-small" variant="danger" busy={unlink.isBusy} onClick={() => void unlink.run()}>
                Remove link
              </Button>
            </div>
          );
        }}
        <TextField
          label={`Id of the person at ${providerName}`}
          value={subject}
          onInput={subject.set}
          error={subjectError}
          maxLength={255}
          autocomplete="off"
          spellcheck={false}
          hint="The value the service sends as “sub”. An email address does not link anybody."
        />
        <Problem of={() => (subjectError() ? unlink.error() : (link.error() ?? unlink.error()))} />
        <div class="row end">
          <Button onClick={onClose}>Close</Button>
          <Button type="submit" variant="primary" busy={link.isBusy} disabled={() => !subject().trim()}>
            {() => (linked() ? 'Replace link' : 'Link account')}
          </Button>
        </div>
      </form>
    </Dialog>
  );
}
