import { Each, Show, action, batch, derived, loaded, state } from 'eggmail-ui';
import type { Child } from 'eggmail-ui';
import { api } from '../api/endpoints';
import type { InboundMessageQuery, InboundMessageSummary, InboundUsage, InboundVerdictWord } from '../api/types';
import { FilterBar } from '../components/FilterBar';
import { SelectField } from '../components/SelectField';
import {
  Button,
  Card,
  CheckField,
  Chip,
  ConfirmDialog,
  EmptyState,
  ErrorNotice,
  LoadMore,
  Loading,
  Notice,
  PageHeader,
  Problem,
  Table,
  TextField,
  numeric,
} from '../components/ui';
import { formatBytes, formatDateTime, formatNumber, formatRelative, toIsoOrUndefined } from '../lib/format';
import { loadedPages, pageTitle } from '../lib/hooks';
import { ACTION_KINDS, VERDICTS, actionLabel, stateTone, verdictTone } from '../lib/inbound';
import { useApp } from '../state/app';

const PAGE_SIZE = 25;

interface SearchForm {
  domainId: string;
  recipient: string;
  sender: string;
  subject: string;
  action: string;
  state: string;
  dmarc: string;
  flagged: boolean;
  from: string;
  to: string;
}
const emptyForm: SearchForm = { domainId: '', recipient: '', sender: '', subject: '', action: '', state: '', dmarc: '', flagged: false, from: '', to: '' };

function toQuery(f: SearchForm): InboundMessageQuery {
  return {
    domainId: f.domainId || undefined,
    recipient: f.recipient.trim() || undefined,
    sender: f.sender.trim() || undefined,
    subject: f.subject.trim() || undefined,
    action: (f.action || undefined) as InboundMessageQuery['action'],
    state: (f.state || undefined) as InboundMessageQuery['state'],
    dmarc: (f.dmarc || undefined) as InboundVerdictWord | undefined,
    dmarcFlagged: f.flagged ? true : undefined,
    from: toIsoOrUndefined(f.from),
    to: toIsoOrUndefined(f.to),
  };
}

function describeFilters(q: InboundMessageQuery): string {
  const parts: string[] = [];
  if (q.domainId) parts.push('one domain');
  if (q.recipient) parts.push(`recipient ${q.recipient}`);
  if (q.sender) parts.push(`sender ${q.sender}`);
  if (q.subject) parts.push(`subject contains "${q.subject}"`);
  if (q.action) parts.push(`action ${q.action}`);
  if (q.state) parts.push(`state ${q.state}`);
  if (q.dmarc) parts.push(`DMARC ${q.dmarc}`);
  if (q.dmarcFlagged) parts.push('flagged for DMARC');
  if (q.from) parts.push(`from ${q.from}`);
  if (q.to) parts.push(`until ${q.to}`);
  return parts.join(', ') || 'none';
}

function hasFilter(q: InboundMessageQuery): boolean {
  return Object.values(q).some((v) => v !== undefined);
}

export function VerdictChip({ label, result, title }: { label: string; result: InboundVerdictWord; title?: string }) {
  return (
    <Chip tone={verdictTone(result)} title={title}>
      {label} {result}
    </Chip>
  );
}

function UsageCard(): Child {
  const usage = loaded(() => api.inboundUsage());
  return () => {
    const known = usage.data();
    if (known) return <Usage u={known} />;
    if (usage.error() !== undefined) return <ErrorNotice error={usage.error()} onRetry={usage.reload} />;
    return <Loading label="Loading usage" />;
  };
}

function Usage({ u }: { u: InboundUsage }) {
  return (
    <Card title="Stored mail">
      <dl class="kv" data-testid="inbound-usage">
        <div>
          <dt>Messages</dt>
          <dd>{formatNumber(u.messages)}</dd>
        </div>
        <div>
          <dt>Stored</dt>
          <dd>{formatBytes(u.bodyBytes)}</dd>
        </div>
        <div>
          <dt>Waiting for their action</dt>
          <dd>
            {formatNumber(u.pending)}
            {u.oldestPendingAt && <span class="muted"> (oldest {formatRelative(u.oldestPendingAt)})</span>}
          </dd>
        </div>
        <div>
          <dt>Action failed</dt>
          <dd>{u.failed > 0 ? <Chip tone="bad">{formatNumber(u.failed)}</Chip> : formatNumber(u.failed)}</dd>
        </div>
      </dl>
    </Card>
  );
}

