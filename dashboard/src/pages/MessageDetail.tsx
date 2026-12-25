import { Show, action, derived, loaded, state } from 'eggmail-ui';
import type { Child, Live } from 'eggmail-ui';
import { api } from '../api/endpoints';
import { isCode } from '../api/errorMessages';
import type { AttachmentInfo, CancelMessageResponse, MessageDetail as MessageDetailData, ResendResponse } from '../api/types';
import { CheckboxGroup } from '../components/CheckboxGroup';
import { EventTimeline } from '../components/EventTimeline';
import { HistoryNotRecorded } from '../components/HistoryGate';
import { MessageHtmlFrame } from '../components/MessageHtmlFrame';
import {
  Button,
  Card,
  ConfirmDialog,
  EmptyState,
  ErrorNotice,
  KeyValue,
  Loading,
  Notice,
  PageHeader,
  Problem,
  StatusChip,
  Table,
  Tabs,
  numeric,
} from '../components/ui';
import { formatBytes, formatDateTime } from '../lib/format';
import { pageTitle } from '../lib/hooks';
import { isCancellableStatus, waitingRecipients } from '../lib/messages';
import { useApp } from '../state/app';

type TabId = 'text' | 'html' | 'attachments';

function AttachmentList({ items, rawRetained, storeAttachments }: { items: AttachmentInfo[]; rawRetained: boolean; storeAttachments: boolean }) {
  return (
    <div class="stack">
      {items.length === 0 ? (
        <p class="muted">This message has no attachments.</p>
      ) : (
        <Table caption="Attachments" columns={['File name', 'Type', numeric('Size')]}>
          {items.map((a) => (
            <tr>
              <td class="wrap">{a.filename}</td>
              <td>{a.content_type ?? a.contentType ?? '-'}</td>
              <td class="num">{a.size !== undefined ? formatBytes(a.size) : '-'}</td>
            </tr>
          ))}
        </Table>
      )}
      {items.length > 0 && !rawRetained && !storeAttachments && (
        <Notice tone="info">Attachment contents were not stored (only this index is kept), so they cannot be downloaded and the message cannot be resent.</Notice>
      )}
    </div>
  );
}

function ContentTabs({ detail, text, html }: { detail: MessageDetailData; text?: string; html?: string }) {
  const { capabilities } = useApp();
  const tab = state<TabId>('text');
  const { attachments, truncated } = detail.content;
  const tabs = [
    { id: 'text', label: 'Text' },
    { id: 'html', label: 'HTML (sandboxed)' },
    { id: 'attachments', label: `Attachments (${attachments.length})` },
  ];
  const views: Record<TabId, () => Child> = {
    text: () =>
      text ? (
        <pre class="text-view" data-testid="text-view">
          {text}
        </pre>
      ) : (
        <p class="muted">This message has no plain-text part.{html ? ' Open the HTML tab to see the HTML part.' : ''}</p>
      ),
    html: () => (html ? <MessageHtmlFrame html={html} /> : <p class="muted">This message has no HTML part.</p>),
    attachments: () => (
      <AttachmentList items={attachments} rawRetained={detail.rawRetained} storeAttachments={!!capabilities()?.content.storeAttachments} />
    ),
  };
  return (
    <>
      {truncated && (
        <Notice tone="warn" title="The stored content is cut short">
          The server keeps a limited amount of each body, and this message was larger, so the text or HTML below ends early. The delivered message itself was not changed.
        </Notice>
      )}
      <Tabs tabs={tabs} active={tab} onChange={(id) => tab.set(id as TabId)} label="Message content" />
      <div role="tabpanel" id={() => `panel-${tab()}`} aria-labelledby={() => `tab-${tab()}`} tabIndex={0}>
        {() => views[tab()]()}
      </div>
    </>
  );
}

function Content({ detail }: { detail: MessageDetailData }): Child {
  const { state: kept, text, html } = detail.content;
  if (kept === 'not_recorded') return <NotRecorded />;
  if (kept === 'body_expired') return <Expired />;
  if (text !== undefined || html !== undefined) return <ContentTabs detail={detail} text={text} html={html} />;
  return <FetchedContent detail={detail} />;
}

function FetchedContent({ detail }: { detail: MessageDetailData }): Child {
  const content = loaded(() => api.messageContent(detail.id));
  return () => {
    const [error, found] = [content.error(), content.data()];
    if (isCode(error, 'body_expired')) return <Expired />;
    if (isCode(error, 'content_not_recorded')) return <NotRecorded />;
    if (error !== undefined) return <ErrorNotice error={error} />;
    return found ? <ContentTabs detail={detail} text={found.text} html={found.html} /> : <Loading label="Loading content" />;
  };
}

