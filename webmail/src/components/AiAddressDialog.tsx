import { useState } from 'preact/hooks';
import { mail } from '../api/mail';
import { useText } from '../i18n';
import { problemText } from '../lib/errors';
import { useAction } from '../lib/hooks';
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
  const [address, setAddress] = useState(domain ? `ai@${domain}` : '');
  const [name, setName] = useState('');
  const create = useAction(async () => {
    const userId = session.me?.userId;
    if (!userId) return;
    const mailbox = await mail.createMailbox(address.trim(), name.trim(), userId);
    await store.reloadMailboxes();
    close();
    toasts.show(ai.addressCreated(mailbox.address));
    onCreated(mailbox.id);
  });
  return (
    <form
      onSubmit={(event) => {
        event.preventDefault();
        if (isComplete(address.trim())) void create.run();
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
        problem={create.error ? problemText(create.error, texts) : undefined}
        onChangeText={setAddress}
      />
      <Field label={ai.addressName} maxLength={200} value={name} onChangeText={setName} />
      <div class="button-row button-row-end">
        <Button onClick={close}>{texts.cancel}</Button>
        <Button kind="primary" type="submit" disabled={!isComplete(address.trim())} isBusy={create.isBusy}>
          {ai.createAddress}
        </Button>
      </div>
    </form>
  );
}

function openAiAddressDialog({ dialogs, language }: App, onCreated: (mailboxId: string) => void): void {
  dialogs.show(language.texts.ai.createAddress, (close) => <AiAddressDialog close={close} onCreated={onCreated} />);
}

export function AiAddressAdvice({ title, text, action, onCreated }: {
  title: string;
  text: string;
  action: string;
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
      actions={mayCreate && <LinkButton onClick={() => openAiAddressDialog(app, onCreated)}>{action}</LinkButton>}
    >
      {text} {!mayCreate && ai.askAdministrator}
    </Banner>
  );
}
