import type { JSX } from 'preact';
import { useEffect, useRef, useState } from 'preact/hooks';
import type { Mailbox } from '../api/types';
import { useFormats, useText } from '../i18n';
import { problemText } from '../lib/errors';
import { textOfHtml } from '../lib/htmlText';
import { MODIFIER_KEY } from '../lib/shortcuts';
import { useObserved, useVersion } from '../lib/observable';
import { SIGNATURE_CLASS } from '../lib/sanitize';
import { useApp } from '../state/app';
import type { ComposerSize } from '../state/composing';
import { signatureOf } from '../state/drafting';
import type { OpenDraft, RecipientField as FieldName } from '../state/openDraft';
import { MailboxAvatar } from './Avatar';
import { Banner } from './Banner';
import { Button, IconButton, LinkButton } from './Button';
import { Editor } from './Editor';
import type { EditorHandle } from './Editor';
import { FormatBar } from './FormatBar';
import { Icon } from './Icon';
import { Menu, MenuItem } from './Menu';
import { QuotePreview } from './QuotePreview';
import { canWrite } from './Rail';
import { RecipientField } from './RecipientField';
import { Uploads } from './Uploads';

const ENCODED_GROWTH = 1.37;

export function ComposerHost() {
  const { composing } = useApp();
  const draft = useObserved(composing, (state) => state.draft);
  const size = useObserved(composing, (state) => state.size);
  if (!draft) return null;
  return (
    <>
      {size === 'full' && <div class="composer-scrim only-desktop" onClick={() => composing.resize('window')} />}
      <Composer key={draft.key} draft={draft} size={size} />
    </>
  );
}

interface Sender {
  mailbox: Mailbox;
  address: string;
}

function useKeyboardSpace(): void {
  useEffect(() => {
    const { visualViewport } = window;
    if (!visualViewport) return;
    const { style } = document.documentElement;
    const follow = () => {
      style.setProperty('--viewport-height', `${Math.round(visualViewport.height)}px`);
      style.setProperty('--viewport-top', `${Math.round(visualViewport.offsetTop)}px`);
    };
    follow();
    visualViewport.addEventListener('resize', follow);
    visualViewport.addEventListener('scroll', follow);
    return () => {
      visualViewport.removeEventListener('resize', follow);
      visualViewport.removeEventListener('scroll', follow);
      style.removeProperty('--viewport-height');
      style.removeProperty('--viewport-top');
    };
  }, []);
}

