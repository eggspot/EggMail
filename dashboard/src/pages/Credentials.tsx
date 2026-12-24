import { useState } from 'preact/hooks';
import { api } from '../api/endpoints';
import { fieldErrors } from '../api/errorMessages';
import { API_KEY_SCOPES } from '../api/types';
import type { SmtpCredential } from '../api/types';
import { KeysCard } from '../components/KeysCard';
import { Button, Card, ConfirmDialog, EmptyState, ErrorNotice, Loading, OneTimeSecret, PageHeader, TextField } from '../components/ui';
import { formatDateTime } from '../lib/format';
import { useAction, useApi, useDocumentTitle } from '../lib/hooks';

const API_KEYS = { list: api.apiKeys, create: api.createApiKey, revoke: api.revokeApiKey };

function SmtpCredentialsCard({ onSecret }: { onSecret: (title: string, value: string, hint: string) => void }) {
  const { data, error, loading, reload } = useApi(() => api.smtpCredentials(), []);
  const [username, setUsername] = useState('');
  const [clientError, setClientError] = useState<string | undefined>();
  const [toRevoke, setToRevoke] = useState<SmtpCredential | null>(null);

  const create = useAction(async () => api.createSmtpCredential(username.trim()));
  const revoke = useAction(async (id: string) => {
    await api.revokeSmtpCredential(id);
    return true;
  });
  const serverErrors = fieldErrors(create.error);

  const submit = async (e: Event) => {
    e.preventDefault();
    const problem = username.trim() ? undefined : 'Enter a username.';
    setClientError(problem);
    if (problem) return;
    const created = await create.run();
    if (created) {
      if (created.password)
        onSecret(`SMTP password for "${created.username}"`, created.password, 'Use it with AUTH PLAIN or LOGIN over STARTTLS or TLS only (ports 587, 465 or 2525). Passwords are stored as hashes.');
      setUsername('');
      reload();
    }
  };

  return (
    <Card title="SMTP credentials">
      <div class="stack">
        <p class="muted">Users that submit mail over SMTP (AUTH PLAIN or LOGIN, after STARTTLS or on port 465).</p>
        <form class="form-grid" onSubmit={submit} noValidate>
          <TextField label="Username" value={username} onInput={setUsername} error={clientError ?? serverErrors.username} autocomplete="off" />
          <div>
            <Button type="submit" variant="primary" busy={create.busy}>
              Create SMTP credential
            </Button>
          </div>
        </form>
        {create.error !== undefined && !serverErrors.username && <ErrorNotice error={create.error} />}
        {loading && !data && <Loading />}
        {error !== undefined && <ErrorNotice error={error} onRetry={reload} />}
        {data && data.length === 0 && (
          <EmptyState title="No SMTP credentials">
            <p>Create a username and password to submit mail over SMTP.</p>
          </EmptyState>
        )}
        {data && data.length > 0 && (
          <div class="table-wrap">
            <table>
              <caption class="sr-only">SMTP credentials</caption>
              <thead>
                <tr>
                  <th scope="col">Username</th>
                  <th scope="col">Created</th>
                  <th scope="col">
                    <span class="sr-only">Actions</span>
                  </th>
                </tr>
              </thead>
              <tbody>
                {data.map((c) => (
                  <tr key={c.id}>
                    <td>{c.username}</td>
                    <td>{formatDateTime(c.createdAt)}</td>
                    <td>
                      <Button variant="danger" class="btn-small" onClick={() => setToRevoke(c)} aria-label={`Revoke SMTP credential ${c.username}`}>
                        Revoke
                      </Button>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </div>
      {toRevoke && (
        <ConfirmDialog
          title={`Revoke "${toRevoke.username}"?`}
          confirmLabel="Revoke credential"
          busy={revoke.busy}
          error={revoke.error}
          onCancel={() => {
            revoke.clearError();
            setToRevoke(null);
          }}
          onConfirm={async () => {
            if (await revoke.run(toRevoke.id)) {
              setToRevoke(null);
              reload();
            }
          }}
        >
          <p>SMTP clients using this login can no longer submit mail. This cannot be undone.</p>
        </ConfirmDialog>
      )}
    </Card>
  );
}

export default function Credentials(_props: Record<string, unknown>) {
  useDocumentTitle('API keys and SMTP credentials');
  const [secret, setSecret] = useState<{ title: string; value: string; hint: string } | null>(null);
  const onSecret = (title: string, value: string, hint: string) => setSecret({ title, value, hint });
  return (
    <>
      <PageHeader title="API keys and SMTP credentials" subtitle="Credentials are shown once, when they are created." />
      {secret && <OneTimeSecret title={secret.title} secret={secret.value} hint={secret.hint} onDone={() => setSecret(null)} />}
      <KeysCard kind="API key" keys={API_KEYS} scopes={API_KEY_SCOPES} suggestedScopes={['send']} placeholder="Production sender" purpose="Create a key above to send mail over the HTTP API." onSecret={onSecret} />
      <SmtpCredentialsCard onSecret={onSecret} />
    </>
  );
}
