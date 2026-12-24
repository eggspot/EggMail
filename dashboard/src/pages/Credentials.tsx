import { Each, action, derived, loaded, state } from 'eggmail-ui';
import { api } from '../api/endpoints';
import { fieldErrors } from '../api/errorMessages';
import { API_KEY_SCOPES } from '../api/types';
import type { SmtpCredential } from '../api/types';
import { KeysCard } from '../components/KeysCard';
import {
  ACTIONS,
  Button,
  Card,
  Confirmation,
  EmptyState,
  Listed,
  OneTimeSecret,
  PageHeader,
  Problem,
  Table,
  TextField,
  WhenLoaded,
} from '../components/ui';
import { formatDateTime } from '../lib/format';
import { pageTitle } from '../lib/hooks';

const API_KEYS = { list: api.apiKeys, create: api.createApiKey, revoke: api.revokeApiKey };

function SmtpCredentialsCard({ onSecret }: { onSecret: (title: string, value: string, hint: string) => void }) {
  const known = loaded(() => api.smtpCredentials());
  const username = state('');
  const clientError = state<string | undefined>(undefined);
  const toRevoke = state<SmtpCredential | null>(null);
  const create = action(() => api.createSmtpCredential(username().trim()));
  const serverError = derived(() => fieldErrors(create.error()).username);

  const submit = async (e: Event) => {
    e.preventDefault();
    const problem = username().trim() ? undefined : 'Enter a username.';
    clientError.set(problem);
    if (problem) return;
    const created = await create.run();
    if (!created) return;
    if (created.password)
      onSecret(`SMTP password for "${created.username}"`, created.password, 'Use it with AUTH PLAIN or LOGIN over STARTTLS or TLS only (ports 587, 465 or 2525). Passwords are stored as hashes.');
    username.set('');
    known.reload();
  };
  const empty = () => (
    <EmptyState title="No SMTP credentials">
      <p>Create a username and password to submit mail over SMTP.</p>
    </EmptyState>
  );

  return (
    <Card title="SMTP credentials">
      <div class="stack">
        <p class="muted">Users that submit mail over SMTP (AUTH PLAIN or LOGIN, after STARTTLS or on port 465).</p>
        <form class="form-grid" onSubmit={submit} noValidate>
          <TextField label="Username" value={username} onInput={username.set} error={() => clientError() ?? serverError()} autocomplete="off" />
          <div>
            <Button type="submit" variant="primary" busy={create.isBusy}>
              Create SMTP credential
            </Button>
          </div>
        </form>
        <Problem of={() => (serverError() ? undefined : create.error())} />
        <WhenLoaded of={known}>
          {(list) => (
            <Listed items={list} empty={empty}>
              {() => (
                <Table caption="SMTP credentials" columns={['Username', 'Created', ACTIONS]}>
                  <Each of={list} by={(credential) => credential.id}>
                    {(credential) => (
                      <tr>
                        <td>{credential().username}</td>
                        <td>{formatDateTime(credential().createdAt)}</td>
                        <td>
                          <Button
                            variant="danger"
                            class="btn-small"
                            onClick={() => toRevoke.set(credential())}
                            aria-label={`Revoke SMTP credential ${credential().username}`}
                          >
                            Revoke
                          </Button>
                        </td>
                      </tr>
                    )}
                  </Each>
                </Table>
              )}
            </Listed>
          )}
        </WhenLoaded>
      </div>
      <Confirmation
        about={toRevoke}
        title={(credential) => `Revoke "${credential.username}"?`}
        confirmLabel="Revoke credential"
        act={(credential) => api.revokeSmtpCredential(credential.id)}
        onDone={known.reload}
      >
        {() => <p>SMTP clients using this login can no longer submit mail. This cannot be undone.</p>}
      </Confirmation>
    </Card>
  );
}

export default function Credentials() {
  pageTitle('API keys and SMTP credentials');
  const secret = state<{ title: string; value: string; hint: string } | null>(null);
  const onSecret = (title: string, value: string, hint: string) => secret.set({ title, value, hint });
  return (
    <>
      <PageHeader title="API keys and SMTP credentials" subtitle="Credentials are shown once, when they are created." />
      {() => {
        const made = secret();
        return made && <OneTimeSecret title={made.title} secret={made.value} hint={made.hint} onDone={() => secret.set(null)} />;
      }}
      <KeysCard
        kind="API key"
        keys={API_KEYS}
        scopes={API_KEY_SCOPES}
        suggestedScopes={['send']}
        placeholder="Production sender"
        purpose="Create a key above to send mail over the HTTP API."
        onSecret={onSecret}
      />
      <SmtpCredentialsCard onSecret={onSecret} />
    </>
  );
}
