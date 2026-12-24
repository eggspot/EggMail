import { useState } from 'preact/hooks';
import { api } from '../api/endpoints';
import { fieldErrors } from '../api/errorMessages';
import type { DashboardUser } from '../api/types';
import { useAction, useApi } from '../lib/hooks';
import { Button, Dialog, ErrorNotice, Loading, TextField } from './ui';

export function ExternalLoginsDialog({ user, provider, providerName, onClose }: { user: DashboardUser; provider: string; providerName: string; onClose: () => void }) {
  const { data, error, reload } = useApi(() => api.user(user.id), [user.id]);
  const [subject, setSubject] = useState('');
  const linked = data?.externalLogins?.find((login) => login.provider === provider);
  const link = useAction(async () => {
    await api.linkExternalLogin(user.id, provider, subject.trim());
    setSubject('');
    reload();
  });
  const unlink = useAction(async () => {
    await api.unlinkExternalLogin(user.id, provider);
    reload();
  });
  const subjectError = fieldErrors(link.error).subject;
  const failure = subjectError ? unlink.error : (link.error ?? unlink.error);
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
        {!data && error === undefined && <Loading />}
        {error !== undefined && <ErrorNotice error={error} onRetry={reload} />}
        {data && !linked && <p>Not linked yet: {user.userName} can sign in here only with a password.</p>}
        {linked && (
          <div class="row between">
            <span>
              Linked to <code>{linked.subject}</code>
            </span>
            <Button class="btn-small" variant="danger" busy={unlink.busy} onClick={() => void unlink.run()}>
              Remove link
            </Button>
          </div>
        )}
        <TextField
          label={`Id of the person at ${providerName}`}
          value={subject}
          onInput={setSubject}
          error={subjectError}
          maxLength={255}
          autocomplete="off"
          spellcheck={false}
          hint="The value the service sends as “sub”. An email address does not link anybody."
        />
        {failure !== undefined && <ErrorNotice error={failure} />}
        <div class="row end">
          <Button onClick={onClose}>Close</Button>
          <Button type="submit" variant="primary" busy={link.busy} disabled={!subject.trim()}>
            {linked ? 'Replace link' : 'Link account'}
          </Button>
        </div>
      </form>
    </Dialog>
  );
}
