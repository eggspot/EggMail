import { Each, Show, action, derived, loaded, state } from 'eggmail-ui';
import { fieldErrors } from '../api/errorMessages';
import type { ApiKey } from '../api/types';
import { formatDateTime, formatRelative } from '../lib/format';
import { SCOPE_HELP } from '../lib/scopes';
import { CheckboxGroup } from './CheckboxGroup';
import { ACTIONS, Button, Card, Chip, Confirmation, Dialog, EmptyState, IconButton, Listed, Problem, Table, TextField, WhenLoaded } from './ui';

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
  const isAdding = state(false);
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
    isAdding.set(false);
    known.reload();
  };

  const empty = () => (
    <EmptyState icon="key" title={`No ${kind}s`}>
      <p>{purpose}</p>
    </EmptyState>
  );

  return (
    <Card
      title={`${kind}s`}
      actions={
        <Button icon="plus" onClick={() => isAdding.set(true)}>
          New {kind}
        </Button>
      }
    >
        <WhenLoaded of={known}>
          {(list) => (
            <Listed items={list} empty={empty}>
              {() => (
                <Table caption={`${kind}s`} columns={['Name', 'Scopes', 'Created', 'Last used', ACTIONS]}>
                  <Each of={list} by={(key) => key.id}>
                    {(key) => () => <KeyRow kind={kind} apiKey={key()} onRevoke={() => toRevoke.set(key())} />}
                  </Each>
                </Table>
              )}
            </Listed>
          )}
        </WhenLoaded>
      <Show when={isAdding}>
        {() => (
          <Dialog title={`New ${kind}`} onClose={() => isAdding.set(false)} isWide>
            <form class="stack" onSubmit={submit} noValidate>
              <TextField label="Key name" value={name} onInput={name.set} error={errorOf('name')} autocomplete="off" placeholder={placeholder} />
              <CheckboxGroup
                legend="Scopes"
                options={offered}
                selected={scopes}
                onChange={scopes.set}
                error={errorOf('scopes')}
                hint="Give only what the program needs."
                describe={(scope) => SCOPE_HELP[scope]}
              />
              <Problem of={() => (serverErrors().name || serverErrors().scopes ? undefined : create.error())} />
              <div class="row end">
                <Button onClick={() => isAdding.set(false)}>Cancel</Button>
                <Button type="submit" variant="primary" busy={create.isBusy}>
                  Create {kind}
                </Button>
              </div>
            </form>
          </Dialog>
        )}
      </Show>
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
      <td>
        <span class="cell-title">{apiKey.name}</span>
        <span class="cell-sub mono">{apiKey.prefix ?? '-'}</span>
      </td>
      <td>
        <span class="row">
          {apiKey.scopes.map((scope) => (
            <Chip>{scope}</Chip>
          ))}
        </span>
      </td>
      <td class="cell-sub">{formatDateTime(apiKey.createdAt)}</td>
      <td>{apiKey.lastUsedAt ? formatRelative(apiKey.lastUsedAt) : 'Never'}</td>
      <td>
        <IconButton icon="trash" label={`Revoke ${kind} ${apiKey.name}`} onClick={onRevoke} />
      </td>
    </tr>
  );
}
