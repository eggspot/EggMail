import { contentIdOf } from './sanitize';

const IMAGE_TAG = /<img\b(?:"[^"]*"|'[^']*'|[^>"'])*>/gi;
const SOURCE = /\ssrc\s*=\s*"([^"]*)"/i;
const CONTENT_ID = /\sdata-cid\s*=\s*"([^"]*)"/i;
const DATA_IMAGE = /^data:(image\/(?:png|gif|jpe?g|webp));base64,([a-z0-9+/=\s]+)$/i;
const SHOWN_TYPES = new Set(['image/png', 'image/gif', 'image/jpeg', 'image/webp', 'image/avif', 'image/bmp']);

export interface ImageOfData {
  contentId: string;
  file: Blob;
  name: string;
}

export function imageType(contentType: string): string | null {
  const type = contentType.toLowerCase().replace('image/jpg', 'image/jpeg');
  return SHOWN_TYPES.has(type) ? type : null;
}

export function newContentId(): string {
  const bytes = crypto.getRandomValues(new Uint8Array(12));
  return `image-${Array.from(bytes, (byte) => byte.toString(16).padStart(2, '0')).join('')}`;
}

export function blobOfDataAddress(address: string): Blob | null {
  const parts = DATA_IMAGE.exec(address);
  if (!parts?.[1] || !parts[2]) return null;
  try {
    const bytes = Uint8Array.from(atob(parts[2].replace(/\s/g, '')), (character) => character.charCodeAt(0));
    return new Blob([bytes], { type: parts[1].toLowerCase() });
  } catch {
    return null;
  }
}

export function withContentIds(html: string): string {
  return html.replace(IMAGE_TAG, (tag) => {
    const contentId = CONTENT_ID.exec(tag)?.[1];
    if (!contentId) return tag;
    return tag.replace(CONTENT_ID, '').replace(SOURCE, ` src="cid:${contentId}"`);
  });
}

export function withShownImages(html: string, addressOf: (contentId: string) => string | undefined): string {
  return html.replace(IMAGE_TAG, (tag) => {
    const source = SOURCE.exec(tag)?.[1] ?? '';
    if (!/^cid:/i.test(source)) return tag;
    const contentId = contentIdOf(source);
    const address = addressOf(contentId);
    return address ? tag.replace(SOURCE, ` src="${address}" data-cid="${contentId}"`) : '';
  });
}

export function withDataAddresses(html: string, addresses: Map<string, string>): string {
  return html.replace(IMAGE_TAG, (tag) => {
    const contentId = CONTENT_ID.exec(tag)?.[1];
    if (!contentId) return tag;
    const address = addresses.get(contentId);
    return address ? tag.replace(CONTENT_ID, '').replace(SOURCE, ` src="${address}"`) : '';
  });
}

export function takeDataImages(html: string): { html: string; images: ImageOfData[] } {
  const images: ImageOfData[] = [];
  const taken = html.replace(IMAGE_TAG, (tag) => {
    const file = blobOfDataAddress(SOURCE.exec(tag)?.[1] ?? '');
    if (!file) return tag;
    const contentId = newContentId();
    images.push({ contentId, file, name: `${contentId}.${file.type.slice('image/'.length)}` });
    return tag.replace(SOURCE, ` src="cid:${contentId}"`);
  });
  return { html: taken, images };
}

export function usesImage(html: string, contentId: string): boolean {
  return html.includes(`cid:${contentId}`);
}