const STATES = [
  { value: '', label: 'Any state' },
  { value: 'pending', label: 'Waiting' },
  { value: 'done', label: 'Done' },
  { value: 'failed', label: 'Failed' },
];

type TextName = Exclude<keyof SearchForm, 'flagged'>;

const FILTER_NAMES: Record<TextName, string> = { domainId: 'Domain', recipient: 'Recipient', sender: 'Sender', subject: 'Subject', action: 'Action', state: 'State', dmarc: 'DMARC', from: 'From', to: 'Until' };

function MessageRow({ m }: { m: InboundMessageSummary }) {
  return (
    <tr>
      <td class="wrap">
        <a class="cell-title" href={`/inbound/messages/${m.id}`}>{m.subject || '(no subject)'}</a>
        {m.dmarcFlagged && (
          <>
            {' '}
            <Chip tone="warn" title="The message failed the sender's DMARC policy and was accepted flagged">
              DMARC flagged
            </Chip>
          </>
        )}
      </td>
      <td class="wrap">{m.from || <span class="muted">(bounce)</span>}</td>
      <td class="wrap">{m.to}</td>
      <td>
        <div class="chips">
          <VerdictChip label="SPF" result={m.auth.spf.result} />
          <VerdictChip label="DKIM" result={m.auth.dkim.result} />
          <VerdictChip label="DMARC" result={m.auth.dmarc.result} />
        </div>
      </td>
      <td>
        <Chip tone={stateTone(m.action.state)}>
          {actionLabel(m.action.kind)}: {m.action.state === 'pending' ? 'waiting' : m.action.state}
        </Chip>
      </td>
      <td class="cell-line cell-sub" data-label="Received">
        <time dateTime={m.receivedAt}>{formatDateTime(m.receivedAt)}</time>
      </td>
      <td class="num">{formatBytes(m.size)}</td>
    </tr>
  );
}

