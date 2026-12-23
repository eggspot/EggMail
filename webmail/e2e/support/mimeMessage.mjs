import { randomUUID } from 'node:crypto';

const CRLF = '\r\n';
const encoded = (text) => (/^[\x20-\x7e]*$/.test(text) ? text : `=?utf-8?B?${Buffer.from(text).toString('base64')}?=`);
const base64Lines = (bytes) => Buffer.from(bytes).toString('base64').replace(/.{76}/g, `$&${CRLF}`);

function part(contentType, bytes, headers = []) {
  return [`Content-Type: ${contentType}`, 'Content-Transfer-Encoding: base64', ...headers, '', base64Lines(bytes)].join(CRLF);
}

function multipart(kind, parts) {
  const boundary = `part-${randomUUID()}`;
  const body = parts.map((each) => `--${boundary}${CRLF}${each}${CRLF}`).join('');
  return `Content-Type: multipart/${kind}; boundary="${boundary}"${CRLF}${CRLF}${body}--${boundary}--${CRLF}`;
}

export function mimeMessage({ from, to, subject, text = 'Hello', html, files = [], headers = [] }) {
  const written = part('text/plain; charset=utf-8', text);
  const content = html ? multipart('alternative', [written, part('text/html; charset=utf-8', html)]) : written;
  const attached = files.map(({ name, contentType, bytes }) =>
    part(contentType, bytes, [`Content-Disposition: attachment; filename="${name}"`]),
  );
  return [
    `From: ${from}`,
    `To: ${to}`,
    `Subject: ${encoded(subject)}`,
    `Date: ${new Date().toUTCString().replace('GMT', '+0000')}`,
    `Message-ID: <${randomUUID()}@sender.test>`,
    'MIME-Version: 1.0',
    ...headers,
    attached.length ? multipart('mixed', [content, ...attached]) : content,
  ].join(CRLF);
}
