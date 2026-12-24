import { action, derived, state } from 'eggmail-ui';
import type { Grant } from '../../api/types';
import { Banner, ProblemBanner } from '../../components/Banner';
import { Button } from '../../components/Button';
import { DialogHead } from '../../components/DialogView';
import { Field } from '../../components/Field';
import { GrantFields } from '../../components/GrantFields';
import { useText } from '../../i18n';
import { grantProblem, newGrant } from '../../lib/grants';
import { observed } from '../../lib/observable';
import { useApp } from '../../state/app';
import type { App } from '../../state/app';

interface GrantDialogProps {
  title: string;
  label?: string;
  start?: Grant;
  save: (grant: Grant) => Promise<void>;
}

function GrantDialog({ title, label, start, save, close }: GrantDialogProps & { close: () => void }) {
  const { store } = useApp();
  const texts = useText();
  const grant = state<Grant>(start ?? newGrant('', store.mailboxes));
  const isChecked = state(false);
  const saving = action(async () => {
    await save({ ...grant(), name: grant().name.trim() });
    close();
  });
  const problem = derived(() => grantProblem(grant(), texts));
  const change = (part: Partial<Grant>) => grant.update((known) => ({ ...known, ...part }));
  return (
    <form
      onSubmit={(event) => {
        event.preventDefault();
        isChecked.set(true);
        if (!problem()) void saving.run();
      }}
    >
      <DialogHead title={title} onClose={close} />
      <Field
        label={texts.ai.grant.name}
        maxLength={100}
        autofocus={!start}
        value={() => grant().name}
        onChangeText={(name) => change({ name })}
      />
      <GrantFields grant={grant} mailboxes={observed(store, (current) => current.mailboxes)} onChange={change} />
      {() => isChecked() && problem() && <Banner kind="bad">{problem()}</Banner>}
      <ProblemBanner error={saving.error} />
      <div class="button-row button-row-end">
        <Button onClick={close}>{texts.cancel}</Button>
        <Button kind="primary" type="submit" isBusy={saving.isBusy}>
          {label ?? texts.save}
        </Button>
      </div>
    </form>
  );
}

export function openGrantDialog({ dialogs }: App, props: GrantDialogProps): void {
  dialogs.show(props.title, (close) => <GrantDialog {...props} close={close} />);
}
