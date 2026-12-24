import { COMPOSE_PATH } from './sanitize';

export interface TextPart {
  text: string;
  address: string | null;
}

export interface TextBlock {
  isQuote: boolean;
  text: string;
}

const LINKS = /https?:\/\/[^\s<>"]+|www\.[^\s<>"]+\.[^\s<>"]+|[\p{L}\p{N}._%+-]+@[\p{L}\p{N}-]+(?:\.[\p{L}\p{N}-]+)+/giu;

function withoutTrailing(link: string): string {
  let end = link.length;
  while (end > 0) {
    const last = link[end - 1] ?? '';
    const isOpenBracket = last === ')' && link.slice(0, end).split('(').length > link.slice(0, end - 1).split(')').length;
    if (!/[.,;:!?'"\])}*_]/.test(last) || isOpenBracket) break;
    end -= 1;
  }
  return link.slice(0, end);
}

function addressOf(link: string): string {
  if (/^https?:/i.test(link)) return link;
  if (/^www\./i.test(link)) return `https://${link}`;
  return COMPOSE_PATH + encodeURIComponent(`mailto:${link}`);
}

export function partsOf(text: string): TextPart[] {
  const parts: TextPart[] = [];
  let position = 0;
  for (const match of text.matchAll(LINKS)) {
    const link = withoutTrailing(match[0]);
    if (!link) continue;
    if (match.index > position) parts.push({ text: text.slice(position, match.index), address: null });
    parts.push({ text: link, address: addressOf(link) });
    position = match.index + link.length;
  }
  if (position < text.length) parts.push({ text: text.slice(position), address: null });
  return parts;
}

export function blocksOf(text: string): TextBlock[] {
  const blocks: { isQuote: boolean; lines: string[] }[] = [];
  for (const line of text.replace(/\r\n?/g, '\n').trimEnd().split('\n')) {
    const isQuote = line.startsWith('>');
    const last = blocks.at(-1);
    if (last && last.isQuote === isQuote) last.lines.push(line);
    else blocks.push({ isQuote, lines: [line] });
  }
  return blocks.map(({ isQuote, lines }) => ({ isQuote, text: lines.join('\n') }));
}
