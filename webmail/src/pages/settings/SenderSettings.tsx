import { Each, action, derived, loaded, state } from 'eggmail-ui';
import type { Live } from 'eggmail-ui';
import { mail } from '../../api/mail';
import type { SenderEntry } from '../../api/types';
import { ProblemBanner } from '../../components/Banner';
import { Button } from '../../components/Button';
import { Field } from '../../components/Field';
import { canWrite } from '../../components/Rail';
import { WhenLoaded } from '../../components/WhenLoaded';
import { useText } from '../../i18n';
import { problemText } from '../../lib/errors';
import { Choice } from './GeneralSettings';
import { MailboxCard } from './MailboxCard';
import { PageHead } from './Settings';
import type { SettingsProps } from './Settings';

type Kind = 'blocked' | 'trusted';

export function SenderSettings({ mailbox, onChooseMailbox }: SettingsProps) {
  const { settings, senders } = useText();
  const canChange = derived(() => canWrite(mailbox()));
  return (
    <>
      <PageHead title={settings.tabs.senders}>{senders.intro}</PageHead>
      <MailboxCard title={senders.list} mailbox={mailbox} onChooseMailbox={onChooseMailbox}>
        {(mailboxId) => <Senders mailboxId={mailboxId} canChange={canChange} />}
      </MailboxCard>
    </>
  );
}

function Senders({ mailboxId, canChange }: { mailboxId: string; canChange: Live<boolean> }) {
  const texts = useText();
  const { senders } = texts;
  const list = loaded(() => mail.senders(mailboxId));
  const sender = state('');
  const kind = state<Kind>('blocked');
  const add = action(async () => {
    await mail.addSender(mailboxId, sender().trim(), kind() === 'trusted');
    sender.set('');
    list.reload();
  });
  const remove = action(async ({ id }: SenderEntry) => {
    await mail.removeSender(mailboxId, id);
    list.reload();
  });
  return (
    <>
      <form
        onSubmit={(event) => {
          event.preventDefault();
          if (sender().trim()) void add.run();
        }}
      >
        <fieldset class="card-body plain-fieldset" disabled={() => !canChange()}>
          <div class="field-pair">
            <Field
              label={senders.address}
              placeholder={senders.example}
              autocapitalize="none"
              spellcheck={false}
              value={sender}
              problem={() => (add.error() === undefined ? undefined : problemText(add.error(), texts))}
              onChangeText={sender.set}
            />
            <Choice<Kind>
              label={senders.kind}
              value={kind}
              options={[
                ['blocked', senders.blocked],
                ['trusted', senders.trusted],
              ]}
              onChoose={kind.set}
            />
          </div>
          <div class="button-row">
            <Button kind="primary" type="submit" isBusy={add.isBusy} disabled={() => !sender().trim()}>
              {senders.add}
            </Button>
          </div>
          <ProblemBanner error={remove.error} />
        </fieldset>
      </form>
      <WhenLoaded of={list} class="card-body">
        {(known) => (
          <>
            {() => !known().length && <p class="card-body muted">{senders.none}</p>}
            <ul class="item-list">
              <Each of={known} by={(entry) => entry.id}>
                {(entry) => (
                  <li class="item">
                    <span class="item-text">
                      <span class="item-title">
                        {entry().sender}
                        <span class={`tag ${entry().isTrusted ? 'tag-ok' : 'tag-bad'}`}>
                          {entry().isTrusted ? senders.isTrusted : senders.isBlocked}
                        </span>
                      </span>
                    </span>
                    <Button
                      size="sm"
                      disabled={() => !canChange() || remove.isBusy()}
                      aria-label={`${texts.remove}: ${entry().sender}`}
                      onClick={() => void remove.run(entry())}
                    >
                      {texts.remove}
                    </Button>
                  </li>
                )}
              </Each>
            </ul>
          </>
        )}
      </WhenLoaded>
    </>
  );
}