function Composer({ draft, size }: { draft: OpenDraft; size: ComposerSize }) {
  const { store, composing, toasts, dialogs, session } = useApp();
  const texts = useText();
  const { composer } = texts;
  const { bytes } = useFormats();
  useVersion(draft);
  useKeyboardSpace();
  const [html, setHtml] = useState<string | null>(null);
  const [showsCopies, setShowsCopies] = useState(draft.fields.cc.length + draft.fields.bcc.length > 0);
  const [isDropping, setIsDropping] = useState(false);
  const [focusRequests, setFocusRequests] = useState<Record<FieldName, number>>({ to: 0, cc: 0, bcc: 0 });
  const [editor, setEditor] = useState<EditorHandle | null>(null);
  const picker = useRef<HTMLInputElement>(null);
  const { fields } = draft;
  const limits = session.capabilities?.limits;
  const isApproval = draft.approvalId !== null;
  const title = isApproval ? composer.aiDraft : draft.original ? (draft.original.action === 'forward' ? composer.forward : composer.reply) : composer.newMessage;
  const isMinimized = size === 'minimized';

  useEffect(() => {
    let isStopped = false;
    void draft.shownHtml().then((shown) => !isStopped && setHtml(shown));
    return () => {
      isStopped = true;
    };
  }, [draft]);

  const requestFocus = (field: FieldName) => setFocusRequests((all) => ({ ...all, [field]: all[field] + 1 }));

  const addFiles = (files: Iterable<File>) => {
    for (const file of files) {
      const all = draft.files.reduce((sum, each) => sum + each.size, file.size);
      if (limits && all * ENCODED_GROWTH > limits.maxMessageBytes) {
        toasts.show(composer.tooLarge(file.name, bytes(limits.maxMessageBytes / ENCODED_GROWTH)));
      } else {
        draft.addFile(file);
      }
    }
  };
  const addImage = (file: Blob, name: string) => {
    const { address, contentId } = draft.addInlineImage(file, name);
    return { address, contentId };
  };

  const send = async () => {
    const { fields } = draft;
    const all = [...fields.to, ...fields.cc, ...fields.bcc];
    if (!all.length) {
      toasts.show(composer.noRecipient);
      return requestFocus('to');
    }
    const wrong = (['to', 'cc', 'bcc'] as const).find((name) => fields[name].some((recipient) => !recipient.isValid));
    if (wrong) {
      const recipient = fields[wrong].find((each) => !each.isValid);
      toasts.show(composer.invalid(recipient?.address ?? ''));
      return requestFocus(wrong);
    }
    if (limits && all.length > limits.maxRecipients) return void toasts.show(composer.tooManyRecipients(limits.maxRecipients));
    const words = `${fields.subject} ${textOfHtml(ownText(editor))}`;
    if (!fields.subject.trim()) {
      const question = { title: composer.noSubjectTitle, text: composer.noSubjectText, action: composer.sendAnyway };
      if (!(await dialogs.confirm(question))) return;
    }
    if (!draft.attached().length && !draft.original && composer.attachmentWords.test(words)) {
      const question = { title: composer.missingAttachment, text: composer.missingAttachmentText, action: composer.sendAnyway };
      if (!(await dialogs.confirm(question))) return;
    }
    composing.send();
  };

  const changeSender = async ({ mailbox, address }: Sender) => {
    const isAnotherMailbox = mailbox.id !== draft.mailboxId;
    try {
      await draft.moveTo(mailbox.id, address);
      if (isAnotherMailbox && editor) await replaceSignature(editor, mailbox.id, draft);
    } catch (error) {
      toasts.show(problemText(error, texts));
    }
  };

  const onKeyDown = (event: JSX.TargetedKeyboardEvent<HTMLElement>) => {
    if (event.defaultPrevented || event.isComposing) return;
    if (event.key === 'Enter' && (event.ctrlKey || event.metaKey)) {
      event.preventDefault();
      void send();
    } else if (event.key === 'Escape') {
      event.preventDefault();
      void composing.closeAndKeep();
    }
  };

  const recipientRow = (name: FieldName, label: string, autoFocus = false) => (
    <div class="composer-row">
      <span class="composer-label">{label}</span>
      <RecipientField
        label={label}
        mailboxId={draft.mailboxId}
        recipients={fields[name]}
        autoFocus={autoFocus}
        focusRequest={focusRequests[name]}
        onChange={(recipients) => draft.setFields({ [name]: recipients })}
      />
      {name === 'to' && !showsCopies && (
        <LinkButton
          class="composer-cc"
          onClick={() => {
            setShowsCopies(true);
            requestFocus('cc');
          }}
        >
          {composer.ccBcc}
        </LinkButton>
      )}
    </div>
  );
  const sendLabel = isApproval ? composer.approveAndSend : composer.send;
  const attachButton = (extra: string) => (
    <IconButton class={extra} icon="clip" label={composer.attach} onClick={() => picker.current?.click()} />
  );

  return (
    <section
      class={`composer is-${size}${isDropping ? ' is-dropping' : ''}`}
      role="dialog"
      aria-label={title}
      onKeyDown={onKeyDown}
      onDragOver={(event) => {
        if (!event.dataTransfer?.types.includes('Files')) return;
        event.preventDefault();
        setIsDropping(true);
      }}
      onDragLeave={(event) => {
        if (!event.currentTarget.contains(event.relatedTarget as Node | null)) setIsDropping(false);
      }}
      onDrop={(event) => {
        setIsDropping(false);
        if (!event.dataTransfer?.files.length) return;
        event.preventDefault();
        event.stopPropagation();
        addFiles(event.dataTransfer.files);
      }}
    >
      <header class="composer-head" onClick={() => isMinimized && composing.resize('window')}>
        <IconButton class="only-phone" icon="close" label={composer.closeAndKeep} onClick={() => void composing.closeAndKeep()} />
        <div class="composer-title">
          <strong>{isMinimized && fields.subject ? fields.subject : title}</strong>
          <SaveNote draft={draft} />
        </div>
        {attachButton('only-phone')}
        <Button class="only-phone" kind="primary" icon="send" onClick={() => void send()}>
          {sendLabel}
        </Button>
        <IconButton
          class="only-desktop"
          icon={isMinimized ? 'chevron-up' : 'minimize'}
          label={isMinimized ? composer.restore : composer.minimize}
          onClick={(event) => {
            event.stopPropagation();
            composing.resize(isMinimized ? 'window' : 'minimized');
          }}
        />
        <IconButton
          class="only-desktop"
          icon="expand"
          label={size === 'full' ? composer.shrink : composer.expand}
          onClick={(event) => {
            event.stopPropagation();
            composing.resize(size === 'full' ? 'window' : 'full');
          }}
        />
        <IconButton
          class="only-desktop"
          icon="close"
          label={composer.closeAndKeep}
          onClick={(event) => {
            event.stopPropagation();
            void composing.closeAndKeep();
          }}
        />
      </header>
      <div class="composer-content" hidden={isMinimized}>
        {draft.saveState === 'failed' && store.isOnline && (
          <Banner
            kind="bad"
            class="banner-flat"
            title={composer.saveFailed}
            actions={<LinkButton onClick={() => void draft.save()}>{texts.tryAgain}</LinkButton>}
          >
            {problemText(draft.saveError, texts)}
          </Banner>
        )}
        <SenderRow draft={draft} onChange={(sender) => void changeSender(sender)} />
        {recipientRow('to', composer.to, !draft.isAnswer || !fields.to.length)}
        {showsCopies && recipientRow('cc', composer.cc)}
        {showsCopies && recipientRow('bcc', composer.bcc)}
        <div class="composer-row">
          <label class="composer-label" for={`${draft.key}-subject`}>
            {composer.subject}
          </label>
          <div class="composer-value">
            <input
              id={`${draft.key}-subject`}
              class="composer-input composer-subject"
              type="text"
              maxLength={998}
              value={fields.subject}
              onInput={(event) => draft.setFields({ subject: event.currentTarget.value })}
            />
          </div>
        </div>
        <div class="composer-body" onClick={(event) => event.target === event.currentTarget && editor?.squire.focus()}>
          {html !== null && (
            <Editor
              html={html}
              label={composer.message}
              class="composer-editor"
              autoFocus={draft.isAnswer && fields.to.length > 0}
              onReady={(ready) => {
                draft.readHtml = () => ready.squire.getHTML();
                setEditor(ready);
              }}
              onLeave={() => draft.readHtml && draft.leaveEditor()}
              onChange={() => draft.touch()}
              addImage={addImage}
            />
          )}
          <QuotePreview
            draft={draft}
            onEdit={() => void draft.mergeQuote().then((merged) => editor?.squire.setHTML(merged))}
          />
        </div>
        <Uploads draft={draft} />
        <FormatBar editor={editor} onAddImage={(file) => editor?.insertImage(file, file.name)} />
        <footer class="composer-foot only-desktop">
          <Button kind="primary" icon="send" onClick={() => void send()}>
            {sendLabel}
          </Button>
          {attachButton('')}
          <span class="hint">
            <kbd>{MODIFIER_KEY}</kbd> <kbd>Enter</kbd>
          </span>
          <IconButton icon="trash" label={composer.discard} onClick={() => void composing.discard()} />
        </footer>
      </div>
      <input
        ref={picker}
        type="file"
        multiple
        hidden
        onChange={(event) => {
          addFiles(event.currentTarget.files ?? []);
          event.currentTarget.value = '';
        }}
      />
      {isDropping && <div class="drop-note">{composer.dropFiles}</div>}
    </section>
  );
}

