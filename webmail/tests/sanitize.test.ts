import { describe, expect, it } from 'vitest';
import { cleanMailIn, COMPOSE_PATH, editableFragment } from '../src/lib/sanitize';
import type { CleanMail } from '../src/lib/sanitize';

function clean(html: string, allowRemoteImages = false): CleanMail & { page: HTMLElement } {
  const mail = cleanMailIn(window, html, { allowRemoteImages, blockedLabel: (name) => `blocked ${name}` });
  const page = document.createElement('div');
  page.innerHTML = mail.html;
  return { ...mail, page };
}

const HOSTILE: [string, string][] = [
  ['a script', '<script>alert(1)</script>'],
  ['an event handler', '<img src="cid:a" onerror="alert(1)"><b onclick="alert(1)">x</b>'],
  ['an event handler in SVG', '<svg><animate onbegin="alert(1)" attributeName="x"/></svg>'],
  ['a script in SVG', '<svg><script>alert(1)</script></svg>'],
  ['a link that runs code', '<a href="javascript:alert(1)">x</a><a href=" java\nscript:alert(1)">y</a>'],
  ['a link to a page made of data', '<a href="data:text/html,<script>alert(1)</script>">x</a>'],
  ['a link to VBScript', '<a href="vbscript:msgbox(1)">x</a>'],
  ['a frame', '<iframe src="https://evil.example"></iframe><frameset><frame src="https://evil.example"></frameset>'],
  ['an embedded object', '<object data="https://evil.example"></object><embed src="https://evil.example">'],
  ['a form', '<form action="https://evil.example"><input name="password"><button>Go</button></form>'],
  ['a page that sends the reader away', '<meta http-equiv="refresh" content="0;url=https://evil.example">'],
  ['another base address', '<base href="https://evil.example/">'],
  ['a stylesheet from outside', '<link rel="stylesheet" href="https://evil.example/x.css">'],
  ['markup that changes when it is parsed again', '<math><mtext><table><mglyph><style><img src=x onerror=alert(1)></style></table></math>'],
  ['a comment that closes early', '<!--><img src=x onerror=alert(1)>-->'],
  ['a noscript element', '<noscript><p title="</noscript><img src=x onerror=alert(1)>"></noscript>'],
];
const FORBIDDEN = 'script, iframe, frame, frameset, object, embed, form, input, button, meta, base, link, svg, math, noscript';

describe('cleaning a message', () => {
  it.each(HOSTILE)('removes %s', (_, html) => {
    const { page } = clean(`<p>before</p>${html}<p>after</p>`);
    expect(page.querySelector(FORBIDDEN)).toBeNull();
    for (const element of page.querySelectorAll('*')) {
      for (const { name, value } of element.attributes) {
        expect(name).not.toMatch(/^on/);
        expect(value).not.toMatch(/^\s*(?:javascript|vbscript|data:text)/i);
      }
    }
    expect(page.textContent).toContain('before');
  });

  it('keeps the formatting of an ordinary message', () => {
    const { page } = clean('<h1>Prices</h1><table><tr><td align="right"><b>182</b></td></tr></table><ul><li>one</li></ul>');
    expect(page.querySelector('td b')?.textContent).toBe('182');
    expect(page.querySelector('li')?.textContent).toBe('one');
  });

  it('opens links in a new tab that knows nothing about this one', () => {
    const { page } = clean('<a href="https://shop.example/a?b=1" target="_top">shop</a>');
    const link = page.querySelector('a');
    expect(link?.getAttribute('href')).toBe('https://shop.example/a?b=1');
    expect(link?.target).toBe('_blank');
    expect(link?.rel).toBe('noopener noreferrer nofollow');
  });

  it('turns mail addresses into links to the composer', () => {
    const { page } = clean('<a href="mailto:lan@example.com?subject=Hi">write</a>');
    expect(page.querySelector('a')?.getAttribute('href')).toBe(
      COMPOSE_PATH + encodeURIComponent('mailto:lan@example.com?subject=Hi'),
    );
  });
});

describe('the look of a message', () => {
  it('keeps its sizes, its alignment and its direction', () => {
    const { page } = clean('<table width="600" align="center" cellpadding="8" dir="rtl"><tr><td valign="top" height="20">x</td></tr></table>');
    const table = page.querySelector('table');
    expect(['width', 'align', 'cellpadding', 'dir'].map((name) => table?.getAttribute(name))).toEqual(['600', 'center', '8', 'rtl']);
    const cell = page.querySelector('td');
    expect(['valign', 'height'].map((name) => cell?.getAttribute(name))).toEqual(['top', '20']);
  });

  it.each(['/api/v1/session', 'logo.png', '../logo.png', '?x=1'])('cannot load %s from this server', (address) => {
    const { page } = clean(`<img src="${address}"><a href="${address}">x</a><table background="${address}"><tr><td>y</td></tr></table>`);
    expect(page.querySelector('[src], [href], [background]')).toBeNull();
  });
});

