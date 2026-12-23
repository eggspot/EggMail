import { beforeEach, describe, expect, it } from 'vitest';
import { useAsCleanRoom } from '../src/lib/cleanRoom';
import { textOfHtml } from '../src/lib/htmlText';
import { takeDataImages, usesImage, withContentIds, withDataAddresses, withShownImages } from '../src/lib/inlineImages';
import { leaveTo, linkAddress } from '../src/lib/links';
import { blocksOf, partsOf } from '../src/lib/plainText';
import { escaped, forwardQuote, htmlOfText, replyQuote, subjectWith, withQuote, withSignature } from '../src/lib/quote';
import { splitDraft } from '../src/lib/sanitize';
import { answerRecipients, readMailto } from '../src/state/drafting';
import { en } from '../src/i18n/en';
import { LAN, mailbox, message, MINH } from './samples';

const HUONG = { name: 'Phạm Thu Hương', address: 'huong@example.com' };
const PIXEL = 'data:image/png;base64,iVBORw0KGgo=';

beforeEach(() => useAsCleanRoom(window));

describe('the subject of an answer', () => {
  it.each([
    ['Re', 'Offer', 'Re: Offer'],
    ['Re', 'RE: Offer', 'RE: Offer'],
    ['Re', 'Trả lời: Báo giá', 'Trả lời: Báo giá'],
    ['Re', null, 'Re:'],
    ['Fwd', 'Re: Offer', 'Fwd: Re: Offer'],
    ['Fwd', 'FW: Offer', 'FW: Offer'],
  ] as const)('%s of %s is %s', (prefix, subject, expected) => {
    expect(subjectWith(prefix, subject)).toBe(expected);
  });
});

describe('who gets an answer', () => {
  const own = mailbox({ aliases: ['sales@gommoc.example'] });
  const received = message({ from: MINH, to: [LAN, HUONG], cc: [{ address: 'SALES@gommoc.example' }, { address: 'boss@example.com' }] });
  const addresses = (list: { address: string }[]) => list.map(({ address }) => address);

  it('is the sender', () => {
    const { to, cc } = answerRecipients(own, received, 'reply');
    expect(addresses(to)).toEqual([MINH.address]);
    expect(cc).toEqual([]);
  });

  it('is everybody but me when answering all', () => {
    const { to, cc } = answerRecipients(own, received, 'reply_all');
    expect(addresses(to)).toEqual([MINH.address, HUONG.address]);
    expect(addresses(cc)).toEqual(['boss@example.com']);
  });

  it('is the address the sender asks for', () => {
    const { to } = answerRecipients(own, message({ replyTo: [{ address: 'orders@example.com' }] }), 'reply');
    expect(addresses(to)).toEqual(['orders@example.com']);
  });

  it('is whom I wrote to when I answer my own message', () => {
    const { to } = answerRecipients(own, message({ from: LAN, to: [MINH], kind: 'sent' }), 'reply');
    expect(addresses(to)).toEqual([MINH.address]);
  });
});

describe('quoting', () => {
  it('names who wrote what and when, as text', async () => {
    const original = message({ from: { name: 'A <b>', address: 'a@example.com' }, html: '<p onclick="x()">Hello</p>' });
    const quote = await replyQuote(original, '1 December', en.quote);
    expect(quote).toContain('On 1 December, A &lt;b&gt; &lt;a@example.com&gt; wrote:');
    expect(quote).toContain('<p>Hello</p></blockquote>');
  });

  it('puts the head of a forwarded message above it', async () => {
    const quote = await forwardQuote(message({ text: 'Line 1\nLine <2>', cc: [HUONG] }), '1 December', en.quote);
    expect(quote).toContain('Subject: Offer');
    expect(quote).toContain('Cc: Phạm Thu Hương &lt;huong@example.com&gt;');
    expect(quote).toContain('<div>Line 1</div><div>Line &lt;2&gt;</div>');
  });

  it('can be taken off a saved draft again', async () => {
    const { html, quote } = await splitDraft(withQuote('<div>My answer</div>', '<b>Old text</b>'));
    expect(textOfHtml(html)).toBe('My answer');
    expect(quote).toBe('<b>Old text</b>');
    expect((await splitDraft('<div>New</div>')).quote).toBeNull();
  });
});

