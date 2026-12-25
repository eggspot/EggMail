import { Each, Show, batch, createRef, derived, effect, focusWhenShown, onShown, state } from 'eggmail-ui';
import type { Child, May } from 'eggmail-ui';
import { api } from '../api/endpoints';
import { ApiError } from '../api/client';
import { fieldErrors, friendlyMessage, errorFootnote, isCode } from '../api/errorMessages';
import type { SendMessageResponse } from '../api/types';
import { Button, Card, ErrorNotice, Field, Notice, PageHeader, TextField } from '../components/ui';
import { formatBytes } from '../lib/format';
import { pageTitle } from '../lib/hooks';
import { emptySendForm, formFieldFor, newIdempotencyKey, validateSendForm } from '../lib/messages';
import type { AttachmentInput, SendFormValues } from '../lib/messages';
import { useApp } from '../state/app';

const DEFAULT_LIMITS = { maxMessageBytes: 26214400, maxRecipients: 50 };

function readFile(file: File): Promise<AttachmentInput> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => {
      const s = String(reader.result);
      resolve({ filename: file.name, content_type: file.type || 'application/octet-stream', content: s.slice(s.indexOf(',') + 1), size: file.size });
    };
    reader.onerror = () => reject(reader.error ?? new Error('Could not read the file'));
    reader.readAsDataURL(file);
  });
}

interface TextAreaProps {
  label: string;
  value: May<string>;
  onInput: (v: string) => void;
  error?: May<string | undefined>;
  hint?: string;
  rows?: number;
}

function TextArea({ label, value, onInput, error, hint, rows = 6 }: TextAreaProps) {
  return (
    <Field label={label} error={error} hint={hint}>
      {({ id, describedBy, invalid }) => (
        <textarea
          id={id}
          rows={rows}
          value={value}
          aria-describedby={describedBy}
          aria-invalid={invalid}
          onInput={(e) => onInput(e.currentTarget.value)}
        />
      )}
    </Field>
  );
}

function Accepted({ result }: { result: SendMessageResponse }) {
  const { historyMode } = useApp();
  const isRecorded = historyMode() === 'full';
  const notice = createRef<HTMLDivElement>();
  focusWhenShown(() => notice.current);
  return (
    <div ref={notice} tabIndex={-1} data-testid="send-result">
      <Notice tone="ok" title="Message accepted">
        <p>
          Status <strong>{result.status}</strong> for {result.recipients} recipient{result.recipients === 1 ? '' : 's'}. Message id{' '}
          {isRecorded ? <a href={`/messages/${result.id}`}>{result.id}</a> : <code>{result.id}</code>}.
        </p>
        {!isRecorded && <p class="small">Per-message history is not recorded on this server, so this id cannot be looked up. It is only useful for log correlation.</p>}
      </Notice>
    </div>
  );
}

function Refused({ error }: { error: unknown }) {
  if (!isCode(error, 'domain_not_verified')) return <ErrorNotice error={error} title="The message was not sent" />;
  const foot = error instanceof ApiError && errorFootnote(error);
  return (
    <Notice tone="bad" title="The From domain is not verified">
      <p>{friendlyMessage(error)}</p>
      <p>
        <a href="/domains">Open the domains page</a> to publish the DNS records and verify the domain.
      </p>
      {foot && <p class="muted small">{foot}</p>}
    </Notice>
  );
}

type TextName = { [K in keyof SendFormValues]: SendFormValues[K] extends string ? K : never }[keyof SendFormValues];

