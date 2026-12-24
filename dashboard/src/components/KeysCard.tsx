import { useState } from 'preact/hooks';
import { fieldErrors } from '../api/errorMessages';
import type { ApiKey } from '../api/types';
import { formatDateTime, formatRelative } from '../lib/format';
import { useAction, useApi } from '../lib/hooks';
import { SCOPE_HELP } from '../lib/scopes';
import { CheckboxGroup } from './CheckboxGroup';
import { Button, Card, Chip, ConfirmDialog, EmptyState, ErrorNotice, Loading, TextField } from './ui';

interface Props {
  kind: 'API key' | 'Admin key';
  keys: {
    list: () => Promise<ApiKey[]>;
    create: (name: string, scopes: string[]) => Promise<ApiKey>;
    revoke: (id: string) => Promise<void>;
  };
  scopes: readonly string[];
  suggestedScopes: string[];
  placeholder: string;
  purpose: string;
  onSecret: (title: string, value: string, hint: string) => void;
}

export function KeysCard({ kind, keys, scopes: offered, suggestedScopes, placeholder, purpose, onSecret }: Props) {
  const { data, error, loading, reload } = useApi(() => keys.list(), []);
  const [name, setName] = useState('');
  const [scopes, setScopes] = useState<string[]>(suggestedScopes);
  const [clientErrors, setClientErrors] = useState<Record<string, string>>({});
  const [toRevoke, setToRevoke] = useState<ApiKey | null>(null);

  const create = useAction(async () => keys.create(name.trim(), scopes));
  const revoke = useAction(async (id: string) => {
    await keys.revoke(id);
    return true;
  });
  const serverErrors = fieldErrors(create.error);

  const submit = async (e: Event) => {
    e.preventDefault();
    const errs: Record<string, string> = {};
    if (!name.trim()) errs.name = 'Give the key a name so you can recognize it later.';
    if (scopes.length === 0) errs.scopes = 'Select at least one scope.';
    setClientErrors(errs);
    if (Object.keys(errs).length) return;
    const created = await create.run();
    if (created) {
      if (created.key) onSecret(`${kind} "${created.name}"`, created.key, 'Send it as Authorization: Bearer <key>. Only a SHA-256 digest is stored on the server.');
      setName('');
      reload();
    }
  };

  return (
    <Card title={`${kind}s`}>
      <div class="stack">
        <form class="stack" onSubmit={submit} noValidate>
          <TextField label="Key name" value={name} onInput={setName} error={clientErrors.name ?? serverErrors.name} autocomplete="off" placeholder={placeholder} />
          <CheckboxGroup
            legend="Scopes"
            options={offered}
            selected={scopes}
            onChange={setScopes}
            error={clientErrors.scopes ?? serverErrors.scopes}
            hint="Grant only what the integration needs (least privilege)."
            describe={(s) => SCOPE_HELP[s]}
          />
          {create.error !== undefined && !serverErrors.name && !serverErrors.scopes && <ErrorNotice error={create.error} />}
          <div>
            <Button type="submit" variant="primary" busy={create.busy}>
              Create {kind}
            </Button>
          </div>
        </form>
        {loading && !data && <Loading />}
        {error !== undefined && <ErrorNotice error={error} onRetry={reload} />}
        {data && data.length === 0 && (
          <EmptyState title={`No ${kind}s`}>
            <p>{purpose}</p>
          </EmptyState>
        )}
        {data && data.length > 0 && (
          <div class="table-wrap">
            <table>
              <caption class="sr-only">{kind}s</caption>
              <thead>
                <tr>
                  <th scope="col">Name</th>
                  <th scope="col">Key prefix</th>
                  <th scope="col">Scopes</th>
                  <th scope="col">Created</th>
                  <th scope="col">Last used</th>
                  <th scope="col">
                    <span class="sr-only">Actions</span>
                  </th>
                </tr>
              </thead>
              <tbody>
                {data.map((k) => (
                  <tr key={k.id}>
                    <td>{k.name}</td>
                    <td>
                      <code>{k.prefix ?? '-'}</code>
                    </td>
                    <td>
                      <span class="row">
                        {k.scopes.map((s) => (
                          <Chip key={s} tone="info">
                            {s}
                          </Chip>
                        ))}
                      </span>
                    </td>
                    <td>{formatDateTime(k.createdAt)}</td>
                    <td>{k.lastUsedAt ? formatRelative(k.lastUsedAt) : 'Never'}</td>
                    <td>
                      <Button variant="danger" class="btn-small" onClick={() => setToRevoke(k)} aria-label={`Revoke ${kind} ${k.name}`}>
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
          title={`Revoke "${toRevoke.name}"?`}
          confirmLabel="Revoke key"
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
          <p>Anything using this key stops working immediately. This cannot be undone.</p>
        </ConfirmDialog>
      )}
    </Card>
  );
}
