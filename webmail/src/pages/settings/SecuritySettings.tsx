import { Each, Show, action, derived, loaded } from 'eggmail-ui';
import type { Live } from 'eggmail-ui';
import { account } from '../../../../web-shared/account';
import type { OwnSession } from '../../../../web-shared/account';
import { programName } from '../../../../web-shared/programs';
import { ProblemBanner } from '../../components/Banner';
import { Button } from '../../components/Button';
import { Card } from '../../components/Card';
import { DialogHead } from '../../components/DialogView';
import { Icon } from '../../components/Icon';
import { PasswordForm } from '../../components/PasswordForm';
import { SecondFactors } from '../../components/SecondFactors';
import { WhenLoaded } from '../../components/WhenLoaded';
import { useFormats, useText } from '../../i18n';
import { useApp } from '../../state/app';
import { PageHead } from './Settings';

export function SecuritySettings() {
  const { session, dialogs, toasts } = useApp();
  const { settings, security, password } = useText();
  const changePassword = () =>
    dialogs.show(password.change, (close) => (
      <>
        <DialogHead title={password.change} onClose={close} />
        <PasswordForm
          onCancel={close}
          onDone={() => {
            close();
            toasts.show(password.changed);
          }}
        />
      </>
    ));
  return (
    <>
      <PageHead title={settings.tabs.security}>{security.intro}</PageHead>
      {session.me?.hasPassword !== false && (
        <Card
          title={security.password}
          text={security.passwordText}
          end={
            <Button icon="key" onClick={changePassword}>
              {password.change}
            </Button>
          }
        />
      )}
      <Card title={security.secondStep} text={security.secondStepText}>
        <SecondFactors />
      </Card>
      <Sessions />
    </>
  );
}

function Sessions() {
  const { security } = useText();
  const list = loaded(() => account.sessions());
  const end = action(async (session: OwnSession) => {
    await account.endSession(session.id);
    list.reload();
  });
  const endOthers = action(async () => {
    await account.endOtherSessions();
    list.reload();
  });
  const hasOthers = derived(() => (list.data()?.items.length ?? 0) > 1);
  return (
    <Card
      title={security.sessions}
      text={security.sessionsText}
      end={
        <Show when={hasOthers}>
          {() => (
            <Button isBusy={endOthers.isBusy} onClick={() => void endOthers.run()}>
              {security.endOthers}
            </Button>
          )}
        </Show>
      }
    >
      <ProblemBanner error={() => end.error() ?? endOthers.error()} />
      <WhenLoaded of={list} class="card-body">
        {(known) => (
          <ul class="item-list">
            <Each of={() => known().items} by={(session) => session.id}>
              {(session) => <SessionItem session={session} isBusy={end.isBusy} onEnd={() => void end.run(session())} />}
            </Each>
          </ul>
        )}
      </WhenLoaded>
    </Card>
  );
}

function SessionItem({ session, isBusy, onEnd }: { session: Live<OwnSession>; isBusy: Live<boolean>; onEnd: () => void }) {
  const { security } = useText();
  const { ago } = useFormats();
  const { program, address, isThisOne } = session();
  const name = programName(program) ?? security.unknownProgram;
  return (
    <li class="item">
      <span class="item-icon">
        <Icon name="device" />
      </span>
      <span class="item-text">
        <span class="item-title">
          {name} {isThisOne && <span class="tag tag-ok">{security.thisOne}</span>}
        </span>
        <span class="item-sub">{() => [address, security.lastSeen(ago(session().lastSeenAt))].filter(Boolean).join(' · ')}</span>
      </span>
      {!isThisOne && (
        <Button size="sm" disabled={isBusy} onClick={onEnd} aria-label={security.endOne(name)}>
          {security.end}
        </Button>
      )}
    </li>
  );
}