export default function Send() {
  pageTitle('Send test message');
  const { capabilities } = useApp();
  const limits = capabilities()?.limits ?? DEFAULT_LIMITS;
  const values = state<SendFormValues>(emptySendForm);
  const clientErrors = state<Record<string, string>>({});
  const serverError = state<unknown>(undefined);
  const isBusy = state(false);
  const result = state<SendMessageResponse | null>(null);
  const fileError = state('');
  const formElement = createRef<HTMLFormElement>();
  const invalidTries = state(0);
  let lastTry: { key: string; signature: string } | null = null;

  const attachments = derived(() => values().attachments);
  const hasAttachments = derived(() => attachments().length > 0);
  const serverFields = derived(() => {
    const fields: Record<string, string> = {};
    for (const [field, message] of Object.entries(fieldErrors(serverError()))) fields[formFieldFor(field)] ??= message;
    return fields;
  });
  const errorOf = (field: string) => () => clientErrors()[field] ?? serverFields()[field];
  const set = (change: Partial<SendFormValues>) => values.update((before) => ({ ...before, ...change }));
  const text = (name: TextName) => ({ value: () => values()[name], onInput: (typed: string) => set({ [name]: typed }) });

  effect(() => {
    if (invalidTries()) onShown(() => formElement.current?.querySelector<HTMLElement>('[aria-invalid="true"]')?.focus());
  });

  const onFiles = async (input: HTMLInputElement) => {
    const files = [...(input.files ?? [])];
    fileError.set('');
    try {
      const read = await Promise.all(files.map(readFile));
      set({ attachments: [...attachments(), ...read] });
    } catch {
      fileError.set('One of the files could not be read.');
    }
    input.value = '';
  };

  const submit = async (e: Event) => {
    e.preventDefault();
    result.set(null);
    serverError.set(undefined);
    const { errors, request } = validateSendForm(values(), limits);
    clientErrors.set(errors);
    if (!request) return invalidTries.update((count) => count + 1);
    const signature = JSON.stringify(request);
    if (lastTry?.signature !== signature) lastTry = { key: newIdempotencyKey(), signature };
    isBusy.set(true);
    try {
      result.set(await api.send(request, lastTry.key));
      lastTry = null;
    } catch (error) {
      serverError.set(error);
    } finally {
      isBusy.set(false);
    }
  };

  const clear = () => {
    lastTry = null;
    batch(() => {
      values.set(emptySendForm);
      clientErrors.set({});
      serverError.set(undefined);
      result.set(null);
    });
  };

  const outcome = (): Child => {
    const accepted = result();
    if (accepted) return <Accepted result={accepted} />;
    return serverError() !== undefined && <Refused error={serverError()} />;
  };

  return (
    <>
      <PageHeader title="Send test message" subtitle="Sends a real message through POST /api/v1/messages. The From domain must be a verified domain." />
      {outcome}
      <Card>
        <form ref={formElement} onSubmit={submit} noValidate class="stack" aria-label="Send a test message">
          <div class="form-grid">
            <TextField label="From" {...text('from')} error={errorOf('from')} hint="sender@example.com or Name <sender@example.com>" autocomplete="off" required />
            <TextField label="Reply-To (optional)" {...text('replyTo')} error={errorOf('reply_to')} autocomplete="off" />
          </div>
          <TextArea label="To" {...text('to')} error={errorOf('to')} rows={2} hint={`Separate addresses with commas, spaces or new lines. At most ${limits.maxRecipients} recipients in total.`} />
          <div class="form-grid">
            <TextField label="Cc (optional)" {...text('cc')} error={errorOf('cc')} autocomplete="off" />
            <TextField label="Bcc (optional)" {...text('bcc')} error={errorOf('bcc')} autocomplete="off" />
          </div>
          <TextField label="Subject" {...text('subject')} error={errorOf('subject')} autocomplete="off" required />
          <TextArea label="Text body" {...text('text')} error={errorOf('text')} hint="Plain text part. Provide a text body, an HTML body, or both." />
          <TextArea label="HTML body (optional)" {...text('html')} error={errorOf('html')} />
          <div class="form-grid">
            <TextField label="Tags (optional)" {...text('tags')} error={errorOf('tags')} hint="Comma separated" autocomplete="off" />
          </div>
          <TextArea label="Extra headers (optional)" {...text('headers')} error={errorOf('headers')} rows={3} hint="One per line, as Name: value. Line breaks inside a value are not allowed." />

          <Field
            label="Attachments (optional)"
            error={() => errorOf('attachments')() || fileError() || undefined}
            hint={`Total size must stay under ${formatBytes(limits.maxMessageBytes)}.`}
          >
            {({ id, describedBy, invalid }) => (
              <input id={id} type="file" multiple aria-describedby={describedBy} aria-invalid={invalid} onChange={(e) => void onFiles(e.currentTarget)} />
            )}
          </Field>
          <Show when={hasAttachments}>
            {() => (
              <>
                <ul class="plain-list" aria-label="Selected attachments">
                  <Each of={attachments} by={(attachment) => attachment.filename}>
                    {(attachment) => (
                      <li class="row">
                        <span>
                          {attachment().filename} <span class="muted">({formatBytes(attachment().size)})</span>
                        </span>
                        <Button
                          variant="ghost"
                          onClick={() => set({ attachments: attachments().filter((each) => each !== attachment()) })}
                          aria-label={`Remove ${attachment().filename}`}
                        >
                          Remove
                        </Button>
                      </li>
                    )}
                  </Each>
                </ul>
                <p class="muted small">{() => formatBytes(attachments().reduce((sum, { size }) => sum + size, 0))} in total.</p>
                <div class="check-field">
                  <input
                    id="store-attachments"
                    type="checkbox"
                    checked={() => values().storeAttachments}
                    onChange={(e) => set({ storeAttachments: e.currentTarget.checked })}
                  />
                  <label for="store-attachments">Store the attachments so this message can be resent later (the server may need attachment storage enabled)</label>
                </div>
              </>
            )}
          </Show>

          <div class="row">
            <Button type="submit" variant="primary" busy={isBusy}>
              {() => (isBusy() ? 'Sending...' : 'Send message')}
            </Button>
            <Button onClick={clear}>Clear form</Button>
          </div>
        </form>
      </Card>
    </>
  );
}
