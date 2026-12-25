import { Show, action, derived, loaded, state } from 'eggmail-ui';
import type { Live } from 'eggmail-ui';
import { mail } from '../../api/mail';
import type { AutoReply, Forwarding } from '../../api/types';
import { Banner, ProblemBanner } from '../../components/Banner';
import { Button } from '../../components/Button';
import { CheckField, Field, TextArea } from '../../components/Field';
import { SaveNote } from '../../components/SaveNote';
import { WhenLoaded } from '../../components/WhenLoaded';
import { useText } from '../../i18n';
import { localTimeText } from '../../lib/laterTimes';
import { observed } from '../../lib/observable';
import { useApp } from '../../state/app';
import { SettingSwitch } from './GeneralSettings';
import { MailboxCard, isManaged } from './MailboxCard';
import { PageHead } from './Settings';
import type { SettingsProps } from './Settings';

const LONGEST_REPLY = 10_000;

const shownTime = (iso: string | null) => (iso ? localTimeText(new Date(iso)) : '');
const sentTime = (typed: string) => (typed ? new Date(typed).toISOString() : null);

export function AwaySettings({ mailbox, onChooseMailbox }: SettingsProps) {
  const { settings, away } = useText();
  const canChange = derived(() => isManaged(mailbox()));
  return (
    <>
      <PageHead title={settings.tabs.away}>{away.intro}</PageHead>
      <MailboxCard title={away.reply} mailbox={mailbox} onChooseMailbox={onChooseMailbox} needsManage>
        {(mailboxId) => <ReplyOf mailboxId={mailboxId} canChange={canChange} />}
      </MailboxCard>
      <MailboxCard title={away.forwarding} mailbox={mailbox} onChooseMailbox={onChooseMailbox}>
        {(mailboxId) => <ForwardingOf mailboxId={mailboxId} canChange={canChange} />}
      </MailboxCard>
    </>
  );
}

interface PartProps {
  mailboxId: string;
  canChange: Live<boolean>;
}

function ReplyOf({ mailboxId, canChange }: PartProps) {
  const reply = loaded(() => mail.autoReply(mailboxId));
  return (
    <WhenLoaded of={reply} class="card-body">
      {(saved) => <ReplyForm mailboxId={mailboxId} saved={saved()} canChange={canChange} />}
    </WhenLoaded>
  );
}

function ReplyForm({ mailboxId, saved, canChange }: PartProps & { saved: AutoReply }) {
  const { away } = useText();
  const isOn = state(saved.isOn);
  const hasTimes = state(saved.startsAt !== null || saved.endsAt !== null);
  const [startsAt, endsAt] = [state(shownTime(saved.startsAt)), state(shownTime(saved.endsAt))];
  const [subject, text] = [state(saved.subject), state(saved.text)];
  const onlyCompany = state(saved.onlyCompany);
  const isSaved = state(false);
  const isMissing = state(false);
  const isBackwards = derived(() => hasTimes() && startsAt() !== '' && endsAt() !== '' && endsAt() <= startsAt());
  const save = action(async () => {
    isSaved.set(false);
    isMissing.set(isOn() && !text().trim());
    if (isMissing() || isBackwards()) return;
    await mail.saveAutoReply(mailboxId, {
      isOn: isOn(),
      startsAt: hasTimes() ? sentTime(startsAt()) : null,
      endsAt: hasTimes() ? sentTime(endsAt()) : null,
      subject: subject().trim(),
      text: text(),
      onlyCompany: onlyCompany(),
    });
    isSaved.set(true);
  });
  return (
    <form
      onSubmit={(event) => {
        event.preventDefault();
        void save.run();
      }}
    >
      <fieldset class="card-body plain-fieldset" disabled={() => !canChange()}>
        <ProblemBanner error={save.error} />
        <SettingSwitch label={away.isOn} hint={away.isOnHint} isOn={isOn} onChange={isOn.set} />
        <CheckField label={away.onlyBetween} isOn={hasTimes} onChange={hasTimes.set} />
        <Show when={hasTimes}>
          {() => (
            <div class="field-pair">
              <Field label={away.from} type="datetime-local" value={startsAt} onChangeText={startsAt.set} />
              <Field
                label={away.until}
                type="datetime-local"
                value={endsAt}
                problem={() => (isBackwards() ? away.backwards : undefined)}
                onChangeText={endsAt.set}
              />
            </div>
          )}
        </Show>
        <Field label={away.subject} hint={away.subjectHint} maxLength={200} value={subject} onChangeText={subject.set} />
        <TextArea
          label={away.text}
          rows={6}
          maxLength={LONGEST_REPLY}
          value={text}
          problem={() => (isMissing() ? away.needsText : undefined)}
          onChangeText={text.set}
        />
        <CheckField label={away.onlyCompany} hint={away.onlyCompanyHint} isOn={onlyCompany} onChange={onlyCompany.set} />
      </fieldset>
      <div class="card-foot">
        <Button kind="primary" type="submit" disabled={() => !canChange()} isBusy={save.isBusy}>
          {away.save}
        </Button>
        <SaveNote isShown={isSaved} />
      </div>
    </form>
  );
}

function ForwardingOf({ mailboxId, canChange }: PartProps) {
  const { personal } = useApp();
  const { away } = useText();
  const forwarding = loaded(() => mail.forwarding(mailboxId));
  const rule = observed(personal, ({ company }) => company.forwarding);
  return () =>
    rule() === 'nobody' ? (
      <div class="card-body">
        <Banner kind="info">{away.forwardingOff}</Banner>
      </div>
    ) : (
      <WhenLoaded of={forwarding} class="card-body">
        {(saved) => <ForwardingForm mailboxId={mailboxId} saved={saved()} canChange={canChange} isOnlyInside={rule() === 'company'} />}
      </WhenLoaded>
    );
}

interface ForwardingFormProps extends PartProps {
  saved: Forwarding;
  isOnlyInside: boolean;
}

function ForwardingForm({ mailboxId, saved, canChange, isOnlyInside }: ForwardingFormProps) {
  const { away } = useText();
  const addresses = state(saved.addresses.join('\n'));
  const keepsCopy = state(saved.keepsCopy || !saved.addresses.length);
  const isSaved = state(false);
  const save = action(async () => {
    isSaved.set(false);
    const wanted = addresses().split(/[\s,;]+/).filter(Boolean);
    await mail.saveForwarding(mailboxId, { addresses: wanted, keepsCopy: keepsCopy() });
    isSaved.set(true);
  });
  return (
    <form
      onSubmit={(event) => {
        event.preventDefault();
        void save.run();
      }}
    >
      <fieldset class="card-body plain-fieldset" disabled={() => !canChange()}>
        <ProblemBanner error={save.error} />
        <TextArea
          label={away.forwardTo}
          hint={isOnlyInside ? away.forwardInside : away.forwardHint}
          rows={3}
          value={addresses}
          onChangeText={addresses.set}
        />
        <CheckField label={away.keepsCopy} isOn={keepsCopy} onChange={keepsCopy.set} />
      </fieldset>
      <div class="card-foot">
        <Button kind="primary" type="submit" disabled={() => !canChange()} isBusy={save.isBusy}>
          {away.saveForwarding}
        </Button>
        <SaveNote isShown={isSaved} />
      </div>
    </form>
  );
}
