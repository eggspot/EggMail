import { useEffect, useMemo, useState } from 'preact/hooks';
import { download, mail } from '../api/mail';
import type { Attachment, Mailbox, Message } from '../api/types';
import { useText } from '../i18n';
import { imageType } from '../lib/inlineImages';
import { useVersion } from '../lib/observable';
import { domainOf, nameOf } from '../lib/people';
import { cleanMail } from '../lib/sanitize';
import type { CleanMail } from '../lib/sanitize';
import { useApp } from '../state/app';
import { Attachments } from './Attachments';
import { Banner, ProblemBanner } from './Banner';
import { LinkButton } from './Button';
import { MessageFrame } from './MessageFrame';
import { LoadingLines } from './Placeholder';
import { PlainText } from './PlainText';

interface Cleaned {
  source: string;
  isWithRemote: boolean;
  mail: CleanMail | null;
  error: unknown;
}

function useCleanMail(html: string | null, isWithRemote: boolean): Cleaned | null {
  const { reader } = useText();
  const [cleaned, setCleaned] = useState<Cleaned | null>(null);
  useEffect(() => {
    if (html === null) return;
    let isStopped = false;
    const finish = (result: Pick<Cleaned, 'mail' | 'error'>) => {
      if (!isStopped) setCleaned({ source: html, isWithRemote, ...result });
    };
    cleanMail(html, { allowRemoteImages: isWithRemote, blockedLabel: reader.imageBlocked }).then(
      (clean) => finish({ mail: clean, error: undefined }),
      (error: unknown) => finish({ mail: null, error }),
    );
    return () => {
      isStopped = true;
    };
  }, [html, isWithRemote, reader]);
  return cleaned && cleaned.source === html ? cleaned : null;
}

function shownInline(message: Message, clean: CleanMail | null): Attachment[] {
  const used = new Set(clean?.inlineImages);
  return message.attachments.filter((file) => file.contentId && used.has(file.contentId) && shownType(file) !== null);
}

function shownType({ contentType, fileName }: Attachment): string | null {
  return imageType(contentType) ?? imageTypeOfName(fileName);
}

function imageTypeOfName(name: string | null): string | null {
  const ending = name?.toLowerCase().match(/\.(png|gif|jpe?g|webp)$/)?.[1];
  return ending ? imageType(`image/${ending}`) : null;
}

function useInlineImages(mailboxId: string, messageId: string, attachments: Attachment[]): Map<string, string> {
  const [addresses, setAddresses] = useState<Map<string, string>>(new Map());
  const sections = attachments.map((attachment) => attachment.section).join();
  useEffect(() => {
    const stop = new AbortController();
    const made: string[] = [];
    for (const attachment of attachments) {
      const { section, contentId } = attachment;
      const type = shownType(attachment);
      if (!contentId || !type) continue;
      download(mail.attachmentAddress(mailboxId, messageId, section), stop.signal).then(
        (bytes) => {
          if (stop.signal.aborted) return;
          const address = URL.createObjectURL(new Blob([bytes], { type }));
          made.push(address);
          setAddresses((known) => new Map(known).set(contentId, address));
        },
        () => undefined,
      );
    }
    return () => {
      stop.abort();
      made.forEach((address) => URL.revokeObjectURL(address));
      setAddresses(new Map());
    };
  }, [mailboxId, messageId, sections]);
  return addresses;
}

type Origin = 'received' | 'own' | 'ai';

interface MessageBodyProps {
  mailbox: Mailbox;
  message: Message;
  origin: Origin;
  onCompose: (link: string) => void;
}

export function MessageBody({ mailbox, message, origin, onCompose }: MessageBodyProps) {
  const { preferences } = useApp();
  const texts = useText();
  const { reader } = texts;
  useVersion(preferences);
  const [showsImages, setShowsImages] = useState(false);
  const domain = message.from ? domainOf(message.from.address) : '';
  const isKnownSender = origin === 'received' && domain !== '' && message.verdict?.dmarc !== 'fail';
  const showsUnasked: Record<Origin, boolean> = {
    received: message.verdict?.dmarc !== 'fail' && preferences.showsImagesOf(domain),
    own: preferences.images === 'always',
    ai: false,
  };
  const isWithRemote = showsImages || showsUnasked[origin];
  const cleaned = useCleanMail(message.html, isWithRemote);
  const clean = cleaned?.mail ?? null;
  const inline = useMemo(() => shownInline(message, clean), [message, clean]);
  const images = useInlineImages(mailbox.id, message.id, inline);
  const listed = message.attachments.filter((attachment) => !inline.includes(attachment));

  return (
    <>
      {clean && clean.blockedImages > 0 && !cleaned?.isWithRemote && (
        <Banner
          kind="info"
          icon="image-off"
          class="msg-notice"
          actions={
            <>
              <LinkButton onClick={() => setShowsImages(true)}>{reader.showImages}</LinkButton>
              {isKnownSender && <LinkButton onClick={() => preferences.trust(domain)}>{reader.alwaysShowFrom(domain)}</LinkButton>}
            </>
          }
        >
          {reader.imagesBlocked}
        </Banner>
      )}
      <div class="mail-body">
        {message.html !== null && clean && cleaned && (
          <MessageFrame
            html={clean.html}
            title={reader.frameTitle(message.from ? nameOf(message.from) : texts.list.unknownSender)}
            hasOwnColors={clean.hasOwnColors}
            showsRemoteImages={cleaned.isWithRemote}
            imageAddresses={images}
            onCompose={onCompose}
          />
        )}
        {message.html !== null && !cleaned && <LoadingLines />}
        {(message.html === null || cleaned?.error !== undefined) && message.text && (
          <PlainText text={message.text} onCompose={onCompose} />
        )}
        {cleaned?.error !== undefined && !message.text && <ProblemBanner error={cleaned?.error} />}
        {message.html === null && !message.text && <p class="muted">{reader.noContent}</p>}
      </div>
      {message.isTruncated && (
        <Banner
          kind="info"
          class="msg-notice"
          actions={
            <a href={mail.rawAddress(mailbox.id, message.id)} download="">
              {reader.downloadAll}
            </a>
          }
        >
          {reader.truncated}
        </Banner>
      )}
      <Attachments mailboxId={mailbox.id} messageId={message.id} attachments={listed} />
    </>
  );
}