function Search() {
  const domains = loaded(() => api.domains());
  const form = state(emptyForm);
  const applied = state<InboundMessageQuery>({});
  const searched = state(emptyForm);
  const wasSearched = state(false);
  const isErasing = state(false);
  const erased = state<number | null>(null);
  const found = loadedPages((cursor) => api.inboundMessages({ ...applied(), limit: PAGE_SIZE, cursor }));
  const items = derived(() => found.items() ?? []);
  const isReady = derived(() => !found.isLoading() && found.error() === undefined);
  const hasSome = derived(() => items().length > 0);
  const isFiltered = derived(() => hasFilter(applied()));

  const erase = action(async () => {
    const { deleted } = await api.eraseInboundMessages(applied());
    erased.set(deleted);
    isErasing.set(false);
    found.reload();
  });
  const set = (change: Partial<SearchForm>) => form.update((before) => ({ ...before, ...change }));
  const text = (name: TextName) => ({ value: () => form()[name], onInput: (typed: string) => set({ [name]: typed }) });
  const choice = (name: TextName) => ({ value: () => form()[name], onChange: (chosen: string) => set({ [name]: chosen }) });
  const search = (query: InboundMessageQuery, isAsked: boolean) =>
    batch(() => {
      wasSearched.set(isAsked);
      erased.set(null);
      applied.set(query);
    });
  const submit = () =>
    batch(() => {
      searched.set(form());
      search(toQuery(form()), true);
    });
  const reset = () =>
    batch(() => {
      form.set(emptyForm);
      searched.set(emptyForm);
      search({}, false);
    });
  const again = (change: Partial<SearchForm>) => {
    form.set({ ...searched(), ...change });
    submit();
  };
  const labelOf = (field: TextName) => {
    const value = searched()[field];
    const shown = field === 'domainId' ? domains.data()?.find(({ id }) => id === value)?.name : value;
    return `${FILTER_NAMES[field]}: ${shown ?? value}`;
  };
  const filters = derived(() => [
    ...(Object.keys(FILTER_NAMES) as TextName[])
      .filter((field) => searched()[field].trim())
      .map((field) => ({ label: labelOf(field), clear: () => again({ [field]: '' }) })),
    ...(searched().flagged ? [{ label: 'Flagged for DMARC', clear: () => again({ flagged: false }) }] : []),
  ]);
  const empty = () => () => (
    <EmptyState icon="inbox" title={wasSearched() ? 'No messages match' : 'No received messages'}>
      {wasSearched() ? <p>Try fewer filters or a wider time range.</p> : <p>Mail sent to a domain you enabled for receiving shows up here, newest first.</p>}
    </EmptyState>
  );

  return (
    <>
      <Card>
        <FilterBar
          label="Search received messages"
          set={filters}
          onSearch={submit}
          class="is-long"
          actions={
            <>
              <Button onClick={reset}>Clear</Button>
              <Show when={isFiltered}>
                {() => (
                  <Button variant="danger" onClick={() => isErasing.set(true)}>
                    Delete matching messages
                  </Button>
                )}
              </Show>
            </>
          }
        >
          <SelectField
            label="Domain"
            {...choice('domainId')}
            choices={() => [
              { value: '', label: 'Any domain' },
              ...(domains.data() ?? []).map((domain) => ({ value: domain.id, label: domain.name })),
            ]}
          />
          <TextField label="Recipient" {...text('recipient')} placeholder="support@example.com" autocomplete="off" />
          <TextField label="Sender" {...text('sender')} placeholder="alice@sender.test" autocomplete="off" />
          <TextField label="Subject contains" {...text('subject')} autocomplete="off" />
          <SelectField label="Action" {...choice('action')} choices={[{ value: '', label: 'Any action' }, ...ACTION_KINDS]} />
          <SelectField label="Action state" {...choice('state')} choices={STATES} />
          <SelectField
            label="DMARC"
            {...choice('dmarc')}
            choices={[{ value: '', label: 'Any result' }, ...VERDICTS.map((verdict) => ({ value: verdict, label: verdict }))]}
          />
          <TextField label="Received from" type="datetime-local" {...text('from')} />
          <TextField label="Received until" type="datetime-local" {...text('to')} />
          <CheckField label="Only messages flagged for failing DMARC" checked={() => form().flagged} onChange={(flagged) => set({ flagged })} />
        </FilterBar>
        <section aria-label="Results" aria-live="polite">
          {() => found.isLoading() && <Loading label="Searching" />}
          <Problem of={() => (found.isLoading() ? undefined : found.error())} onRetry={found.reload} />
          <Show when={isReady}>
            {() => (
              <Show when={hasSome} otherwise={empty}>
                {() => (
                  <>
                    <Table
                      caption="Received messages, newest first"
                      columns={['Subject', 'From', 'To', 'Checks', 'Action', 'Received', numeric('Size')]}
                    >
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

      {() => {
        const count = erased();
        if (count === null) return null;
        return <Notice tone="ok">{count === 1 ? '1 message was deleted.' : `${formatNumber(count)} messages were deleted.`}</Notice>;
      }}


      <Show when={isErasing}>
        {() => (
          <ConfirmDialog
            title="Delete every matching message?"
            confirmLabel="Delete messages"
            requirePhrase="delete"
            busy={erase.isBusy}
            error={erase.error}
            onCancel={() => {
              erase.clearError();
              isErasing.set(false);
            }}
            onConfirm={() => void erase.run()}
          >
            <p>
              Filters applied: <strong data-testid="erase-filters">{describeFilters(applied())}</strong>
            </p>
            <p>
              This deletes <strong>all</strong> received messages that match them, including their stored copies, and cannot be undone. Use it for an erasure request
              (a sender, a recipient) or to clear a domain's test mail. Messages whose action is still waiting are deleted too.
            </p>
          </ConfirmDialog>
        )}
      </Show>
    </>
  );
}

export default function InboundMessages() {
  pageTitle('Inbound mail');
  const { capabilities } = useApp();
  const known = capabilities();
  if (known && !known.inbound?.enabled) {
    return (
      <>
        <PageHeader title="Inbound mail" />
        <EmptyState title="Inbound mail is not enabled on this server">
          <p>
            The operator switches it on with <code>Inbound:Enabled</code>. Until then no mail is received. You can prepare the routes of a domain on its inbound page.
          </p>
        </EmptyState>
      </>
    );
  }
  return (
    <>
      <PageHeader
        title="Inbound mail"
        subtitle={
          <>
            Mail received for your domains. Turn receiving on and manage the routes on the inbound page of each <a href="/domains">domain</a>.
          </>
        }
      />
      <UsageCard />
      <Search />
    </>
  );
}
