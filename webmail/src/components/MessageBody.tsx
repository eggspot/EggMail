import { derived, effect, onEnd, state, untracked } from 'eggmail-ui';
import type { Child, Live } from 'eggmail-ui';
import { download, mail } from '../api/mail';
import type { Attachment, Message } from '../api/types';
import { useText } from '../i18n';
import { imageType } from '../lib/inlineImages';
import { observed } from '../lib/observable';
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

function cleanedOf(html: Live<string | null>, isWithRemote: Live<boolean>): Live<Cleaned | null> {
  const { reader } = useText();
  const cleaned = state<Cleaned | null>(null);
  effect(() => {
    const [source, allowRemoteImages] = [html(), isWithRemote()];
    if (source === null) return;
    let isStopped = false;
    onEnd(() => {
      isStopped = true;
    });
    const finish = (result: Pick<Cleaned, 'mail' | 'error'>) => {
      if (!isStopped) cleaned.set({ source, isWithRemote: allowRemoteImages, ...result });
    };
    cleanMail(source, { allowRemoteImages, blockedLabel: reader.imageBlocked }).then(
      (clean) => finish({ mail: clean, error: undefined }),
      (error: unknown) => finish({ mail: null, error }),
    );
  });
  return derived(() => (cleaned()?.source === html() ? cleaned() : null));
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

type Addresses = ReadonlyMap<string, string>;

const NO_ADDRESSES: Addresses = new Map();

function inlineImagesOf(mailboxId: Live<string>, message: Live<Message>, attachments: Live<Attachment[]>): Live<Addresses> {
  const addresses = state(NO_ADDRESSES);
  const sections = derived(() => [mailboxId(), message().id, ...attachments().map((attachment) => attachment.section)].join());
  effect(() => {
    sections();
    const stop = new AbortController();
    const made: string[] = [];
    const load = async (attachment: Attachment, contentId: string, type: string) => {
      const address = mail.attachmentAddress(mailboxId(), message().id, attachment.section);
      const bytes = await download(address, stop.signal);
      if (stop.signal.aborted) return;
      const shownAt = URL.createObjectURL(new Blob([bytes], { type }));
      made.push(shownAt);
      addresses.update((known) => new Map(known).set(contentId, shownAt));
    };
    untracked(() => {
      for (const attachment of attachments()) {
        const type = shownType(attachment);
        if (attachment.contentId && type) load(attachment, attachment.contentId, type).catch(() => undefined);
      }
    });
    onEnd(() => {
      stop.abort();
      made.forEach((address) => URL.revokeObjectURL(address));
      addresses.set(NO_ADDRESSES);
    });
  });
  return addresses;
}

type Origin = 'received' | 'own' | 'ai';

interface MessageBodyProps {
  mailboxId: Live<string>;
  message: Live<Message>;
  origin: Origin;
  onCompose: (link: string) => void;
}

export function MessageBody({ mailboxId, message, origin, onCompose }: MessageBodyProps) {
  const { preferences } = useApp();
  const texts = useText();
  const { reader } = texts;
  const showsImages = state(false);
  const domain = derived(() => {
    const { from } = message();
    return from ? domainOf(from.address) : '';
  });
  const isKnownSender = () => origin === 'received' && domain() !== '' && message().verdict?.dmarc !== 'fail';
  const showsUnasked = observed(preferences, () => {
    if (origin === 'received') return message().verdict?.dmarc !== 'fail' && preferences.showsImagesOf(domain());
    return origin === 'own' && preferences.images === 'always';
  });
  const isWithRemote = derived(() => showsImages() || showsUnasked());
  const html = derived(() => message().html);
  const cleaned = cleanedOf(html, isWithRemote);
  const clean = derived(() => cleaned()?.mail ?? null);
  const inline = derived(() => shownInline(message(), clean()));
  const images = inlineImagesOf(mailboxId, message, inline);
  const listed = derived(() => message().attachments.filter((attachment) => !inline().includes(attachment)));
  const problem = derived(() => cleaned()?.error);
  const hidesImages = derived(() => (clean()?.blockedImages ?? 0) > 0 && !cleaned()?.isWithRemote);
  const frameKind = derived(() => (clean() ? (cleaned()?.isWithRemote ? 'with-remote' : 'without-remote') : null));

  const blockedNote = () => (
    <Banner
      kind="info"
      icon="image-off"
      class="msg-notice"
      actions={
        <>
          <LinkButton onClick={() => showsImages.set(true)}>{reader.showImages}</LinkButton>
          {() =>
            isKnownSender() && (
              <LinkButton onClick={() => preferences.trust(domain())}>{reader.alwaysShowFrom(domain())}</LinkButton>
            )
          }
        </>
      }
    >
      {reader.imagesBlocked}
    </Banner>
  );

  const plainBody = (): Child => {
    const { text } = message();
    if (html() !== null && !cleaned()) return <LoadingLines />;
    if (html() !== null && problem() === undefined) return null;
    if (text) return <PlainText text={text} onCompose={onCompose} />;
    return problem() === undefined ? <p class="muted">{reader.noContent}</p> : <ProblemBanner error={problem} />;
  };

  return (
    <>
      {() => hidesImages() && untracked(blockedNote)}
      <div class="mail-body">
        {() => {
          const kind = frameKind();
          if (!kind) return null;
          const { from } = untracked(message);
          return (
            <MessageFrame
              html={() => clean()?.html ?? ''}
              title={reader.frameTitle(from ? nameOf(from) : texts.list.unknownSender)}
              hasOwnColors={() => clean()?.hasOwnColors ?? false}
              showsRemoteImages={kind === 'with-remote'}
              imageAddresses={images}
              onCompose={onCompose}
            />
          );
        }}
        {plainBody}
      </div>
      {() =>
        message().isTruncated && (
          <Banner
            kind="info"
            class="msg-notice"
            actions={
              <a href={mail.rawAddress(mailboxId(), message().id)} download="">
                {reader.downloadAll}
              </a>
            }
          >
            {reader.truncated}
          </Banner>
        )
      }
      {() => <Attachments mailboxId={mailboxId()} messageId={message().id} attachments={listed()} />}
    </>
  );
}
