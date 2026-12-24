import { Each, action, derived, effect, state } from 'eggmail-ui';
import type { Live } from 'eggmail-ui';
import { mail } from '../../api/mail';
import type { Template } from '../../api/types';
import { ProblemBanner } from '../../components/Banner';
import { Button, IconButton } from '../../components/Button';
import { DialogHead } from '../../components/DialogView';
import { Editor } from '../../components/Editor';
import type { EditorHandle } from '../../components/Editor';
import { Field } from '../../components/Field';
import { FormatBar } from '../../components/FormatBar';
import { canWrite } from '../../components/Rail';
import { useText } from '../../i18n';
import { problemText } from '../../lib/errors';
import { textOfHtml } from '../../lib/htmlText';
import { observed } from '../../lib/observable';
import { useApp } from '../../state/app';
import { MailboxCard } from './MailboxCard';
import { PageHead } from './Settings';
import type { SettingsProps } from './Settings';

const SHOWN_LENGTH = 120;

export function TemplateSettings({ mailbox, onChooseMailbox }: SettingsProps) {
  const { dialogs } = useApp();
  const { settings, templates: words } = useText();
  const canChange = derived(() => canWrite(mailbox()));
  const open = (mailboxId: string, template?: Template) => {
    const title = template ? words.edit : words.create;
    dialogs.show(title, (close) => <TemplateForm title={title} mailboxId={mailboxId} template={template} close={close} />);
  };
  return (
    <>
      <PageHead title={settings.tabs.templates}>{words.intro}</PageHead>
      <MailboxCard
        title={words.all}
        mailbox={mailbox}
        onChooseMailbox={onChooseMailbox}
        end={
          <Button kind="primary" icon="plus" disabled={() => !canChange()} onClick={() => open(mailbox().id)}>
            {words.create}
          </Button>
        }
      >
        {(mailboxId) => <Templates mailboxId={mailboxId} canChange={canChange} onEdit={(template) => open(mailboxId, template)} />}
      </MailboxCard>
    </>
  );
}

interface TemplatesProps {
  mailboxId: string;
  canChange: Live<boolean>;
  onEdit: (template: Template) => void;
}

function Templates({ mailboxId, canChange, onEdit }: TemplatesProps) {
  const { templates, dialogs, toasts } = useApp();
  const texts = useText();
  const { templates: words } = texts;
  const shown = observed(templates, () => templates.of(mailboxId));
  const isEmpty = derived(() => shown().length === 0);
  effect(() => void templates.refresh(mailboxId));
  const remove = async ({ id, name }: Template) => {
    const question = { title: words.delete, text: words.deleteText(name), action: words.delete, isDanger: true };
    if (!(await dialogs.confirm(question))) return;
    try {
      await mail.removeTemplate(mailboxId, id);
      await templates.refresh(mailboxId);
    } catch (error) {
      toasts.show(problemText(error, texts));
    }
  };
  return (
    <>
      {() => isEmpty() && <p class="card-body muted">{words.none}</p>}
      <ul class="item-list">
        <Each of={shown} by={(template) => template.id}>
          {(template) => (
            <li class="item">
              <span class="item-text">
                <span class="item-title">{() => template().name}</span>
                <span class="item-sub truncate">
                  {() => [template().subject, textOfHtml(template().html).slice(0, SHOWN_LENGTH)].filter(Boolean).join(' · ')}
                </span>
              </span>
              <IconButton
                icon="pencil"
                label={() => `${texts.edit}: ${template().name}`}
                disabled={() => !canChange()}
                onClick={() => onEdit(template())}
              />
              <IconButton
                icon="trash"
                label={() => `${words.delete}: ${template().name}`}
                disabled={() => !canChange()}
                onClick={() => void remove(template())}
              />
            </li>
          )}
        </Each>
      </ul>
    </>
  );
}

interface TemplateFormProps {
  title: string;
  mailboxId: string;
  template?: Pick<Template, 'subject' | 'html'> & Partial<Template>;
  close: () => void;
}

export function TemplateForm({ title, mailboxId, template, close }: TemplateFormProps) {
  const { templates } = useApp();
  const texts = useText();
  const { templates: words, composer } = texts;
  const name = state(template?.name ?? '');
  const subject = state(template?.subject ?? '');
  const editor = state<EditorHandle | null>(null);
  const save = action(async () => {
    const html = editor()?.squire.getHTML() ?? '';
    const written = { name: name().trim(), subject: subject().trim(), html };
    if (template?.id) await mail.replaceTemplate(mailboxId, { id: template.id, ...written });
    else await mail.createTemplate(mailboxId, written);
    await templates.refresh(mailboxId);
    close();
  });
  return (
    <form
      onSubmit={(event) => {
        event.preventDefault();
        if (name().trim()) void save.run();
      }}
    >
      <DialogHead title={title} onClose={close} />
      <ProblemBanner error={save.error} />
      <Field label={words.name} maxLength={100} autofocus value={name} onChangeText={name.set} />
      <Field label={composer.subject} maxLength={500} value={subject} onChangeText={subject.set} />
      <div class="signature-editor">
        <FormatBar editor={editor} />
        <Editor
          class="signature-text"
          html={template?.html ?? ''}
          label={words.text}
          onReady={editor.set}
          onChange={() => undefined}
          addImage={() => null}
        />
      </div>
      <div class="button-row button-row-end">
        <Button onClick={close}>{texts.cancel}</Button>
        <Button kind="primary" type="submit" disabled={() => !name().trim() || !editor()} isBusy={save.isBusy}>
          {texts.save}
        </Button>
      </div>
    </form>
  );
}
