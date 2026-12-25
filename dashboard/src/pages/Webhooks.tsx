import { Each, Show, action, derived, effect, loaded, state } from 'eggmail-ui';
import type { Live } from 'eggmail-ui';
import { api } from '../api/endpoints';
import { fieldErrors, isCode } from '../api/errorMessages';
import type { Webhook, WebhookAttempt } from '../api/types';
import { CheckboxGroup } from '../components/CheckboxGroup';
import {
  ACTIONS,
  Button,
  Card,
  Chip,
  Confirmation,
  Dialog,
  EmptyState,
  ErrorNotice,
  IconButton,
  Listed,
  Loading,
  Notice,
  OneTimeSecret,
  PageHeader,
  Problem,
  RowMenu,
  Table,
  TextField,
  numeric,
} from '../components/ui';
import { formatDateTime, formatDuration } from '../lib/format';
import { pageTitle, poll } from '../lib/hooks';

export const WEBHOOK_EVENT_TYPES = ['message.delivered', 'message.deferred', 'message.bounced', 'message.complained', 'message.expired', 'message.suppressed', 'message.cancelled', 'inbound.action.failed', 'webhook.endpoint.disabled'] as const;

const WATCHED_TIMES = 10;
const WATCH_MS = 2_000;

function StatusCodeChip({ status }: { status: number | null }) {
  if (status === null) return <Chip tone="bad">No response</Chip>;
  return <Chip tone={status >= 200 && status < 300 ? 'ok' : 'bad'}>{status}</Chip>;
}

async function replayEvent({ outboxId }: WebhookAttempt): Promise<void> {
  try {
    await api.replayWebhookEvent(outboxId);
  } catch (error) {
    if (!isCode(error, 'not_found')) throw error;
    throw new Error('Only finished or failed deliveries can be replayed. This one is still waiting for its next retry, or is no longer kept.', {
      cause: error,
    });
  }
}

function AttemptsLog({ webhookId, testsSent }: { webhookId: string; testsSent: Live<number> }) {
  const attempts = loaded(() => {
    testsSent();
    return api.webhookAttempts(webhookId, 50);
  });
  const looksLeft = state(0);
  const replaying = state<WebhookAttempt | null>(null);
  const outcome = state<string | null>(null);
  effect(() => {
    if (testsSent()) looksLeft.set(WATCHED_TIMES);
  });
  poll(
    () => {
      attempts.reload();
      looksLeft.update((left) => left - 1);
    },
    WATCH_MS,
    derived(() => looksLeft() > 0),
  );
  const isWaiting = derived(() => attempts.isLoading() && attempts.data() === undefined);
  const list = derived(() => attempts.data() ?? []);
  const showsEvent = derived(() => list().some((a) => a.eventType));
  const open = (a: WebhookAttempt) => {
    outcome.set(null);
    replaying.set(a);
  };

  return (
    <div class="stack">
      {() => isWaiting() && <Loading label="Loading attempts" />}
      <Problem of={attempts.error} onRetry={attempts.reload} />
      {() => outcome() && <Notice tone="ok">{outcome()}</Notice>}
      <Listed items={attempts.data} empty={() => <p class="muted">No delivery attempts yet. Send a test event to see one.</p>}>
        {() => () => {
          const event = showsEvent() ? ['Event'] : [];
          return (
            <Table
              caption="Delivery attempts, newest first"
              columns={['Time', ...event, 'Status', numeric('Duration'), 'Error', 'Response', ACTIONS]}
            >
              <Each of={list} by={(a) => a.id}>
                {(a) => () => <AttemptRow a={a()} showsEvent={showsEvent()} onReplay={() => open(a())} />}
              </Each>
            </Table>
          );
        }}
      </Listed>
      <Confirmation
        about={replaying}
        title={() => 'Replay this delivery?'}
        confirmLabel="Replay delivery"
        danger={false}
        act={replayEvent}
        onDone={() => {
          outcome.set('Delivery re-queued. The new attempt appears in the log shortly.');
          attempts.reload();
          looksLeft.set(WATCHED_TIMES);
        }}
      >
        {() => <p>The event is sent to the endpoint again with the same event id. Receivers should de-duplicate by event id.</p>}
      </Confirmation>
    </div>
  );
}