function ownText(editor: EditorHandle | null): string {
  if (!editor) return '';
  const copy = editor.root.cloneNode(true) as HTMLElement;
  copy.querySelector(`.${SIGNATURE_CLASS}`)?.remove();
  return copy.innerHTML;
}

async function replaceSignature(editor: EditorHandle, mailboxId: string, draft: OpenDraft): Promise<void> {
  const signature = await signatureOf(mailboxId);
  const html = signature.onNewMail ? signature.html : '';
  editor.squire.modifyDocument(() => {
    const known = editor.root.querySelector(`.${SIGNATURE_CLASS}`);
    const place = known ?? editor.root.appendChild(document.createElement('div'));
    place.className = SIGNATURE_CLASS;
    place.replaceChildren(editor.fragmentOf(html));
    if (!html) place.remove();
  });
  draft.touch();
}

function SaveNote({ draft }: { draft: OpenDraft }) {
  const { composer } = useText();
  const { clock } = useFormats();
  const { saveState, savedAt } = draft;
  if (saveState === 'saving') return <span class="save-state">{composer.saving}</span>;
  if (saveState !== 'saved' || !savedAt) return null;
  return (
    <span class="save-state" role="status">
      <Icon name="check" size="sm" />
      {composer.savedAt(clock(savedAt))}
    </span>
  );
}

function SenderRow({ draft, onChange }: { draft: OpenDraft; onChange: (sender: Sender) => void }) {
  const { store } = useApp();
  const { composer } = useText();
  useVersion(store);
  const isFixed = draft.isAnswer || draft.approvalId !== null;
  const mailboxes = store.mailboxes.filter((mailbox) => canWrite(mailbox) && (!isFixed || mailbox.id === draft.mailboxId));
  const senders = mailboxes.flatMap((mailbox) => [mailbox.address, ...mailbox.aliases].map((address) => ({ mailbox, address })));
  const current = senders.find(({ mailbox, address }) => mailbox.id === draft.mailboxId && address === draft.fields.from);
  if (senders.length < 2) return null;
  const nameOfSender = ({ mailbox, address }: Sender) => (mailbox.displayName ? `${mailbox.displayName} <${address}>` : address);
  return (
    <div class="composer-row">
      <span class="composer-label">{composer.from}</span>
      <div class="composer-value">
        <Menu
          label={composer.from}
          trigger={({ buttonRef, ...rest }) => (
            <button type="button" class="from-select" ref={buttonRef} {...rest}>
              {current && <MailboxAvatar mailbox={current.mailbox} size="xs" />}
              <span class="truncate">{current ? nameOfSender(current) : draft.fields.from}</span>
              <Icon name="chevron-down" size="sm" />
            </button>
          )}
        >
          {(close) =>
            senders.map((sender) => (
              <MenuItem
                key={sender.address}
                label={nameOfSender(sender)}
                isChosen={sender === current}
                onChoose={() => {
                  close();
                  onChange(sender);
                }}
              />
            ))
          }
        </Menu>
      </div>
    </div>
  );
}
