import { Each, Show, classes, createRef, derived, effect, listenTo, onEnd, state, untracked } from 'eggmail-ui';
import type { Child, Live } from 'eggmail-ui';
import { surroundings } from '../../../web-shared/surroundings';
import type { Mailbox, Template } from '../api/types';
import { useFormats, useText } from '../i18n';
import { problemText } from '../lib/errors';
import { textOfHtml } from '../lib/htmlText';
import { MODIFIER_KEY } from '../lib/shortcuts';
import { observed } from '../lib/observable';
import { SIGNATURE_CLASS } from '../lib/sanitize';
import { settingsPath } from '../lib/places';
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
import { LaterMenu } from './LaterMenu';
import { Menu, MenuItem, MenuLine, MenuLink } from './Menu';
import { QuotePreview } from './QuotePreview';
import { canWrite } from './Rail';
import { RecipientField } from './RecipientField';
import { Uploads } from './Uploads';

const ENCODED_GROWTH = 1.37;

interface Sender {
  mailbox: Mailbox;
  address: string;
}

function keepAboveKeyboard(): void {
  const { visualViewport } = window;
  if (!visualViewport) return;
  const { style } = surroundings().frame;
  const follow = () => {
    style.setProperty('--viewport-height', `${Math.round(visualViewport.height)}px`);
    style.setProperty('--viewport-top', `${Math.round(visualViewport.offsetTop)}px`);
  };
  follow();
  listenTo(visualViewport, 'resize', follow);
  listenTo(visualViewport, 'scroll', follow);
  onEnd(() => {
    style.removeProperty('--viewport-height');
    style.removeProperty('--viewport-top');
  });
}

function titleOf({ approvalId, original }: OpenDraft, words: { [name in 'aiDraft' | 'forward' | 'reply' | 'newMessage']: string }) {
  if (approvalId !== null) return words.aiDraft;
  if (!original) return words.newMessage;
  return original.action === 'forward' ? words.forward : words.reply;
}

