import { Each, action, derived, effect, state } from 'eggmail-ui';
import type { Live } from 'eggmail-ui';
import { mail } from '../../api/mail';
import type { Label, LabelColor } from '../../api/types';
import { Button, IconButton } from '../../components/Button';
import { Card } from '../../components/Card';
import { DialogHead } from '../../components/DialogView';
import { Field } from '../../components/Field';
import { LABEL_COLORS } from '../../components/LabelPicker';
import { LabelTag } from '../../components/LabelTags';
import { MailboxSelect } from '../../components/MailboxSelect';
import { canWrite } from '../../components/Rail';
import { useText } from '../../i18n';
import { problemText } from '../../lib/errors';
import { observed } from '../../lib/observable';
import { useApp } from '../../state/app';
import { PageHead } from './Settings';
import type { SettingsProps } from './Settings';

export function ColorChoice({ value, onChoose }: { value: Live<LabelColor>; onChoose: (color: LabelColor) => void }) {
  const { labels } = useText();
  return (
    <div class="color-choice" role="radiogroup" aria-label={labels.color}>
      {LABEL_COLORS.map((color) => (
        <button
          type="button"
          role="radio"
          class={`color-dot color-${color}`}
          aria-checked={() => value() === color}
          aria-label={labels.colors[color]}
          title={labels.colors[color]}
          onClick={() => onChoose(color)}
        />
      ))}
    </div>
  );
}

export function LabelSettings({ mailbox, onChooseMailbox }: SettingsProps) {
  const { store, labels, organizing, dialogs } = useApp();
  const { settings, labels: words, edit } = useText();
  const mailboxId = derived(() => mailbox().id);
  const canChange = derived(() => canWrite(mailbox()));
  const shown = observed(labels, () => labels.of(mailboxId()));
  const isEmpty = derived(() => shown().length === 0);
  effect(() => void labels.refresh(mailboxId()));
  const open = (label?: Label) => {
    const title = label ? words.edit : words.create;
    dialogs.show(title, (close) => <LabelForm title={title} mailboxId={mailboxId()} label={label} close={close} />);
  };
  return (
    <>
      <PageHead title={settings.tabs.labels}>{words.intro}</PageHead>
      <Card
        title={words.all}
        text={() => mailbox().address}
        end={
          <>
            <MailboxSelect
              label={settings.mailbox}
              mailboxes={observed(store, (state) => state.mailboxes)}
              value={mailboxId}
              onChoose={onChooseMailbox}
            />
            <Button kind="primary" icon="plus" disabled={() => !canChange()} onClick={() => open()}>
              {words.create}
            </Button>
          </>
        }
      >
        {() => isEmpty() && <p class="card-body muted">{words.none}</p>}
        <ul class="item-list">
          <Each of={shown} by={(label) => label.id}>
            {(label) => (
              <li class="item">
                <span class="item-text">
                  <span class="item-title">
                    <LabelTag label={label} />
                  </span>
                </span>
                <IconButton icon="pencil" label={() => `${edit}: ${label().name}`} disabled={() => !canChange()} onClick={() => open(label())} />
                <IconButton
                  icon="trash"
                  label={() => `${words.delete}: ${label().name}`}
                  disabled={() => !canChange()}
                  onClick={() => void organizing.deleteLabel(mailboxId(), label())}
                />
              </li>
            )}
          </Each>
        </ul>
      </Card>
    </>
  );
}

function LabelForm({ title, mailboxId, label, close }: { title: string; mailboxId: string; label?: Label; close: () => void }) {
  const { labels } = useApp();
  const texts = useText();
  const name = state(label?.name ?? '');
  const color = state<LabelColor>(label?.color ?? LABEL_COLORS[labels.of(mailboxId).length % LABEL_COLORS.length] ?? 'gray');
  const save = action(async () => {
    const wanted = name().trim();
    if (label) await mail.changeLabel(mailboxId, label.id, { name: wanted, color: color() });
    else await mail.createLabel(mailboxId, wanted, color());
    await labels.refresh(mailboxId);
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
      <Field
        label={texts.labels.name}
        maxLength={50}
        autofocus
        value={name}
        problem={() => (save.error() === undefined ? undefined : problemText(save.error(), texts))}
        onChangeText={name.set}
      />
      <ColorChoice value={color} onChoose={color.set} />
      <div class="button-row button-row-end">
        <Button onClick={close}>{texts.cancel}</Button>
        <Button kind="primary" type="submit" disabled={() => !name().trim()} isBusy={save.isBusy}>
          {texts.save}
        </Button>
      </div>
    </form>
  );
}
