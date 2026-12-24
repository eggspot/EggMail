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
  EmptyState,
  LoadMore,
  Loading,
  Notice,
  PageHeader,
  Problem,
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
      <PageHeader title="Suppressions" subtitle="Addresses EggMail will not send to. Suppressions have no expiry." />
      <Card title="Add an address">
        <form class="form-grid" onSubmit={submit} noValidate>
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
          <div>
            <Button type="submit" variant="primary" busy={add.isBusy}>
              Add to suppression list
            </Button>
          </div>
        </form>
        <Problem of={() => (serverErrors().address || serverErrors().reason ? undefined : add.error())} />
        {() => done() && <Notice tone="ok">{done()}</Notice>}
      </Card>

      <Card title="Suppressed addresses">
        <div class="stack">
          <TextField
            label="Filter loaded addresses"
            type="search"
            value={filter}
            onInput={filter.set}
            autocomplete="off"
            hint={() => hasMore() && 'The filter applies to loaded entries only. Load more to search further.'}
          />
          {() => first.isBusy() && <Loading />}
          <Problem of={first.error} onRetry={() => void first.run()} />
          <Problem of={more.error} />
          {() =>
            isEmpty() && (
              <EmptyState title="The suppression list is empty">
                <p>Addresses are added automatically after hard bounces and complaints, or manually above.</p>
              </EmptyState>
            )
          }
          {() => isFilteredOut() && <p class="muted">No loaded address matches the filter.</p>}
          <Show when={hasShown}>
            {() => (
              <Table caption="Suppressed addresses" columns={['Address', 'Reason', 'Added', ACTIONS]}>
                <Each of={shown} by={(s) => s.address}>
                  {(s) => (
                    <tr>
                      <td class="wrap">{s().address}</td>
                      <td>{() => <Chip tone={s().reason === 'manual' ? 'neutral' : 'warn'}>{s().reason}</Chip>}</td>
                      <td>{() => formatDateTime(s().createdAt)}</td>
                      <td>
                        <Button class="btn-small" onClick={() => toRemove.set(s())} aria-label={`Remove ${s().address}`}>
                          Remove
                        </Button>
                      </td>
                    </tr>
                  )}
                </Each>
              </Table>
            )}
          </Show>
          <LoadMore hasMore={hasMore} busy={more.isBusy} onClick={() => void more.run()} />
        </div>
      </Card>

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
