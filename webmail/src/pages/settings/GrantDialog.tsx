import { useState } from 'preact/hooks';
import type { Grant } from '../../api/types';
import { Banner } from '../../components/Banner';
import { Button } from '../../components/Button';
import { DialogHead } from '../../components/DialogView';
import { Field } from '../../components/Field';
import { GrantFields } from '../../components/GrantFields';
import { useText } from '../../i18n';
import { problemText } from '../../lib/errors';
import { grantProblem, newGrant } from '../../lib/grants';
import { useAction } from '../../lib/hooks';
import { useApp } from '../../state/app';
import type { App } from '../../state/app';

interface GrantDialogProps {
  title: string;
  action?: string;
  start?: Grant;
  save: (grant: Grant) => Promise<void>;
}

function GrantDialog({ title, action, start, save, close }: GrantDialogProps & { close: () => void }) {
  const { store } = useApp();
  const texts = useText();
  const [grant, setGrant] = useState<Grant>(() => start ?? newGrant('', store.mailboxes));
  const [isChecked, setIsChecked] = useState(false);
  const saving = useAction(async () => {
    await save({ ...grant, name: grant.name.trim() });
    close();
  });
  const problem = grantProblem(grant, texts);
  const change = (part: Partial<Grant>) => setGrant((known) => ({ ...known, ...part }));
  return (
    <form
      onSubmit={(event) => {
        event.preventDefault();
        setIsChecked(true);
        if (!problem) void saving.run();
      }}
    >
      <DialogHead title={title} onClose={close} />
      <Field
        label={texts.ai.grant.name}
        maxLength={100}
        autofocus={!start}
        value={grant.name}
        onChangeText={(name) => change({ name })}
      />
      <GrantFields grant={grant} mailboxes={store.mailboxes} onChange={change} />
      {isChecked && problem && <Banner kind="bad">{problem}</Banner>}
      {!!saving.error && <Banner kind="bad">{problemText(saving.error, texts)}</Banner>}
      <div class="button-row button-row-end">
        <Button onClick={close}>{texts.cancel}</Button>
        <Button kind="primary" type="submit" isBusy={saving.isBusy}>
          {action ?? texts.save}
        </Button>
      </div>
    </form>
  );
}

export function openGrantDialog({ dialogs }: App, props: GrantDialogProps): void {
  dialogs.show(props.title, (close) => <GrantDialog {...props} close={close} />);
}
