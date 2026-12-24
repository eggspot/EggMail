import { Each, action, derived, loaded, state } from 'eggmail-ui';
import { fieldErrors } from '../api/errorMessages';
import type { ApiKey } from '../api/types';
import { formatDateTime, formatRelative } from '../lib/format';
import { SCOPE_HELP } from '../lib/scopes';
import { CheckboxGroup } from './CheckboxGroup';
import { ACTIONS, Button, Card, Chip, Confirmation, EmptyState, Listed, Problem, Table, TextField, WhenLoaded } from './ui';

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
  const known = loaded(() => keys.list());
  const name = state('');
  const scopes = state(suggestedScopes);
  const clientErrors = state<Record<string, string>>({});
  const toRevoke = state<ApiKey | null>(null);

  const create = action(() => keys.create(name().trim(), scopes()));
  const serverErrors = derived(() => fieldErrors(create.error()));
  const errorOf = (field: 'name' | 'scopes') => () => clientErrors()[field] ?? serverErrors()[field];

  const submit = async (e: Event) => {
    e.preventDefault();
    const errors: Record<string, string> = {};
    if (!name().trim()) errors.name = 'Give the key a name so you can recognize it later.';
    if (scopes().length === 0) errors.scopes = 'Select at least one scope.';
    clientErrors.set(errors);
    if (Object.keys(errors).length) return;
    const created = await create.run();
    if (!created) return;
    if (created.key) onSecret(`${kind} "${created.name}"`, created.key, 'Send it as Authorization: Bearer <key>. Only a SHA-256 digest is stored on the server.');
    name.set('');
    known.reload();
  };

  const empty = () => (
    <EmptyState title={`No ${kind}s`}>
      <p>{purpose}</p>
    </EmptyState>
  );

  return (
    <Card title={`${kind}s`}>
      <div class="stack">
        <form class="stack" onSubmit={submit} noValidate>
          <TextField label="Key name" value={name} onInput={name.set} error={errorOf('name')} autocomplete="off" placeholder={placeholder} />
          <CheckboxGroup
            legend="Scopes"
            options={offered}
            selected={scopes}
            onChange={scopes.set}
            error={errorOf('scopes')}
            hint="Grant only what the integration needs (least privilege)."
            describe={(scope) => SCOPE_HELP[scope]}
          />
          <Problem of={() => (serverErrors().name || serverErrors().scopes ? undefined : create.error())} />
          <div>
            <Button type="submit" variant="primary" busy={create.isBusy}>
              Create {kind}
            </Button>
          </div>
        </form>
        <WhenLoaded of={known}>
          {(list) => (
            <Listed items={list} empty={empty}>
              {() => (
                <Table caption={`${kind}s`} columns={['Name', 'Key prefix', 'Scopes', 'Created', 'Last used', ACTIONS]}>
                  <Each of={list} by={(key) => key.id}>
                    {(key) => () => <KeyRow kind={kind} apiKey={key()} onRevoke={() => toRevoke.set(key())} />}
                  </Each>
                </Table>
              )}
            </Listed>
          )}
        </WhenLoaded>
      </div>
      <Confirmation
        about={toRevoke}
        title={(key) => `Revoke "${key.name}"?`}
        confirmLabel="Revoke key"
        act={(key) => keys.revoke(key.id)}
        onDone={known.reload}
      >
        {() => <p>Anything using this key stops working immediately. This cannot be undone.</p>}
      </Confirmation>
    </Card>
  );
}

function KeyRow({ kind, apiKey, onRevoke }: { kind: string; apiKey: ApiKey; onRevoke: () => void }) {
  return (
    <tr>
      <td>{apiKey.name}</td>
      <td>
        <code>{apiKey.prefix ?? '-'}</code>
      </td>
      <td>
        <span class="row">
          {apiKey.scopes.map((scope) => (
            <Chip tone="info">{scope}</Chip>
          ))}
        </span>
      </td>
      <td>{formatDateTime(apiKey.createdAt)}</td>
      <td>{apiKey.lastUsedAt ? formatRelative(apiKey.lastUsedAt) : 'Never'}</td>
      <td>
        <Button variant="danger" class="btn-small" onClick={onRevoke} aria-label={`Revoke ${kind} ${apiKey.name}`}>
          Revoke
        </Button>
      </td>
    </tr>
  );
}