it('writes text as HTML without losing characters', () => {
  expect(escaped('<a href="x">&</a>')).toBe('&lt;a href=&quot;x&quot;&gt;&amp;&lt;/a&gt;');
  expect(htmlOfText('a\r\n\nb  c')).toBe('<div>a</div><div><br></div><div>b &nbsp;c</div>');
  expect(textOfHtml('<style>p{}</style><p>Tom &amp; Lan</p><p>Hi</p>')).toBe('Tom & Lan Hi');
});

it('leaves an empty line above a signature', () => {
  expect(withSignature('')).toBe('<div><br></div>');
  expect(withSignature('Lan')).toBe('<div><br></div><div><br></div><div class="eggmail-signature">Lan</div>');
});

describe('images in the text', () => {
  it('become attachments when they were pasted as data', () => {
    const { html, images } = takeDataImages(`<p><img src="${PIXEL}"><img src="cid:a"></p>`);
    expect(images).toHaveLength(1);
    const [image] = images;
    expect(image?.file.type).toBe('image/png');
    expect(usesImage(html, image?.contentId ?? '')).toBe(true);
    expect(html).not.toContain('data:');
  });

  it('are shown by address and written by content id', () => {
    const shown = withShownImages('<img src="cid:a@b" alt="x>y">', () => 'blob:1');
    expect(shown).toBe('<img src="blob:1" data-cid="a@b" alt="x>y">');
    expect(withContentIds(shown)).toBe('<img src="cid:a@b" alt="x>y">');
    expect(withDataAddresses(shown, new Map([['a@b', PIXEL]]))).toBe(`<img src="${PIXEL}" alt="x>y">`);
  });

  it('that cannot be found are left out', () => {
    expect(withShownImages('<p><img src="cid:gone"></p>', () => undefined)).toBe('<p></p>');
  });
});

describe('links', () => {
  it.each([
    ['https://a.example/x', 'https://a.example/x'],
    ['shop.example/tea?x=1', 'https://shop.example/tea?x=1'],
    ['lan@example.com', 'mailto:lan@example.com'],
    ['javascript:alert(1)', null],
    ['just words', null],
  ])('%s becomes %s', (typed, address) => {
    expect(linkAddress(typed)).toBe(address);
  });

  it.each(['javascript:alert(1)', ' data:text/html,x', 'VBScript:x', 'blob:x', 'java\nscript:alert(1)'])('never leaves the page for %s', (address) => {
    expect(() => leaveTo(address)).toThrow('not a page');
  });

  it('are found in plain text, without the punctuation around them', () => {
    const parts = partsOf('See https://a.example/x_(1), www.b.example. Or lan@example.com!');
    expect(parts.filter((part) => part.address).map((part) => part.text)).toEqual([
      'https://a.example/x_(1)',
      'www.b.example',
      'lan@example.com',
    ]);
    expect(parts.map((part) => part.text).join('')).toBe('See https://a.example/x_(1), www.b.example. Or lan@example.com!');
  });
});

it('tells quoted lines from others', () => {
  expect(blocksOf('Yes\n> Can you?\n> Please\nLan\n')).toEqual([
    { isQuote: false, text: 'Yes' },
    { isQuote: true, text: '> Can you?\n> Please' },
    { isQuote: false, text: 'Lan' },
  ]);
});

it('reads a mail link with everything it can carry', () => {
  const { fields, text } = readMailto('mailto:lan@example.com,minh@example.com?cc=a%40example.com&subject=Gi%C3%A1&body=Hi%0D%0Athere&cc=b@example.com');
  expect(fields.to?.map(({ address }) => address)).toEqual(['lan@example.com', 'minh@example.com']);
  expect(fields.cc?.map(({ address }) => address)).toEqual(['a@example.com', 'b@example.com']);
  expect(fields.subject).toBe('Giá');
  expect(text).toBe('Hi\r\nthere');
});