export default function Composer({ draft, size }: { draft: OpenDraft; size: Live<ComposerSize> }) {
  const { store, composing, toasts, dialogs, session } = useApp();
  const texts = useText();
  const { composer } = texts;
  const { bytes } = useFormats();
  keepAboveKeyboard();
  const html = state<string | null>(null);
  const showsCopies = state(draft.fields.cc.length + draft.fields.bcc.length > 0);
  const isDropping = state(false);
  const editor = state<EditorHandle | null>(null);
  const focusRequests: Record<FieldName, ReturnType<typeof state<number>>> = { to: state(0), cc: state(0), bcc: state(0) };
  const picker = createRef<HTMLInputElement>();
  const mailboxId = observed(draft, (state) => state.mailboxId);
  const fields = observed(draft, (state) => state.fields);
  const hasFailedToSave = observed(draft, ({ saveState }) => saveState === 'failed');
  const isOnline = observed(store, (state) => state.isOnline);
  const showsFailure = derived(() => hasFailedToSave() && isOnline());
  const limits = session.capabilities?.limits;
  const isApproval = draft.approvalId !== null;
  const title = titleOf(draft, composer);
  const isMinimized = derived(() => size() === 'minimized');
  const isFull = derived(() => size() === 'full');
  const { to } = draft.fields;

  let isShown = true;
  onEnd(() => {
    isShown = false;
  });
  void draft.shownHtml().then((shown) => isShown && html.set(shown));

  const requestFocus = (field: FieldName) => focusRequests[field].update((count) => count + 1);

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

  const isReady = async (): Promise<boolean> => {
    const written = draft.fields;
    const all = [...written.to, ...written.cc, ...written.bcc];
    if (!all.length) {
      toasts.show(composer.noRecipient);
      requestFocus('to');
      return false;
    }
    const wrong = (['to', 'cc', 'bcc'] as const).find((name) => written[name].some((recipient) => !recipient.isValid));
    if (wrong) {
      const recipient = written[wrong].find((each) => !each.isValid);
      toasts.show(composer.invalid(recipient?.address ?? ''));
      requestFocus(wrong);
      return false;
    }
    if (limits && all.length > limits.maxRecipients) {
      toasts.show(composer.tooManyRecipients(limits.maxRecipients));
      return false;
    }
    const words = `${written.subject} ${textOfHtml(ownText(editor()))}`;
    if (!written.subject.trim()) {
      const question = { title: composer.noSubjectTitle, text: composer.noSubjectText, action: composer.sendAnyway };
      if (!(await dialogs.confirm(question))) return false;
    }
    if (!draft.attached().length && !draft.original && composer.attachmentWords.test(words)) {
      const question = { title: composer.missingAttachment, text: composer.missingAttachmentText, action: composer.sendAnyway };
      return dialogs.confirm(question);
    }
    return true;
  };
  const send = async () => {
    if (await isReady()) composing.send();
  };
  const sendLater = async (at: Date) => {
    if (await isReady()) await composing.sendLater(at);
  };
  const insertTemplate = ({ subject, html: text }: Template) => {
    if (subject && !draft.fields.subject.trim()) draft.setFields({ subject });
    editor()?.squire.focus().insertHTML(text);
    draft.touch();
  };

  const changeSender = async ({ mailbox, address }: Sender) => {
    const isAnotherMailbox = mailbox.id !== draft.mailboxId;
    try {
      await draft.moveTo(mailbox.id, address);
      const ready = editor();
      if (isAnotherMailbox && ready) await replaceSignature(ready, mailbox.id, draft);
    } catch (error) {
      toasts.show(problemText(error, texts));
    }
  };

  const onKeyDown = (event: KeyboardEvent) => {
    if (event.defaultPrevented || event.isComposing) return;
    if (event.key === 'Enter' && (event.ctrlKey || event.metaKey)) {
      event.preventDefault();
      void send();
    } else if (event.key === 'Escape') {
      event.preventDefault();
      void composing.closeAndKeep();
    }
  };
  const inHead = (act: () => unknown) => (event: MouseEvent) => {
    event.stopPropagation();
    void act();
  };

  const recipientRow = (name: FieldName, label: string, isFocused = false) => (
    <div class="composer-row">
      <span class="composer-label">{label}</span>
      <RecipientField
        label={label}
        mailboxId={mailboxId}
        recipients={() => fields()[name]}
        isFocused={isFocused}
        focusRequest={focusRequests[name]}
        onChange={(recipients) => draft.setFields({ [name]: recipients })}
      />
      {name === 'to' && (
        <Show when={() => !showsCopies()}>
          {() => (
            <LinkButton
              class="composer-cc"
              onClick={() => {
                showsCopies.set(true);
                requestFocus('cc');
              }}
            >
              {composer.ccBcc}
            </LinkButton>
          )}
        </Show>
      )}
    </div>
  );
  const sendLabel = isApproval ? composer.approveAndSend : composer.send;
  const attachButton = (extra: string) => (
    <IconButton class={extra} icon="clip" label={composer.attach} onClick={() => picker.current?.click()} />
  );
  const laterMenu = (extra: string) =>
    !isApproval && (
      <LaterMenu
        label={texts.later.sendLater}
        align="end"
        trigger={(props) => <IconButton class={extra} icon="clock" label={texts.later.sendLater} {...props} />}
        onChoose={(at) => void sendLater(at)}
      />
    );
  const drawEditor = () => (
    <Editor
      html={html() ?? ''}
      label={composer.message}
      class="composer-editor"
      isFocused={draft.isAnswer && draft.fields.to.length > 0}
      onReady={(ready) => {
        draft.readHtml = () => ready.squire.getHTML();
        editor.set(ready);
      }}
      onLeave={() => draft.readHtml && draft.leaveEditor()}
      onChange={() => draft.touch()}
      addImage={addImage}
    />
  );
  const mergeQuote = async () => {
    const merged = await draft.mergeQuote();
    editor()?.squire.setHTML(merged);
  };

  return (
    <section
      class={classes('composer', () => `is-${size()}`, () => isDropping() && 'is-dropping')}
      role="dialog"
      aria-label={title}
      onKeyDown={onKeyDown}
      onDragOver={(event) => {
        if (!event.dataTransfer?.types.includes('Files')) return;
        event.preventDefault();
        isDropping.set(true);
      }}
      onDragLeave={(event) => {
        if (!event.currentTarget.contains(event.relatedTarget as Node | null)) isDropping.set(false);
      }}
      onDrop={(event) => {
        isDropping.set(false);
        if (!event.dataTransfer?.files.length) return;
        event.preventDefault();
        event.stopPropagation();
        addFiles(event.dataTransfer.files);
      }}
    >
      <header class="composer-head" onClick={() => isMinimized() && composing.resize('window')}>
        <IconButton class="only-phone" icon="close" label={composer.closeAndKeep} onClick={() => void composing.closeAndKeep()} />
        <div class="composer-title">
          <strong>{() => (isMinimized() && fields().subject) || title}</strong>
          <SaveNote draft={draft} />
        </div>
        {attachButton('only-phone')}
        {laterMenu('only-phone')}
        <Button class="only-phone" kind="primary" icon="send" onClick={() => void send()}>
          {sendLabel}
        </Button>
        <IconButton
          class="only-desktop"
          icon={() => (isMinimized() ? 'chevron-up' : 'minimize')}
          label={() => (isMinimized() ? composer.restore : composer.minimize)}
          onClick={inHead(() => composing.resize(isMinimized() ? 'window' : 'minimized'))}
        />
        <IconButton
          class="only-desktop"
          icon="expand"
          label={() => (isFull() ? composer.shrink : composer.expand)}
          onClick={inHead(() => composing.resize(isFull() ? 'window' : 'full'))}
        />
        <IconButton class="only-desktop" icon="close" label={composer.closeAndKeep} onClick={inHead(() => composing.closeAndKeep())} />
      </header>
      <div class="composer-content" hidden={isMinimized}>
        <Show when={showsFailure}>
          {() => (
            <Banner
              kind="bad"
              class="banner-flat"
              title={composer.saveFailed}
              actions={<LinkButton onClick={() => void draft.save()}>{texts.tryAgain}</LinkButton>}
            >
              {problemText(draft.saveError, texts)}
            </Banner>
          )}
        </Show>
        <SenderRow draft={draft} onChange={(sender) => void changeSender(sender)} />
        {recipientRow('to', composer.to, !draft.isAnswer || !to.length)}
        <Show when={showsCopies}>{() => [recipientRow('cc', composer.cc), recipientRow('bcc', composer.bcc)]}</Show>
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
              value={() => fields().subject}
              onInput={(event) => draft.setFields({ subject: event.currentTarget.value })}
            />
          </div>
        </div>
        <div class="composer-body" onClick={(event) => event.target === event.currentTarget && editor()?.squire.focus()}>
          <Show when={derived(() => html() !== null)}>{drawEditor}</Show>
          <QuotePreview draft={draft} onEdit={() => void mergeQuote()} />
        </div>
        <Uploads draft={draft} />
        <FormatBar editor={editor} onAddImage={(file) => editor()?.insertImage(file, file.name)} />
        <footer class="composer-foot only-desktop">
          <Button kind="primary" icon="send" onClick={() => void send()}>
            {sendLabel}
          </Button>
          {laterMenu('')}
          {attachButton('')}
          <MoreMenu draft={draft} onTemplate={insertTemplate} />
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
      {() => isDropping() && <div class="drop-note">{composer.dropFiles}</div>}
    </section>
  );
}

