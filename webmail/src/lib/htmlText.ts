const BLOCK_END = /<\/(?:p|div|li|blockquote|h[1-6]|tr|pre)>|<br\s*\/?>/gi;
const INVISIBLE = /<(style|script|head|title)\b[\s\S]*?<\/\1>/gi;
const ENTITIES: Record<string, string> = { amp: '&', lt: '<', gt: '>', quot: '"', nbsp: ' ', '#39': "'" };

export function textOfHtml(html: string): string {
  return html
    .replace(INVISIBLE, ' ')
    .replace(BLOCK_END, ' ')
    .replace(/<[^>]*>/g, '')
    .replace(/&(amp|lt|gt|quot|nbsp|#39);/g, (_, name: string) => ENTITIES[name] ?? '')
    .replace(/\s+/g, ' ')
    .trim();
}
