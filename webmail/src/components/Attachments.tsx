import { surroundings } from '../../../web-shared/surroundings';
import { mail, saveFile } from '../api/mail';
import type { Attachment } from '../api/types';
import { useFormats, useText } from '../i18n';
import { Button } from './Button';
import { Icon } from './Icon';

const BETWEEN_DOWNLOADS_MS = 400;
const KINDS: [RegExp, string][] = [
  [/^(?:pdf)$/, 'pdf'],
  [/^(?:xlsx?|csv|ods|numbers)$/, 'sheet'],
  [/^(?:jpe?g|png|gif|webp|heic|svg|bmp|tiff?)$/, 'image'],
];

export function fileKind(name: string): { label: string; kind: string } {
  const ending = /\.([\p{L}\p{N}]{1,5})$/u.exec(name)?.[1]?.toLowerCase() ?? '';
  const kind = KINDS.find(([pattern]) => pattern.test(ending))?.[1];
  return { label: ending.toUpperCase(), kind: kind ? ` file-kind-${kind}` : '' };
}

export function FileKind({ name }: { name: string }) {
  const { label, kind } = fileKind(name);
  return <span class={`file-kind${kind}`}>{label || <Icon name="file" />}</span>;
}

function startDownload(address: string): void {
  if (surroundings().isEmbedded) return void saveFile(address).catch(() => undefined);
  const link = document.createElement('a');
  link.href = address;
  link.download = '';
  document.body.append(link);
  link.click();
  link.remove();
}

interface AttachmentsProps {
  mailboxId: string;
  messageId: string;
  attachments: Attachment[];
}

export function Attachments({ mailboxId, messageId, attachments }: AttachmentsProps) {
  const { reader } = useText();
  const { bytes } = useFormats();
  if (!attachments.length) return null;
  const size = attachments.reduce((sum, attachment) => sum + attachment.size, 0);
  const addressOf = (attachment: Attachment) => mail.attachmentAddress(mailboxId, messageId, attachment.section);
  const downloadAll = () =>
    attachments.forEach((attachment, index) => setTimeout(() => startDownload(addressOf(attachment)), index * BETWEEN_DOWNLOADS_MS));
  return (
    <div class="attachments">
      <div class="attachments-head">
        <Icon name="clip" size="sm" />
        <span class="grow">{reader.attachments(attachments.length, bytes(size))}</span>
        {attachments.length > 1 && (
          <Button kind="ghost" size="sm" icon="download" onClick={downloadAll}>
            {reader.allAttachments}
          </Button>
        )}
      </div>
      <div class="attachment-grid">
        {attachments.map((attachment) => {
          const name = attachment.fileName || attachment.contentType;
          return (
            <a
              class="attachment"
              href={addressOf(attachment)}
              download=""
              aria-label={reader.downloadFile(name)}
              title={name}
            >
              <FileKind name={name} />
              <span class="attachment-text">
                <span class="attachment-name">{name}</span>
                <span class="attachment-size">{bytes(attachment.size)}</span>
              </span>
              <span class="icon-btn" aria-hidden="true">
                <Icon name="download" />
              </span>
            </a>
          );
        })}
      </div>
    </div>
  );
}