function MoreMenu({ draft, onTemplate }: { draft: OpenDraft; onTemplate: (template: Template) => void }) {
  const { templates } = useApp();
  const { composer } = useText();
  const mailboxId = observed(draft, (state) => state.mailboxId);
  const known = observed(templates, () => templates.of(mailboxId()));
  effect(() => {
    if (!untracked(() => templates.isLoaded(mailboxId()))) void templates.refresh(mailboxId());
  });
  return (
    <Menu label={composer.more} trigger={(props) => <IconButton icon="more" label={composer.more} {...props} />}>
      {(close) => (
        <>
          <Each of={known} by={(template) => template.id}>
            {(template) => (
              <MenuItem
                icon="file"
                label={template().name}
                onChoose={() => {
                  close();
                  onTemplate(template());
                }}
              />
            )}
          </Each>
          <MenuLink icon="settings" label={composer.manageTemplates} href={settingsPath('templates')} />
          <MenuLine />
          <MenuItem
            label={composer.askForReceipt}
            isChosen={observed(draft, (state) => state.asksForReceipt)}
            onChoose={() => {
              draft.askForReceipt(!draft.asksForReceipt);
              close();
            }}
          />
        </>
      )}
    </Menu>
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

function SaveNote({ draft }: { draft: OpenDraft }): Child {
  const { composer } = useText();
  const { clock } = useFormats();
  const saved = observed(draft, ({ saveState, savedAt }) => {
    if (saveState === 'saving') return 'saving';
    return saveState === 'saved' ? savedAt : null;
  });
  return () => {
    const at = saved();
    if (!at) return null;
    if (at === 'saving') return <span class="save-state">{composer.saving}</span>;
    return (
      <span class="save-state" role="status">
        <Icon name="check" size="sm" />
        {composer.savedAt(clock(at))}
      </span>
    );
  };
}

function SenderRow({ draft, onChange }: { draft: OpenDraft; onChange: (sender: Sender) => void }) {
  const { store } = useApp();
  const { composer } = useText();
  const isFixed = draft.isAnswer || draft.approvalId !== null;
  const mailboxId = observed(draft, (state) => state.mailboxId);
  const from = observed(draft, (state) => state.fields.from);
  const senders = observed(store, (): Sender[] =>
    store.mailboxes
      .filter((mailbox) => canWrite(mailbox) && (!isFixed || mailbox.id === mailboxId()))
      .flatMap((mailbox) => [mailbox.address, ...mailbox.aliases].map((address) => ({ mailbox, address }))),
  );
  const isChoice = derived(() => senders().length > 1);
  const isCurrent = ({ mailbox, address }: Sender) => mailbox.id === mailboxId() && address === from();
  const current = derived(() => senders().find(isCurrent));
  const nameOfSender = ({ mailbox, address }: Sender) => (mailbox.displayName ? `${mailbox.displayName} <${address}>` : address);
  const shownSender = () => {
    const sender = current();
    if (!sender) return <span class="truncate">{from()}</span>;
    return [<MailboxAvatar mailbox={sender.mailbox} size="xs" />, <span class="truncate">{nameOfSender(sender)}</span>];
  };
  return (
    <Show when={isChoice}>
      {() => (
        <div class="composer-row">
          <span class="composer-label">{composer.from}</span>
          <div class="composer-value">
            <Menu
              label={composer.from}
              trigger={(props) => (
                <button type="button" class="from-select" {...props}>
                  {shownSender}
                  <Icon name="chevron-down" size="sm" />
                </button>
              )}
            >
              {(close) => (
                <Each of={senders} by={(sender) => `${sender.mailbox.id}/${sender.address}`}>
                  {(sender) => (
                    <MenuItem
                      label={nameOfSender(sender())}
                      isChosen={() => isCurrent(sender())}
                      onChoose={() => {
                        close();
                        onChange(sender());
                      }}
                    />
                  )}
                </Each>
              )}
            </Menu>
          </div>
        </div>
      )}
    </Show>
  );
}
