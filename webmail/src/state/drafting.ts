import { mail } from '../api/mail';
import type { Contact, Mailbox, Message, Signature } from '../api/types';
import { usesImage } from '../lib/inlineImages';
import { hasAddress, isComplete, recipientOf, recipientsOf, without } from '../lib/people';
import type { Recipient } from '../lib/people';
import { forwardQuote, htmlOfText, replyQuote, subjectWith, withSignature } from '../lib/quote';
import type { QuoteTexts } from '../lib/quote';
import { splitDraft } from '../lib/sanitize';
import type { DraftFields, DraftStart } from './openDraft';

export type AnswerMode = 'reply' | 'reply_all' | 'forward';

export interface QuoteWording {
  texts: QuoteTexts;
  dateOf: (iso: string) => string;
}

const NO_SIGNATURE: Signature = { html: '', onNewMail: false, onReplies: false };
const signatures = new Map<string, Signature>();

export async function signatureOf(mailboxId: string): Promise<Signature> {
  const known = signatures.get(mailboxId);
  if (known) return known;
  const signature = await mail.signature(mailboxId).catch(() => null);
  if (signature) signatures.set(mailboxId, signature);
  return signature ?? NO_SIGNATURE;
}

export function rememberSignature(mailboxId: string, signature: Signature): void {
  signatures.set(mailboxId, signature);
}

const recipients = (people: Contact[]): Recipient[] =>
  people.map((person) => ({ ...person, isValid: isComplete(person.address) }));

const NO_FIELDS: DraftFields = { from: '', to: [], cc: [], bcc: [], subject: '' };

export async function startNew(mailbox: Mailbox, fields: Partial<DraftFields> = {}, text = ''): Promise<DraftStart> {
  const signature = await signatureOf(mailbox.id);
  const written = text ? htmlOfText(text) : '';
  const html = written + withSignature(signature.onNewMail ? signature.html : '');
  return { mailboxId: mailbox.id, fields: { ...NO_FIELDS, from: mailbox.address, ...fields }, html };
}

export async function startFromLink(mailbox: Mailbox, link: string): Promise<DraftStart> {
  const { fields, text } = readMailto(link);
  return startNew(mailbox, fields, text);
}

export function readMailto(link: string): { fields: Partial<DraftFields>; text: string } {
  const [address = '', query = ''] = link.replace(/^mailto:/i, '').split('?', 2);
  const values = new Map<string, string>();
  for (const part of query.split('&')) {
    const [name = '', value = ''] = part.split('=', 2);
    const key = decoded(name).toLowerCase();
    if (key) values.set(key, [values.get(key), decoded(value)].filter(Boolean).join(','));
  }
  return {
    fields: {
      to: recipientsOf([decoded(address), values.get('to') ?? ''].join(',')),
      cc: recipientsOf(values.get('cc') ?? ''),
      bcc: recipientsOf(values.get('bcc') ?? ''),
      subject: values.get('subject') ?? '',
    },
    text: values.get('body') ?? '',
  };
}

function decoded(text: string): string {
  try {
    return decodeURIComponent(text);
  } catch {
    return text;
  }
}

function answeredAs(mailbox: Mailbox, message: Message): string {
  const people = message.kind === 'sent' && message.from ? [message.from] : [...message.to, ...message.cc, ...message.bcc];
  const own = people.find((person) => hasAddress(mailbox, person.address));
  const wanted = own?.address.toLowerCase();
  return mailbox.aliases.find((alias) => alias.toLowerCase() === wanted) ?? mailbox.address;
}

export function answerRecipients(mailbox: Mailbox, message: Message, mode: 'reply' | 'reply_all'): Pick<DraftFields, 'to' | 'cc'> {
  const isMine = (person: Contact) => hasAddress(mailbox, person.address);
  const isFromMe = message.from !== null && isMine(message.from);
  const senders = message.replyTo.length ? message.replyTo : message.from ? [message.from] : [];
  if (isFromMe) return { to: recipients(message.to), cc: mode === 'reply_all' ? recipients(message.cc) : [] };
  if (mode === 'reply') return { to: recipients(without(senders, () => false)), cc: [] };
  const to = without([...senders, ...message.to], isMine);
  const known = new Set(to.map((person) => person.address.toLowerCase()));
  const cc = without(message.cc, (person) => isMine(person) || known.has(person.address.toLowerCase()));
  return { to: recipients(to.length ? to : senders), cc: recipients(cc) };
}

export async function startAnswer(
  mailbox: Mailbox,
  message: Message,
  mode: AnswerMode,
  { texts, dateOf }: QuoteWording,
): Promise<DraftStart> {
  const date = dateOf(message.sentAt ?? message.receivedAt);
  const isForward = mode === 'forward';
  const [signature, quote] = await Promise.all([
    signatureOf(mailbox.id),
    isForward ? forwardQuote(message, date, texts) : replyQuote(message, date, texts),
  ]);
  const people = isForward ? { to: [], cc: [] } : answerRecipients(mailbox, message, mode);
  const subject = subjectWith(isForward ? 'Fwd' : 'Re', message.subject);
  const isKept = (contentId: string | null) => isForward || (contentId !== null && usesImage(quote, contentId));
  return {
    mailboxId: mailbox.id,
    fields: { ...NO_FIELDS, ...people, from: answeredAs(mailbox, message), subject },
    html: withSignature(signature.onReplies ? signature.html : ''),
    quote,
    original: { id: message.id, action: isForward ? 'forward' : 'reply' },
    attachments: message.attachments
      .filter((attachment) => isKept(attachment.contentId))
      .map((attachment) => ({ attachment, messageId: message.id })),
    isAnswer: true,
  };
}

export async function startFromDraft(mailbox: Mailbox, draft: Message, approvalId: string | null): Promise<DraftStart> {
  const { html, quote } = await splitDraft(draft.html ?? htmlOfText(draft.text ?? ''));
  const typed = (texts: string[] | undefined, people: Contact[]) =>
    texts ? texts.map(recipientOf).filter((recipient) => recipient !== null) : recipients(people);
  return {
    mailboxId: mailbox.id,
    fields: {
      from: draft.from?.address ?? mailbox.address,
      to: typed(draft.draft?.to, draft.to),
      cc: typed(draft.draft?.cc, draft.cc),
      bcc: typed(draft.draft?.bcc, draft.bcc),
      subject: draft.subject ?? '',
    },
    html,
    quote,
    original: draft.draft?.original ?? null,
    draftId: draft.id,
    approvalId,
    attachments: draft.attachments.map((attachment) => ({ attachment, messageId: draft.id })),
    isAnswer: draft.draft?.original != null,
    asksForReceipt: draft.asksForReceipt,
  };
}

export async function startAgain(mailbox: Mailbox, message: Message): Promise<DraftStart> {
  return { ...(await startFromDraft(mailbox, message, null)), draftId: null };
}
