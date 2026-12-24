import { action, derived, loaded, onEnd, state } from 'eggmail-ui';
import type { Live } from 'eggmail-ui';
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
import { WhenLoaded } from '../../components/WhenLoaded';
import { useText } from '../../i18n';
import { textOfHtml } from '../../lib/htmlText';
import { newContentId, withDataAddresses } from '../../lib/inlineImages';
import { observed } from '../../lib/observable';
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
  const mailboxes = observed(store, (current) => current.mailboxes);
  const mailboxId = derived(() => mailbox().id);
  return (
    <>
      <PageHead title={settings.tabs.signature}>{signature.intro}</PageHead>
      <Card
        title={signature.for}
        text={() => mailboxes().length < 2 && mailbox().address}
        end={<MailboxSelect label={settings.mailbox} mailboxes={mailboxes} value={mailboxId} onChoose={onChooseMailbox} />}
      >
        {() => <SignatureOf mailboxId={mailboxId()} mailbox={mailbox} />}
      </Card>
    </>
  );
}

function SignatureOf({ mailboxId, mailbox }: { mailboxId: string; mailbox: Live<Mailbox> }) {
  const signature = loaded(() => mail.signature(mailboxId));
  return (
    <WhenLoaded of={signature} class="card-body">
      {(saved) => <SignatureForm mailboxId={mailboxId} mailbox={mailbox} saved={saved()} />}
    </WhenLoaded>
  );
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

function SignatureForm({ mailboxId, mailbox, saved }: { mailboxId: string; mailbox: Live<Mailbox>; saved: Signature }) {
  const texts = useText();
  const { signature } = texts;
  const editor = state<EditorHandle | null>(null);
  const onNewMail = state(saved.html ? saved.onNewMail : true);
  const onReplies = state(saved.onReplies);
  const isSaved = state(false);
  const isTooLarge = state(false);
  const images = new SignatureImages();
  onEnd(() => images.forget());
  const isFixed = derived(() => mailbox().permission !== 'manage' || mailbox().status !== 'active');

  const edited = () => {
    isSaved.set(false);
    isTooLarge.set(false);
  };
  const save = action(async () => {
    const ready = editor();
    if (!ready) return;
    const typed = ready.squire.getHTML();
    const html = isBlank(typed) ? '' : await images.written(typed);
    if (html.length > LONGEST_SIGNATURE) return isTooLarge.set(true);
    const written = { html, onNewMail: onNewMail(), onReplies: onReplies() };
    rememberSignature(mailboxId, await mail.saveSignature(mailboxId, written));
    isSaved.set(true);
  });
  const change = (setting: typeof onNewMail) => (isOn: boolean) => {
    setting.set(isOn);
    edited();
  };

  return (
    <>
      <div class="card-body">
        {() => isFixed() && <Banner kind="info">{signature.needsManage}</Banner>}
        <ProblemBanner error={save.error} />
        {() => isTooLarge() && <Banner kind="bad">{signature.tooLarge}</Banner>}
        <div class="signature-editor" inert={isFixed}>
          <FormatBar editor={editor} onAddImage={(file) => editor()?.insertImage(file, file.name)} />
          <Editor
            class="signature-text"
            html={saved.html}
            label={signature.label}
            onReady={editor.set}
            onChange={edited}
            addImage={(file) => images.add(file)}
          />
        </div>
        <SettingSwitch label={signature.onNew} isOn={onNewMail} isDisabled={isFixed} onChange={change(onNewMail)} />
        <SettingSwitch
          label={signature.onReplies}
          hint={signature.onRepliesHint}
          isOn={onReplies}
          isDisabled={isFixed}
          onChange={change(onReplies)}
        />
      </div>
      <div class="card-foot">
        <Button kind="primary" disabled={() => isFixed() || !editor()} isBusy={save.isBusy} onClick={() => void save.run()}>
          {signature.save}
        </Button>
        {() =>
          isSaved() && (
            <span class="save-state" role="status">
              <Icon name="check" size="sm" />
              {texts.saved}
            </span>
          )
        }
      </div>
    </>
  );
}
