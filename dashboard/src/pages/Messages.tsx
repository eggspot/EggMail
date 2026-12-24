import { Each, Show, batch, derived, state } from 'eggmail-ui';
import type { Child } from 'eggmail-ui';
import { api } from '../api/endpoints';
import { isCode } from '../api/errorMessages';
import type { MessageQuery, MessageSummary } from '../api/types';
import { FilterBar } from '../components/FilterBar';
import { HistoryGate, HistoryNotRecorded } from '../components/HistoryGate';
import { Button, Card, EmptyState, Field, LoadMore, Loading, PageHeader, Problem, StatusChip, Table, TextField, numeric } from '../components/ui';
import { formatBytes, formatDateTime, toIsoOrUndefined } from '../lib/format';
import { loadedPages, pageTitle } from '../lib/hooks';
import { MESSAGE_STATUSES } from '../lib/messages';

const PAGE_SIZE = 25;

interface SearchForm {
  recipient: string;
  sender: string;
  subject: string;
  status: string;
  from: string;
  to: string;
}
type TextName = keyof SearchForm;

const FILTER_NAMES: Record<TextName, string> = { recipient: 'Recipient', sender: 'Sender', subject: 'Subject', status: 'Status', from: 'From', to: 'Until' };

const emptyForm: SearchForm = { recipient: '', sender: '', subject: '', status: '', from: '', to: '' };

function toQuery(f: SearchForm): MessageQuery {
  return {
    recipient: f.recipient.trim() || undefined,
    sender: f.sender.trim() || undefined,
    subject: f.subject.trim() || undefined,
    status: f.status || undefined,
    from: toIsoOrUndefined(f.from),
    to: toIsoOrUndefined(f.to),
    limit: PAGE_SIZE,
  };
}

function RecipientsCell({ recipients, count }: { recipients: string[]; count?: number }) {
  if (!recipients.length) return count ? `${count} recipient${count === 1 ? '' : 's'}` : '-';
  const [first, ...rest] = recipients;
  const more = Math.max(rest.length, (count ?? recipients.length) - 1);
  return (
    <>
      {first}
      {more > 0 && (
        <span class="muted" title={rest.join(', ') || undefined}>
          {' '}
          +{more} more
        </span>
      )}
    </>
  );
}

function MessageRow({ m }: { m: MessageSummary }) {
  return (
    <tr>
      <td class="wrap">
        <a class="cell-title" href={`/messages/${m.id}`}>{m.subject || '(no subject)'}</a>
      </td>
      <td class="wrap">{m.from}</td>
      <td class="wrap">
        <RecipientsCell recipients={m.recipients} count={m.recipientCount} />
      </td>
      <td>
        <StatusChip status={m.status} />
      </td>
      <td class="cell-line cell-sub" data-label="Received">
        <time dateTime={m.receivedAt}>{formatDateTime(m.receivedAt)}</time>
      </td>
      <td class="num">{formatBytes(m.size)}</td>
    </tr>
  );
}

function MessageSearch(): Child {
  const form = state(emptyForm);
  const applied = state<MessageQuery>({ limit: PAGE_SIZE });
  const searched = state(emptyForm);
  const wasSearched = state(false);
  const found = loadedPages((cursor) => api.searchMessages({ ...applied(), cursor }));
  const items = derived(() => found.items() ?? []);
  const isUnrecorded = derived(() => isCode(found.error(), 'history_not_recorded'));
  const isReady = derived(() => !found.isLoading() && found.error() === undefined);
  const hasSome = derived(() => items().length > 0);

  const text = (field: keyof SearchForm) => ({
    value: () => form()[field],
    onInput: (value: string) => form.update((before) => ({ ...before, [field]: value })),
  });
  const submit = () => {
    batch(() => {
      wasSearched.set(true);
      searched.set(form());
      applied.set(toQuery(form()));
    });
  };
  const reset = () =>
    batch(() => {
      form.set(emptyForm);
      searched.set(emptyForm);
      wasSearched.set(false);
      applied.set({ limit: PAGE_SIZE });
    });
  const filters = derived(() =>
    Object.entries(FILTER_NAMES)
      .filter(([field]) => searched()[field as TextName].trim())
      .map(([field, name]) => ({ label: `${name}: ${searched()[field as TextName]}`, clear: () => clearOne(field as TextName) })),
  );
  const clearOne = (field: TextName) => {
    form.set({ ...searched(), [field]: '' });
    submit();
  };
  const empty = () => () => (
    <EmptyState icon="send" title={wasSearched() ? 'No messages match' : 'No messages yet'}>
      {wasSearched() ? <p>Try fewer filters or a wider time range.</p> : <p>Messages appear here after they are sent through SMTP or the API.</p>}
    </EmptyState>
  );
  const search = () => (
    <>
      <Card>
        <FilterBar
          label="Search messages"
          set={filters}
          onSearch={submit}
          class="is-long"
          actions={<Button onClick={reset}>Clear</Button>}
        >
          <TextField label="Recipient" {...text('recipient')} placeholder="alex@example.org" autocomplete="off" />
          <TextField label="Sender" {...text('sender')} placeholder="noreply@example.com" autocomplete="off" />
          <TextField label="Subject contains" {...text('subject')} autocomplete="off" />
          <Field label="Status">
            {({ id }) => (
              <select id={id} value={text('status').value} onChange={(e) => text('status').onInput(e.currentTarget.value)}>
                <option value="">Any status</option>
                {MESSAGE_STATUSES.map((status) => (
                  <option value={status}>{status}</option>
                ))}
              </select>
            )}
          </Field>
          <TextField label="Received from" type="datetime-local" {...text('from')} />
          <TextField label="Received until" type="datetime-local" {...text('to')} />
        </FilterBar>
        <section aria-label="Results" aria-live="polite">
          {() => found.isLoading() && <Loading label="Searching" />}
          <Problem of={() => (found.isLoading() ? undefined : found.error())} onRetry={found.reload} />
          <Show when={isReady}>
            {() => (
              <Show when={hasSome} otherwise={empty}>
                {() => (
                  <>
                    <Table caption="Messages, newest first" columns={['Subject', 'From', 'To', 'Status', 'Received', numeric('Size')]}>
                      <Each of={items} by={(m) => m.id}>
                        {(m) => () => <MessageRow m={m()} />}
                      </Each>
                    </Table>
                    <Problem of={found.more.error} onRetry={() => void found.more.run()} />
                    <LoadMore hasMore={found.hasMore} busy={found.more.isBusy} onClick={() => void found.more.run()} />
                  </>
                )}
              </Show>
            )}
          </Show>
        </section>
      </Card>
    </>
  );
  return (
    <Show when={() => !isUnrecorded()} otherwise={() => <HistoryNotRecorded what="Message search" />}>
      {search}
    </Show>
  );
}

export default function Messages() {
  pageTitle('Messages');
  return (
    <>
      <PageHeader title="Messages" subtitle="Search delivered, deferred and bounced messages." />
      <HistoryGate what="Message search">{() => <MessageSearch />}</HistoryGate>
    </>
  );
}