function AttemptRow({ a, showsEvent, onReplay }: { a: WebhookAttempt; showsEvent: boolean; onReplay: () => void }) {
  return (
    <tr>
      <td>{formatDateTime(a.at)}</td>
      {showsEvent && (
        <td>
          <code>{a.eventType ?? '-'}</code>
        </td>
      )}
      <td>
        <StatusCodeChip status={a.status} />
      </td>
      <td class="num">{formatDuration(a.durationMs)}</td>
      <td>{a.errorClass ?? '-'}</td>
      <td class="wrap">
        {a.snippet ? (
          <details>
            <summary>Show response</summary>
            <pre class="text-view">{a.snippet}</pre>
          </details>
        ) : (
          <span class="muted">empty</span>
        )}
      </td>
      <td>
        <IconButton icon="refresh" label={`Replay ${a.eventType ?? 'event'} from ${formatDateTime(a.at)}`} onClick={onReplay} />
      </td>
    </tr>
  );
}

interface EndpointCardProps {
  hook: Live<Webhook>;
  onChanged: () => void;
  onSecret: (title: string, secret: string) => void;
}

function EndpointCard({ hook, onChanged, onSecret }: EndpointCardProps) {
  const { id } = hook();
  const isEditing = state(false);
  const showsAttempts = state(false);
  const testsSent = state(0);
  const note = state<string | null>(null);
  const deleting = state<Webhook | null>(null);
  const rotating = state<Webhook | null>(null);
  const droppingPrevious = state<Webhook | null>(null);
  const isEnabled = derived(() => hook().enabled);

  const toggle = action(async () => {
    await api.updateWebhook(id, { enabled: !isEnabled() });
    onChanged();
  });
  const test = action(async () => {
    note.set(null);
    await api.testWebhook(id);
    note.set('Test event sent. See the attempts log for the result.');
    showsAttempts.set(true);
    testsSent.update((count) => count + 1);
  });
  const rotate = async ({ url }: Webhook) => {
    const { secret } = await api.rotateWebhookSecret(id);
    if (secret) onSecret(`New signing secret for ${url}`, secret);
  };
  const saved = () => {
    isEditing.set(false);
    onChanged();
  };

  const buttons = () => (
    <div class="row">
      <Button busy={test.isBusy} onClick={() => void test.run()}>
        Send test event
      </Button>
      <Button aria-expanded={showsAttempts} aria-controls={`attempts-${id}`} onClick={() => showsAttempts.update((was) => !was)}>
        {() => (showsAttempts() ? 'Hide attempts' : 'Show attempts')}
      </Button>
      {() => (
        <RowMenu
          about={hook().url}
          actions={[
            { label: 'Edit', icon: 'pencil', onChoose: () => isEditing.set(true) },
            { label: isEnabled() ? 'Disable' : 'Enable', icon: isEnabled() ? 'pause' : 'check', onChoose: () => void toggle.run() },
            { label: 'Rotate secret', icon: 'refresh', onChoose: () => rotating.set(hook()) },
            { label: 'Delete', icon: 'trash', onChoose: () => deleting.set(hook()), isDanger: true },
          ]}
        />
      )}
    </div>
  );

  return (
    <Card title={() => hook().url} id={`wh-${id}`}>
      <div class="stack">
        {() => <EndpointState hook={hook()} onDropPrevious={() => droppingPrevious.set(hook())} />}
        {() => note() && <Notice tone="ok">{note()}</Notice>}
        <Problem of={test.error} />
        <Problem of={toggle.error} />
        <Show when={isEditing} otherwise={buttons}>
          {() => <EndpointForm hook={hook()} onSaved={saved} onCancel={() => isEditing.set(false)} />}
        </Show>
        <Show when={showsAttempts}>
          {() => (
            <div id={`attempts-${id}`}>
              <h3>Delivery attempts</h3>
              <AttemptsLog webhookId={id} testsSent={testsSent} />
            </div>
          )}
        </Show>
      </div>

      <Confirmation
        about={deleting}
        title={() => 'Delete this endpoint?'}
        confirmLabel="Delete endpoint"
        act={() => api.deleteWebhook(id)}
        onDone={onChanged}
      >
        {({ url }) => (
          <p>
            Events stop being sent to <code>{url}</code>. Its attempts log is deleted.
          </p>
        )}
      </Confirmation>
      <Confirmation
        about={droppingPrevious}
        title={() => 'Remove the previous secret?'}
        confirmLabel="Remove previous secret"
        act={() => api.removePreviousWebhookSecret(id)}
        onDone={onChanged}
      >
        {() => <p>From now on deliveries are signed with the new secret only. A receiver that still verifies with the old secret will reject them.</p>}
      </Confirmation>
      <Confirmation
        about={rotating}
        title={() => 'Rotate the signing secret?'}
        confirmLabel="Rotate secret"
        danger={false}
        act={rotate}
        onDone={onChanged}
      >
        {() => (
          <p>
            A new secret is created and shown once. Deliveries are signed with both the old and the new secret until the old one is removed, so you can switch your receiver
            without dropping events.
          </p>
        )}
      </Confirmation>
    </Card>
  );
}