describe('remote images', () => {
  it('are replaced by a note and counted', () => {
    const { page, blockedImages, html } = clean('<img src="https://cdn.example/img/head.png" width="300"><img src="//cdn.example/b.png" alt="Logo">');
    expect(blockedImages).toBe(2);
    expect(clean('<img src="ht&#10;tps://cdn.example/a.png"><img src="https:cdn.example/b.png">').blockedImages).toBe(2);
    expect(html).not.toContain('cdn.example');
    expect([...page.querySelectorAll('.eggmail-blocked-image')].map((note) => note.textContent)).toEqual(['blocked head.png', 'Logo']);
  });

  it('that are tracking pixels vanish without a note', () => {
    const { page, blockedImages } = clean('<p>Hi</p><img src="https://track.example/o.gif" width="1" height="1">');
    expect(blockedImages).toBe(0);
    expect(page.querySelector('img, .eggmail-blocked-image')).toBeNull();
  });

  it('in styles and backgrounds are blocked too', () => {
    const { html, blockedImages } = clean(
      `<html><head><style>@import url("https://evil.example/a.css"); p{background:url( 'https://evil.example/b.png' )}</style></head>
       <body><p style="color:red;background-image:url(https://evil.example/c.png)">x</p>
       <table background="https://evil.example/d.png"><tr><td>y</td></tr></table></body></html>`,
    );
    expect(html).not.toContain('evil.example');
    expect(blockedImages).toBe(3);
  });

  it('stay when the reader asked for them', () => {
    const styles = '<style>@import url("https://fonts.example/css?a@400;700"); p{background:url(https://cdn.example/p.png)}</style>';
    const { page, html, blockedImages } = clean(`${styles}<p>Hi</p><img src="https://cdn.example/head.png">`, true);
    expect(blockedImages).toBe(0);
    expect(html).toContain('<style> p{background:url(https://cdn.example/p.png)}</style>');
    expect(page.querySelector('img')?.getAttribute('src')).toBe('https://cdn.example/head.png');
  });
});

describe('images inside the message', () => {
  it('are named so that they can be fetched', () => {
    const { page, inlineImages } = clean('<img src="cid:logo%40shop"><img src="CID:logo@shop">');
    expect(inlineImages).toEqual(['logo@shop']);
    expect(page.querySelector('img')?.hasAttribute('src')).toBe(false);
    expect(page.querySelector('img')?.dataset.cid).toBe('logo@shop');
  });
});

describe('colors of a message', () => {
  it('are left to the theme when the message chooses none', () => {
    expect(clean('<p>plain <b>bold</b></p>').hasOwnColors).toBe(false);
    expect(clean('<p style="margin:0;background:none">x</p>').hasOwnColors).toBe(false);
  });

  it.each(['<p style="color:#333">x</p>', '<body bgcolor="#fff">x</body>', '<font color="red">x</font>', '<style>p{background:#fff}</style><p>x</p>'])(
    'are kept with a light page for %s',
    (html) => expect(clean(html).hasOwnColors).toBe(true),
  );
});

describe('the quoted conversation', () => {
  it('is folded away at the end of a reply', () => {
    const { page } = clean('<p>Yes.</p><blockquote type="cite">Can you?</blockquote>');
    expect(page.querySelector('details > summary')).not.toBeNull();
    expect(page.querySelector('details blockquote')?.textContent).toBe('Can you?');
  });

  it.each(['<blockquote type="cite">All of it</blockquote>', '<blockquote type="cite">Question</blockquote><p>Answer below</p>'])(
    'stays open when it is not the end: %s',
    (html) => expect(clean(html).page.querySelector('details')).toBeNull(),
  );
});

describe('html that is edited', () => {
  it('keeps simple formatting and drops styles, forms and remote images', () => {
    const page = document.createElement('div');
    const html = '<p style="color:red" onclick="x()">Hi <b>there</b></p><form><input></form><img src="https://a.example/b.png"><img src="cid:c">';
    page.append(editableFragment(html, window));
    expect(page.querySelector('b')?.textContent).toBe('there');
    expect(page.querySelector('[style], [onclick], form, input')).toBeNull();
    expect([...page.querySelectorAll('img')].map((image) => image.getAttribute('src'))).toEqual(['cid:c']);
  });
});
