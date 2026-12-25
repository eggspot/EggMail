import { surroundings } from '../../../web-shared/surroundings';

const PAGES = `${import.meta.env.BASE_URL}frames/`;

function pageWith(images: string): string {
  const policy = `default-src 'none'; style-src 'unsafe-inline'; img-src ${images}; base-uri 'none'; form-action 'none'`;
  return `<!doctype html><html><head><meta charset="UTF-8"><meta http-equiv="Content-Security-Policy" content="${policy}"><meta name="referrer" content="no-referrer"><title>Message</title></head><body></body></html>`;
}

export function innerPage(showsRemoteImages: boolean): { src: string } | { srcdoc: string } {
  if (surroundings().isEmbedded) return { srcdoc: pageWith(showsRemoteImages ? 'blob: data: https: http:' : 'blob: data:') };
  return { src: `${PAGES}${showsRemoteImages ? 'message-with-images' : 'message'}.html` };
}