function NotRecorded() {
  return (
    <Notice tone="info" title="The content of this message was not recorded">
      This server does not keep message content (<code>Content:Mode=None</code>), so there is no text, HTML or attachment index to show and the message cannot be resent. The delivery events above are available.
    </Notice>
  );
}

function Expired() {
  return (
    <Notice tone="warn" title="The message content has expired">
      The stored subject, text and HTML are removed after the content retention period. The delivery events above are still available.
    </Notice>
  );
}

const CANNOT_RESEND = 'There is no stored content (expired or never recorded), so the message cannot be resent';

function ResendControl({ id, isPossible }: { id: string; isPossible: Live<boolean> }) {
  const isOpen = state(false);
  const result = state<ResendResponse | null>(null);
  const resend = action(() => api.resend(id));
  const open = () => {
    result.set(null);
    resend.clearError();
    isOpen.set(true);
  };
  const confirm = async () => {
    const made = await resend.run();
    if (!made) return;
    result.set(made);
    isOpen.set(false);
  };
  return (
    <>
      <Button onClick={open} disabled={() => !isPossible()} title={() => (isPossible() ? undefined : CANNOT_RESEND)}>
        Resend
      </Button>
      <Show when={isOpen}>
        {() => (
          <ConfirmDialog
            title="Resend this message?"
            confirmLabel="Resend message"
            danger={false}
            busy={resend.isBusy}
            error={resend.error}
            onConfirm={() => void confirm()}
            onCancel={() => isOpen.set(false)}
          >
            <p>This queues a new message with the same content for all recipients. They will receive it again.</p>
            <p class="muted small">
              If the original raw message was not retained, it is re-composed from the stored subject and body, so headers will not be byte-identical.
            </p>
          </ConfirmDialog>
        )}
      </Show>
      <Show when={result}>
        {(made) => (
          <div class="resend-result">
            <Notice tone="ok" title="Resend queued">
              <p>
                New message <a href={`/messages/${made().id}`}>{made().id}</a> was queued.
              </p>
              {made().recomposed && <p>It was re-composed from the stored content, so its headers are not byte-identical to the original.</p>}
            </Notice>
          </div>
        )}
      </Show>
    </>
  );
}

interface CancelControlProps {
  id: string;
  status: Live<string>;
  waiting: Live<string[]>;
  eventsFailed: Live<boolean>;
  onDone: () => void;
}

const EVENTS_UNKNOWN =
  'The delivery events could not be loaded, so it is not known which recipients are still waiting. Reload the events first.';
const WHAT_CANCEL_DOES = 'Stop delivery to the recipients that have not received this message yet';

function CancelControl({ id, status, waiting, eventsFailed, onDone }: CancelControlProps) {
  const offered = state<string[] | null>(null);
  const selected = state<string[]>([]);
  const result = state<CancelMessageResponse | null>(null);
  const cancel = action((recipients: string[]) => api.cancelMessage(id, recipients));
  const isPossible = derived(() => isCancellableStatus(status()) && (eventsFailed() || waiting().length > 0));

  const open = () => {
    result.set(null);
    cancel.clearError();
    selected.set(waiting());
    offered.set(waiting());
  };
  const confirm = async () => {
    if (selected().length === 0) return;
    const made = await cancel.run(selected());
    if (!made) return;
    result.set(made);
    offered.set(null);
    onDone();
  };
  return (
    <>
      <Show when={isPossible}>
        {() => (
          <Button onClick={open} disabled={eventsFailed} title={() => (eventsFailed() ? EVENTS_UNKNOWN : WHAT_CANCEL_DOES)}>
            Cancel delivery
          </Button>
        )}
      </Show>
      <Show when={offered}>
        {(recipients) => (
          <ConfirmDialog
            title="Cancel delivery?"
            confirmLabel={() =>
              selected().length === 1 ? 'Cancel delivery to 1 recipient' : `Cancel delivery to ${selected().length} recipients`
            }
            dismissLabel="Keep sending"
            confirmDisabled={() => selected().length === 0}
            busy={cancel.isBusy}
            error={cancel.error}
            onConfirm={() => void confirm()}
            onCancel={() => offered.set(null)}
          >
            <p>The message will not be sent to the recipients you select, now or on a later retry. This cannot be undone; to send it again use Resend.</p>
            {recipients().length > 1 ? (
              <CheckboxGroup
                legend="Recipients that have not received it yet"
                options={recipients()}
                selected={selected}
                onChange={selected.set}
              />
            ) : (
              <p>
                Recipient: <code>{recipients()[0]}</code>
              </p>
            )}
            <p class="muted small">
              A recipient whose delivery attempt is running at this moment cannot be stopped; it is left alone and finishes normally. No bounce message is sent to the sender.
            </p>
          </ConfirmDialog>
        )}
      </Show>
      {() => {
        const made = result();
        return made && <CancelResult result={made} />;
      }}
    </>
  );
}

