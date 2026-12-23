import type { Contact, Message } from '../api/types';
import { cleanQuote, QUOTE_CLASS, SIGNATURE_CLASS } from './sanitize';

const QUOTE_LINE = 'margin:0 0 0 8px;padding-left:12px;border-left:2px solid #cfc8b8';
const EMPTY_LINE = '<div><br></div>';

export interface QuoteTexts {
  wrote: (date: string, person: string) => string;
  forwarded: string;
  from: string;
  date: string;
  subject: string;
  to: string;
  cc: string;
}

export function escaped(text: string): string {
  return text.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;');
}

export function htmlOfText(text: string): string {
  const lines = text.replace(/\r\n?/g, '\n').split('\n');
  return lines.map((line) => `<div>${escaped(line).replace(/ {2}/g, ' &nbsp;') || '<br>'}</div>`).join('');
}

function shown(person: Contact): string {
  return person.name ? `${person.name} <${person.address}>` : person.address;
}

async function contentOf(message: Message): Promise<string> {
  return message.html !== null ? cleanQuote(message.html) : htmlOfText(message.text ?? '');
}

export async function replyQuote(message: Message, date: string, texts: QuoteTexts): Promise<string> {
  const person = message.from ? shown(message.from) : '';
  const line = `<div>${escaped(texts.wrote(date, person))}</div>`;
  return `${line}<blockquote type="cite" style="${QUOTE_LINE}">${await contentOf(message)}</blockquote>`;
}

export async function forwardQuote(message: Message, date: string, texts: QuoteTexts): Promise<string> {
  const people = (list: Contact[]) => list.map(shown).join(', ');
  const rows: [string, string][] = [
    [texts.from, message.from ? shown(message.from) : ''],
    [texts.date, date],
    [texts.subject, message.subject ?? ''],
    [texts.to, people(message.to)],
    [texts.cc, people(message.cc)],
  ];
  const head = rows.filter(([, value]) => value).map(([name, value]) => `<div>${escaped(name)}: ${escaped(value)}</div>`);
  return `<div>${escaped(texts.forwarded)}</div>${head.join('')}<br>${await contentOf(message)}`;
}

export function withQuote(html: string, quote: string | null): string {
  return quote === null ? html : `${html}<div><br></div><div class="${QUOTE_CLASS}">${quote}</div>`;
}

export function withSignature(signature: string): string {
  return signature.trim() ? `${EMPTY_LINE}${EMPTY_LINE}<div class="${SIGNATURE_CLASS}">${signature}</div>` : EMPTY_LINE;
}

export function subjectWith(prefix: 'Re' | 'Fwd', subject: string | null): string {
  const known = prefix === 'Re' ? /^\s*(?:re|trả lời|tr)\s*(?:\[\d+\])?\s*:/i : /^\s*(?:fwd?|chuyển tiếp|cht)\s*:/i;
  const text = subject?.trim() ?? '';
  return known.test(text) ? text : `${prefix}: ${text}`.trimEnd();
}