function EndpointState({ hook, onDropPrevious }: { hook: Webhook; onDropPrevious: () => void }) {
  return (
    <>
      <div class="row">
        <Chip tone={hook.enabled ? 'ok' : 'warn'}>{hook.enabled ? 'Enabled' : 'Disabled'}</Chip>
        <span class="row">
          {hook.event_types.map((type) => (
            <Chip tone="neutral">{type}</Chip>
          ))}
        </span>
      </div>
      {!hook.enabled && hook.disabledReason && <Notice tone="warn">{hook.disabledReason}</Notice>}
      {hook.secretRotationPending && (
        <Notice tone="info" title="Secret rotation in progress">
          <p>Deliveries are signed with the new secret and the previous one, so a receiver that still uses the old secret keeps working. Remove the previous secret once your receiver uses the new one.</p>
          <Button onClick={onDropPrevious}>Remove previous secret</Button>
        </Notice>
      )}
    </>
  );
}

function EndpointForm({ hook, onSaved, onCancel }: { hook: Webhook; onSaved: () => void; onCancel: () => void }) {
  const url = state(hook.url);
  const events = state(hook.event_types);
  const save = action(async () => {
    await api.updateWebhook(hook.id, { url: url().trim(), event_types: events() });
    onSaved();
  });
  const errors = derived(() => fieldErrors(save.error()));
  return (
    <form
      class="stack"
      noValidate
      onSubmit={(e) => {
        e.preventDefault();
        void save.run();
      }}
    >
      <TextField
        label="Endpoint URL"
        value={url}
        onInput={url.set}
        error={() => errors().url}
        hint="HTTPS only. Internal addresses are blocked unless allowlisted for your tenant."
      />
      <CheckboxGroup
        legend="Event types"
        options={WEBHOOK_EVENT_TYPES}
        selected={events}
        onChange={events.set}
        error={() => errors().event_types}
      />
      <Problem of={() => (errors().url || errors().event_types ? undefined : save.error())} />
      <div class="row">
        <Button type="submit" variant="primary" busy={save.isBusy}>
          Save changes
        </Button>
        <Button onClick={onCancel}>Cancel</Button>
      </div>
    </form>
  );
}