function CancelResult({ result }: { result: CancelMessageResponse }) {
  return (
    <div class="resend-result" data-testid="cancel-result">
      <Notice
        tone={result.cancelled.length > 0 ? 'ok' : 'info'}
        title={
          result.cancelled.length === 0
            ? 'Nothing left to cancel'
            : result.cancelled.length === 1
              ? 'Delivery cancelled for 1 recipient'
              : `Delivery cancelled for ${result.cancelled.length} recipients`
        }
      >
        {result.cancelled.length > 0 ? <p>{result.cancelled.join(', ')}</p> : <p>The selected recipients were already cancelled.</p>}
        {result.inFlight.length > 0 && (
          <p>
            Not cancelled, because a delivery attempt is running right now: {result.inFlight.join(', ')}. It finishes normally; open this page again afterwards to see the outcome.
          </p>
        )}
        {result.transferHeld.length > 0 && <p>Not cancelled, because a storage backend switch holds them: {result.transferHeld.join(', ')}. Try again when the switch is finished or rolled back.</p>}
        {result.notWaiting.length > 0 && <p>Not waiting for delivery any more: {result.notWaiting.join(', ')}.</p>}
      </Notice>
    </div>
  );
}

function Detail({ id }: { id: string }): Child {
  const detail = loaded(() => api.message(id));
  const events = loaded(() => api.messageEvents(id));
  pageTitle(() => (detail.data()?.subject ? `Message: ${detail.data()?.subject}` : 'Message'));
  const failure = () => {
    if (isCode(detail.error(), 'message_not_found')) {
      return (
        <EmptyState title="Message not found" action={<a href="/messages">Back to messages</a>}>
          <p>There is no message with this id. It may be older than the event retention period.</p>
        </EmptyState>
      );
    }
    if (isCode(detail.error(), 'history_not_recorded')) return <HistoryNotRecorded what="Message details" />;
    return <ErrorNotice error={detail.error()} onRetry={detail.reload} />;
  };
  const waiting = () => () => (detail.error() === undefined ? <Loading label="Loading message" /> : failure());
  const reload = () => {
    detail.reload();
    events.reload();
  };
  return (
    <Show when={() => (detail.error() === undefined ? detail.data() : null)} otherwise={waiting}>
      {(d) => (
        <>
          <PageHeader
            title={() => d().subject || '(no subject)'}
            parent={{ href: '/messages', label: 'Messages' }}
            mark={() => <StatusChip status={d().status} />}
            subtitle={() => `From ${d().from}, ${formatDateTime(d().receivedAt)}`}
            actions={
              <>
                <CancelControl
                  id={id}
                  status={() => d().status}
                  waiting={derived(() => (events.data() ? waitingRecipients(d().recipients, events.data() ?? []) : []))}
                  eventsFailed={derived(() => events.error() !== undefined)}
                  onDone={reload}
                />
                <ResendControl id={id} isPossible={derived(() => d().content.state === 'available')} />
              </>
            }
          />
          <Card title="Details">{() => <Facts d={d()} />}</Card>
          <Card title="Delivery events">
            {() => {
              if (events.error() !== undefined) return <Problem of={events.error} onRetry={events.reload} />;
              const list = events.data();
              return list ? <EventTimeline events={list} /> : <Loading label="Loading events" />;
            }}
          </Card>
          <Card title="Content">{() => <Content detail={d()} />}</Card>
        </>
      )}
    </Show>
  );
}

function Facts({ d }: { d: MessageDetailData }) {
  return (
    <KeyValue
      items={[
        ['Received', <time dateTime={d.receivedAt}>{formatDateTime(d.receivedAt)}</time>],
        ['From', d.from],
        ['Recipients', d.recipients.join(', ') + (d.recipientCount && d.recipientCount > d.recipients.length ? ` and ${d.recipientCount - d.recipients.length} more` : '')],
        ['Size', formatBytes(d.size)],
        ['Raw message retained', d.rawRetained ? 'Yes' : 'No'],
        ['Message id', <code>{d.id}</code>],
      ]}
    />
  );
}

export default function MessageDetail({ id }: { id: string }) {
  const { historyMode } = useApp();
  if (historyMode() === 'statsonly') {
    return (
      <>
        <PageHeader title="Message" />
        <HistoryNotRecorded what="Message details" />
      </>
    );
  }
  return <Detail id={id} />;
}
