
export const FRAME_CSP = "default-src 'none'; img-src data:; base-uri 'none'; form-action 'none'";

export function buildSrcDoc(html: string): string {
  const cleaned = removeHeadTags(html);
  return (
    '<!doctype html><html><head><meta charset="utf-8">' +
    `<meta http-equiv="Content-Security-Policy" content="${FRAME_CSP}">` +
    '<meta name="referrer" content="no-referrer">' +
    '</head><body>' +
    cleaned +
    '</body></html>'
  );
}

export function removeHeadTags(html: string): string {
  const start = /<\s*(?:meta|base|link)(?![A-Za-z0-9-])/gi;
  let out = '';
  let from = 0;
  for (let m = start.exec(html); m !== null; m = start.exec(html)) {
    const end = tagEnd(html, m.index + m[0].length);
    if (end < 0) break;
    out += html.slice(from, m.index);
    from = end;
    start.lastIndex = end;
  }
  out += html.slice(from);
  return out.replace(/<(?=\s*(?:meta|base|link)(?![A-Za-z0-9-]))/gi, '&lt;');
}

function tagEnd(html: string, i: number): number {
  let quote = '';
  for (; i < html.length; i++) {
    const c = html[i];
    if (quote !== '') {
      if (c === quote) quote = '';
    } else if (c === '"' || c === "'") {
      quote = c;
    } else if (c === '>') {
      return i + 1;
    }
  }
  return -1;
}

export function MessageHtmlFrame({ html, title = 'Message HTML (sandboxed)' }: { html: string; title?: string }) {
  return (
    <div class="stack">
      <p class="muted small">Remote content, scripts, forms, links and styling are blocked. Use the Text tab if the layout looks plain.</p>
      <iframe sandbox="" referrerpolicy="no-referrer" title={title} class="html-frame" srcdoc={buildSrcDoc(html)} />
    </div>
  );
}
