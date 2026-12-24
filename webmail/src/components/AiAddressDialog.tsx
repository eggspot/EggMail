import { action, state } from 'eggmail-ui';
import { mail } from '../api/mail';
import { useText } from '../i18n';
import { problemText } from '../lib/errors';
import { domainOf, isComplete } from '../lib/people';
import { useApp } from '../state/app';
import type { App } from '../state/app';
import { Banner } from './Banner';
import { Button, LinkButton } from './Button';
import { DialogHead } from './DialogView';
import { Field } from './Field';

interface AiAddressDialogProps {
  close: () => void;
  onCreated: (mailboxId: string) => void;
}

function AiAddressDialog({ close, onCreated }: AiAddressDialogProps) {
  const { store, session, toasts } = useApp();
  const texts = useText();
  const { ai } = texts;
  const domain = domainOf(store.mailboxes[0]?.address ?? '@');
  const address = state(domain ? `ai@${domain}` : '');
  const name = state('');
  const isUsable = () => isComplete(address().trim());
  const create = action(async () => {
    const userId = session.me?.userId;
    if (!userId) return;
    const mailbox = await mail.createMailbox(address().trim(), name().trim(), userId);
    await store.reloadMailboxes();
    close();
    toasts.show(ai.addressCreated(mailbox.address));
    onCreated(mailbox.id);
  });
  return (
    <form
      onSubmit={(event) => {
        event.preventDefault();
        if (isUsable()) void create.run();
      }}
    >
      <DialogHead title={ai.createAddress} onClose={close} />
      <p>{ai.ownAddressText}</p>
      <Field
        label={ai.addressLabel}
        autocomplete="off"
        autocapitalize="none"
        spellcheck={false}
        autofocus
        value={address}
        problem={() => (create.error() ? problemText(create.error(), texts) : undefined)}
        onChangeText={address.set}
      />
      <Field label={ai.addressName} maxLength={200} value={name} onChangeText={name.set} />
      <div class="button-row button-row-end">
        <Button onClick={close}>{texts.cancel}</Button>
        <Button kind="primary" type="submit" disabled={() => !isUsable()} isBusy={create.isBusy}>
          {ai.createAddress}
        </Button>
      </div>
    </form>
  );
}

function openAiAddressDialog({ dialogs, language }: App, onCreated: (mailboxId: string) => void): void {
  dialogs.show(language.texts.ai.createAddress, (close) => <AiAddressDialog close={close} onCreated={onCreated} />);
}

export function AiAddressAdvice({ title, text, label, onCreated }: {
  title: string;
  text: string;
  label: string;
  onCreated: (mailboxId: string) => void;
}) {
  const app = useApp();
  const { ai } = useText();
  const mayCreate = app.session.me?.role === 'tenant';
  return (
    <Banner
      kind="ai"
      icon="shield"
      title={title}
      actions={mayCreate && <LinkButton onClick={() => openAiAddressDialog(app, onCreated)}>{label}</LinkButton>}
    >
      {text} {!mayCreate && ai.askAdministrator}
    </Banner>
  );
}
