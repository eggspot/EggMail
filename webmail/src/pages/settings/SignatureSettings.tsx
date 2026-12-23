import { useEffect, useRef, useState } from 'preact/hooks';
import { mail } from '../../api/mail';
import type { Mailbox, Signature } from '../../api/types';
import { Banner, ProblemBanner } from '../../components/Banner';
import { Button } from '../../components/Button';
import { Card } from '../../components/Card';
import { Editor } from '../../components/Editor';
import type { EditorHandle } from '../../components/Editor';
import { FormatBar } from '../../components/FormatBar';
import { Icon } from '../../components/Icon';
import { MailboxSelect } from '../../components/MailboxSelect';
import { LoadingLines } from '../../components/Placeholder';
import { useText } from '../../i18n';
import { useAction, useLoaded } from '../../lib/hooks';
import { textOfHtml } from '../../lib/htmlText';
import { newContentId, withDataAddresses } from '../../lib/inlineImages';
import { useVersion } from '../../lib/observable';
import { signatureImage } from '../../lib/signatureImages';
import { useApp } from '../../state/app';
import { rememberSignature } from '../../state/drafting';
import { SettingSwitch } from './GeneralSettings';
import { PageHead } from './Settings';
import type { SettingsProps } from './Settings';

const LONGEST_SIGNATURE = 50_000;

export function SignatureSettings({ mailbox, onChooseMailbox }: SettingsProps) {
  const { store } = useApp();
  const { settings, signature } = useText();
  useVersion(store);
  return (
    <>
      <PageHead title={settings.tabs.signature}>{signature.intro}</PageHead>
      <Card
        title={signature.for}
        text={store.mailboxes.length < 2 ? mailbox.address : undefined}
        end={
          <MailboxSelect label={settings.mailbox} mailboxes={store.mailboxes} value={mailbox.id} onChoose={onChooseMailbox} />
        }
      >
        <SignatureOf key={mailbox.id} mailbox={mailbox} />
      </Card>
    </>
  );
}

function SignatureOf({ mailbox }: { mailbox: Mailbox }) {
  const { data, error, reload } = useLoaded(() => mail.signature(mailbox.id), [mailbox.id]);
  if (data) return <SignatureForm mailbox={mailbox} saved={data} />;
  return <div class="card-body">{error ? <ProblemBanner error={error} onRetry={reload} /> : <LoadingLines />}</div>;
}

class SignatureImages {
  private readonly encoded = new Map<string, Promise<string>>();
  private readonly shown: string[] = [];

  add(file: Blob): { address: string; contentId: string } {
    const contentId = newContentId();
    const address = URL.createObjectURL(file);
    this.shown.push(address);
    this.encoded.set(contentId, signatureImage(file).catch(() => ''));
    return { address, contentId };
  }

  async written(html: string): Promise<string> {
    const addresses = new Map<string, string>();
    for (const [contentId, encoding] of this.encoded) addresses.set(contentId, await encoding);
    return withDataAddresses(html, addresses);
  }

  forget(): void {
    this.shown.forEach((address) => URL.revokeObjectURL(address));
  }
}

function isBlank(html: string): boolean {
  return !textOfHtml(html) && !/<img\b/i.test(html);
}

function SignatureForm({ mailbox, saved }: { mailbox: Mailbox; saved: Signature }) {
  const texts = useText();
  const { signature } = texts;
  const [editor, setEditor] = useState<EditorHandle | null>(null);
  const [onNewMail, setOnNewMail] = useState(saved.html ? saved.onNewMail : true);
  const [onReplies, setOnReplies] = useState(saved.onReplies);
  const [isSaved, setIsSaved] = useState(false);
  const [isTooLarge, setIsTooLarge] = useState(false);
  const images = useRef(new SignatureImages());
  useEffect(() => () => images.current.forget(), []);
  const mayChange = mailbox.permission === 'manage' && mailbox.status === 'active';

  const edited = () => {
    setIsSaved(false);
    setIsTooLarge(false);
  };
  const save = useAction(async () => {
    if (!editor) return;
    const typed = editor.squire.getHTML();
    const html = isBlank(typed) ? '' : await images.current.written(typed);
    if (html.length > LONGEST_SIGNATURE) return setIsTooLarge(true);
    rememberSignature(mailbox.id, await mail.saveSignature(mailbox.id, { html, onNewMail, onReplies }));
    setIsSaved(true);
  });

  return (
    <>
      <div class="card-body">
        {!mayChange && <Banner kind="info">{signature.needsManage}</Banner>}
        <ProblemBanner error={save.error} />
        {isTooLarge && <Banner kind="bad">{signature.tooLarge}</Banner>}
        <div class="signature-editor" inert={!mayChange}>
          <FormatBar editor={editor} onAddImage={(file) => editor?.insertImage(file, file.name)} />
          <Editor
            class="signature-text"
            html={saved.html}
            label={signature.label}
            onReady={setEditor}
            onChange={edited}
            addImage={(file) => images.current.add(file)}
          />
        </div>
        <SettingSwitch
          label={signature.onNew}
          isOn={onNewMail}
          isDisabled={!mayChange}
          onChange={(isOn) => {
            setOnNewMail(isOn);
            edited();
          }}
        />
        <SettingSwitch
          label={signature.onReplies}
          hint={signature.onRepliesHint}
          isOn={onReplies}
          isDisabled={!mayChange}
          onChange={(isOn) => {
            setOnReplies(isOn);
            edited();
          }}
        />
      </div>
      <div class="card-foot">
        <Button kind="primary" disabled={!mayChange || !editor} isBusy={save.isBusy} onClick={() => void save.run()}>
          {signature.save}
        </Button>
        {isSaved && (
          <span class="save-state" role="status">
            <Icon name="check" size="sm" />
            {texts.saved}
          </span>
        )}
      </div>
    </>
  );
}