function NewEndpoint({ onCreated, onCancel }: { onCreated: (hook: Webhook) => void; onCancel: () => void }) {
  const url = state('');
  const events = state<string[]>(['message.delivered', 'message.bounced']);
  const clientErrors = state<Record<string, string>>({});
  const create = action(() => api.createWebhook(url().trim(), events()));
  const serverErrors = derived(() => fieldErrors(create.error()));
  const errorOf = (field: 'url' | 'event_types') => () => clientErrors()[field] ?? serverErrors()[field];

  const submit = async (e: Event) => {
    e.preventDefault();
    const found: Record<string, string> = {};
    if (!url().trim()) found.url = 'Enter the endpoint URL.';
    if (events().length === 0) found.event_types = 'Select at least one event type.';
    clientErrors.set(found);
    if (Object.keys(found).length) return;
    const created = await create.run();
    if (!created) return;
    onCreated(created);
  };

  return (
    <Dialog title="New endpoint" onClose={onCancel} isWide>
      <form class="stack" onSubmit={submit} noValidate>
        <TextField
          label="Endpoint URL"
          value={url}
          onInput={url.set}
          error={errorOf('url')}
          hint="HTTPS only. Internal addresses are blocked (SSRF protection) unless allowlisted for your tenant."
          placeholder="your-host.example/hooks/eggmail (https only)"
          autocomplete="off"
          spellcheck={false}
        />
        <CheckboxGroup
          legend="Event types"
          options={WEBHOOK_EVENT_TYPES}
          selected={events}
          onChange={events.set}
          error={errorOf('event_types')}
        />
        <Problem of={() => (serverErrors().url || serverErrors().event_types ? undefined : create.error())} />
        <div class="row end">
          <Button onClick={onCancel}>Cancel</Button>
          <Button type="submit" variant="primary" busy={create.isBusy}>
            Create endpoint
          </Button>
        </div>
      </form>
    </Dialog>
  );
}

export default function Webhooks() {
  pageTitle('Webhooks');
  const known = loaded(() => api.webhooks());
  const list = derived(() => known.data() ?? []);
  const isWaiting = derived(() => known.isLoading() && known.data() === undefined);
  const secret = state<{ title: string; value: string } | null>(null);
  const isAdding = state(false);
  const empty = () => (
    <EmptyState icon="plug" title="No webhook endpoints">
      <p>Create an endpoint to receive delivery events.</p>
    </EmptyState>
  );

  return (
    <>
      <PageHeader
        title="Webhooks"
        subtitle="The server tells your programs what happened to a message, with a signature they can check."
        actions={
          <Button variant="primary" icon="plus" onClick={() => isAdding.set(true)}>
            New endpoint
          </Button>
        }
      />
      {() => {
        const made = secret();
        return (
          made && (
            <OneTimeSecret
              title={made.title}
              secret={made.value}
              onDone={() => secret.set(null)}
              hint="Use it to verify the webhook-signature header of each delivery. Rotating the secret later keeps the old one valid until it is removed."
            />
          )
        );
      }}
      <Show when={isAdding}>
        {() => (
          <NewEndpoint
            onCancel={() => isAdding.set(false)}
            onCreated={(created) => {
              isAdding.set(false);
              if (created.secret) secret.set({ title: `Signing secret for ${created.url}`, value: created.secret });
              known.reload();
            }}
          />
        )}
      </Show>

      {() => isWaiting() && <Loading />}
      {() => {
        const error = known.error();
        if (error === undefined) return null;
        return <ErrorNotice error={error} onRetry={known.reload} title={isCode(error, 'forbidden') ? 'Not allowed' : undefined} />;
      }}
      <Listed items={known.data} empty={empty}>
        {() => (
          <Each of={list} by={(hook) => hook.id}>
            {(hook) => <EndpointCard hook={hook} onChanged={known.reload} onSecret={(title, value) => secret.set({ title, value })} />}
          </Each>
        )}
      </Listed>
    </>
  );
}
