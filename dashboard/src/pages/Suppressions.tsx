import { Each, Show, action, batch, derived, effect, state } from 'eggmail-ui';
import { ApiError } from '../api/client';
import { api } from '../api/endpoints';
import { fieldErrors } from '../api/errorMessages';
import type { Suppression } from '../api/types';
import { SelectField } from '../components/SelectField';
import {
  ACTIONS,
  Button,
  Card,
  Chip,
  Confirmation,
  Dialog,
  EmptyState,
  IconButton,
  LoadMore,
  Loading,
  Notice,
  PageHeader,
  Problem,
  SearchField,
  Table,
  TextField,
} from '../components/ui';
import { formatDateTime } from '../lib/format';
import { pageTitle } from '../lib/hooks';

const EMAIL_RE = /^[^\s@<>]+@[^\s@<>]+\.[^\s@<>]+$/;
const REASONS = ['manual', 'bounce', 'complaint'] as const;
type Reason = (typeof REASONS)[number];

async function removeSuppression({ address }: Suppression): Promise<void> {
  try {
    await api.removeSuppression(address);
  } catch (e) {
    if (!(e instanceof ApiError && e.status === 404)) throw e;
  }
}

export default function Suppressions() {
  pageTitle('Suppressions');
  const items = state<Suppression[]>([]);
  const cursor = state<string | null>(null);
  const filter = state('');
  const address = state('');
  const reason = state<Reason>('manual');
  const clientError = state<string | undefined>(undefined);
  const isAdding = state(false);
  const toRemove = state<Suppression | null>(null);
  const done = state<string | null>(null);

  const first = action(async () => {
    const page = await api.suppressions(undefined);
    batch(() => {
      items.set(page.items);
      cursor.set(page.next_cursor ?? null);
    });
  });
  const more = action(async () => {
    const page = await api.suppressions(cursor() ?? undefined);
    batch(() => {
      items.update((before) => [...before, ...page.items]);
      cursor.set(page.next_cursor ?? null);
    });
  });
  effect(() => void first.run());

  const add = action(() => api.addSuppression(address().trim().toLowerCase(), reason()));
  const serverErrors = derived(() => fieldErrors(add.error()));

  const submit = async (e: Event) => {
    e.preventDefault();
    const typed = address().trim();
    const problem = !typed ? 'Enter an email address.' : !EMAIL_RE.test(typed) ? 'Enter a valid email address.' : undefined;
    clientError.set(problem);
    if (problem) return;
    const created = await add.run();
    if (!created) return;
    batch(() => {
      items.update((before) => [created, ...before.filter((s) => s.address !== created.address)]);
      done.set(`${created.address} is on the suppression list.`);
      address.set('');
      isAdding.set(false);
    });
  };

  const hasMore = derived(() => cursor() !== null);
  const hasSome = derived(() => items().length > 0);
  const isLoaded = derived(() => !first.isBusy() && first.error() === undefined);
  const isEmpty = derived(() => isLoaded() && !hasSome());
  const shown = derived(() => {
    const wanted = filter().trim().toLowerCase();
    return items().filter((s) => s.address.toLowerCase().includes(wanted) || s.reason.toLowerCase().includes(wanted));
  });
  const hasShown = derived(() => shown().length > 0);
  const isFilteredOut = derived(() => isLoaded() && hasSome() && !hasShown());

  return (
    <>
      <PageHeader
        title="Suppressions"
        subtitle="Addresses that get no mail from here, for example because it bounced. They stay until you remove them."
        actions={
          <Button variant="primary" icon="plus" onClick={() => isAdding.set(true)}>
            Add address
          </Button>
        }
      />
      {() => done() && <Notice tone="ok">{done()}</Notice>}
      <Card>
        <div class="toolbar">
          <SearchField label="Filter loaded addresses" value={filter} onInput={filter.set} />
          {() => hasMore() && <span class="toolbar-end">The filter looks at loaded entries only. Load more to search further.</span>}
        </div>
          {() => first.isBusy() && <Loading />}
          <Problem of={first.error} onRetry={() => void first.run()} />
          <Problem of={more.error} />
          {() =>
            isEmpty() && (
              <EmptyState icon="block" title="The suppression list is empty">
                <p>Addresses are added automatically after hard bounces and complaints, or by you.</p>
              </EmptyState>
            )
          }
          {() => isFilteredOut() && <p class="card-body muted">No loaded address matches the filter.</p>}
          <Show when={hasShown}>
            {() => (
              <Table caption="Suppressed addresses" columns={['Address', 'Reason', 'Added', ACTIONS]}>
                <Each of={shown} by={(s) => s.address}>
                  {(s) => (
                    <tr>
                      <td>
                        <span class="cell-title">{s().address}</span>
                      </td>
                      <td>{() => <Chip tone={s().reason === 'manual' ? 'neutral' : 'warn'}>{s().reason}</Chip>}</td>
                      <td>{() => formatDateTime(s().createdAt)}</td>
                      <td>
                        <IconButton icon="trash" label={`Remove ${s().address}`} onClick={() => toRemove.set(s())} />
                      </td>
                    </tr>
                  )}
                </Each>
              </Table>
            )}
          </Show>
          <LoadMore hasMore={hasMore} busy={more.isBusy} onClick={() => void more.run()} />
      </Card>
      <Show when={isAdding}>
        {() => (
          <Dialog title="Add an address" onClose={() => isAdding.set(false)}>
            <form class="stack" onSubmit={submit} noValidate>
              <TextField
                label="Email address"
                type="email"
                value={address}
                onInput={(typed) => {
                  address.set(typed);
                  clientError.set(undefined);
                }}
                error={() => clientError() ?? serverErrors().address}
                autocomplete="off"
              />
              <SelectField
                label="Reason"
                value={reason}
                choices={REASONS.map((each) => ({ value: each, label: each }))}
                onChange={reason.set}
                error={() => serverErrors().reason}
              />
              <Problem of={() => (serverErrors().address || serverErrors().reason ? undefined : add.error())} />
              <div class="row end">
                <Button onClick={() => isAdding.set(false)}>Cancel</Button>
                <Button type="submit" variant="primary" busy={add.isBusy}>
                  Add to suppression list
                </Button>
              </div>
            </form>
          </Dialog>
        )}
      </Show>

      <Confirmation
        about={toRemove}
        title={() => 'Remove from the suppression list?'}
        confirmLabel="Remove address"
        danger={false}
        act={removeSuppression}
        onDone={(removed) => {
          items.update((before) => before.filter((s) => s.address !== removed.address));
          done.set(`${removed.address} was removed. Mail to it will be attempted again.`);
        }}
      >
        {(suppression) => (
          <p>
            <strong>{suppression.address}</strong> will receive mail again. If it bounced or complained before, it may do so again and hurt your sender reputation.
          </p>
        )}
      </Confirmation>
    </>
  );
}
