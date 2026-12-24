import { Each, Show, action, batch, classes, derived, loaded, state } from 'eggmail-ui';
import type { Live } from 'eggmail-ui';
import { mail } from '../../api/mail';
import type { AppPassword, ClientSettings, ServerSettings } from '../../api/types';
import { Banner, ProblemBanner } from '../../components/Banner';
import { Button } from '../../components/Button';
import { Card } from '../../components/Card';
import { Secret } from '../../components/CopyButton';
import { DialogHead } from '../../components/DialogView';
import { Field } from '../../components/Field';
import { Icon } from '../../components/Icon';
import { MailboxSelect } from '../../components/MailboxSelect';
import { LoadingLines } from '../../components/Placeholder';
import { WhenLoaded } from '../../components/WhenLoaded';
import { useFormats, useText } from '../../i18n';
import { problemText } from '../../lib/errors';
import { observed } from '../../lib/observable';
import { useApp } from '../../state/app';
import { PageHead } from './Settings';
import type { SettingsProps } from './Settings';

const NO_PASSWORDS: AppPassword[] = [];

export function MailAppSettings({ mailbox, onChooseMailbox }: SettingsProps) {
  const { store, personal } = useApp();
  const { settings, apps } = useText();
  const isAllowed = observed(personal, ({ company }) => company.allowsAppPasswords);
  const mailboxes = observed(store, (current) => current.mailboxes);
  const mailboxId = derived(() => mailbox().id);
  return (
    <>
      <PageHead title={settings.tabs.apps}>{apps.intro}</PageHead>
      {() => (isAllowed() ? <AppPasswords /> : <Banner kind="info">{apps.notAllowed}</Banner>)}
      <Card
        title={apps.setUp}
        text={() => mailboxes().length < 2 && mailbox().address}
        end={<MailboxSelect label={apps.pickMailbox} mailboxes={mailboxes} value={mailboxId} onChoose={onChooseMailbox} />}
      >
        {() => <SetUp mailboxId={mailboxId()} />}
      </Card>
      <Card title={apps.calendars} text={apps.calendarsText}>
        <div class="card-body">
          <dl class="kv">
            <dt>{apps.server}</dt>
            <dd>{window.location.host}</dd>
            <dt>{apps.address}</dt>
            <dd>{`${window.location.origin}/dav/`}</dd>
            <dt>{apps.userName}</dt>
            <dd>{() => mailbox().address}</dd>
            <dt>{apps.password}</dt>
            <dd>{apps.anAppPassword}</dd>
          </dl>
        </div>
      </Card>
    </>
  );
}

function AppPasswords() {
  const { dialogs, toasts } = useApp();
  const texts = useText();
  const { apps } = texts;
  const known = loaded(() => mail.appPasswords());
  const made = state<AppPassword | null>(null);
  const passwords = derived(() => known.data() ?? NO_PASSWORDS);
  const hasSome = derived(() => passwords().length > 0);
  const hasNone = derived(() => known.data()?.length === 0);
  const isLoading = derived(() => known.data() === undefined && known.error() === undefined);
  const needsBody = derived(() => !!made()?.password || !hasSome());

  const create = () =>
    dialogs.show(apps.create, (close) => (
      <NewPassword
        close={close}
        onMade={(password) =>
          batch(() => {
            made.set(password);
            known.setData([password, ...passwords()]);
          })
        }
      />
    ));
  const revoke = async ({ id, name }: AppPassword) => {
    const question = { title: apps.revokeTitle(name), text: apps.revokeText, action: apps.revoke, isDanger: true };
    if (!(await dialogs.confirm(question))) return;
    try {
      await mail.removeAppPassword(id);
      if (made()?.id === id) made.set(null);
      known.setData(passwords().filter((password) => password.id !== id));
    } catch (problem) {
      toasts.show(problemText(problem, texts));
      known.reload();
    }
  };

  return (
    <Card
      title={apps.passwords}
      end={
        <Button kind="primary" icon="plus" onClick={create}>
          {apps.create}
        </Button>
      }
    >
      <Show when={needsBody}>
        {() => (
          <div class="card-body">
            {() => {
              const fresh = made();
              if (!fresh?.password) return null;
              return [
                <Banner kind="ok" title={apps.ready(fresh.name)}>
                  {apps.once}
                </Banner>,
                <Secret text={fresh.password} />,
              ];
            }}
            <ProblemBanner error={known.error} onRetry={known.reload} />
            {() => isLoading() && <LoadingLines />}
            {() => hasNone() && <p class="muted">{apps.none}</p>}
          </div>
        )}
      </Show>
      <Show when={hasSome}>
        {() => (
          <ul class="item-list">
            <Each of={passwords} by={(password) => password.id}>
              {(password) => <PasswordItem password={password} onRevoke={() => void revoke(password())} />}
            </Each>
          </ul>
        )}
      </Show>
    </Card>
  );
}

function PasswordItem({ password, onRevoke }: { password: Live<AppPassword>; onRevoke: () => void }) {
  const { apps } = useText();
  const { day, ago } = useFormats();
  const { name, createdAt, lastUsedAt } = password();
  return (
    <li class="item">
      <span class="item-icon">
        <Icon name="key" />
      </span>
      <span class="item-text">
        <span class="item-title">{name}</span>
        <span class="item-sub">
          {apps.created(day(createdAt))} · {lastUsedAt ? apps.lastUsed(ago(lastUsedAt)) : apps.neverUsed}
        </span>
      </span>
      <Button kind="danger" size="sm" onClick={onRevoke}>
        {apps.revoke}
      </Button>
    </li>
  );
}

function NewPassword({ close, onMade }: { close: () => void; onMade: (password: AppPassword) => void }) {
  const texts = useText();
  const { apps } = texts;
  const name = state('');
  const make = action(async () => {
    onMade(await mail.createAppPassword(name().trim()));
    close();
  });
  return (
    <form
      onSubmit={(event) => {
        event.preventDefault();
        if (name().trim()) void make.run();
      }}
    >
      <DialogHead title={apps.create} onClose={close} />
      <Field
        label={apps.name}
        placeholder={apps.nameExample}
        maxLength={100}
        autofocus
        value={name}
        problem={() => (make.error() ? problemText(make.error(), texts) : undefined)}
        onChangeText={name.set}
      />
      <div class="button-row button-row-end">
        <Button onClick={close}>{texts.cancel}</Button>
        <Button kind="primary" type="submit" disabled={() => !name().trim()} isBusy={make.isBusy}>
          {apps.make}
        </Button>
      </div>
    </form>
  );
}

const KINDS = ['outlook', 'apple', 'thunderbird', 'other'] as const;
type Kind = (typeof KINDS)[number];

function likelyKind(): Kind {
  return /iPhone|iPad|Macintosh/.test(navigator.userAgent) ? 'apple' : 'outlook';
}

function SetUp({ mailboxId }: { mailboxId: string }) {
  const { apps } = useText();
  const kind = state(likelyKind());
  const client = loaded(() => mail.clientSettings(mailboxId));
  return (
    <WhenLoaded of={client} class="card-body">
      {(settings) => (
        <>
          <div class="tabs" role="tablist" aria-label={apps.setUp}>
            {KINDS.map((each) => (
              <button
                type="button"
                class={classes('tab', () => each === kind() && 'is-active')}
                role="tab"
                aria-selected={() => each === kind()}
                onClick={() => kind.set(each)}
              >
                {apps.kinds[each]}
              </button>
            ))}
          </div>
          <div class="card-body" role="tabpanel" aria-label={() => apps.kinds[kind()]}>
            {() => !settings().imap && <Banner kind="info">{apps.receivingOff}</Banner>}
            <ol class="steps">
              {() =>
                apps[kind()].map((step) => (
                  <li>
                    <span>{step}</span>
                  </li>
                ))
              }
            </ol>
            {() =>
              kind() === 'apple' &&
              settings().imap && (
                <div>
                  <a class="btn btn-primary" href={mail.appleProfileAddress(mailboxId)}>
                    <Icon name="download" />
                    {apps.profile}
                  </a>
                </div>
              )
            }
            {() => <SettingsTable settings={settings()} />}
          </div>
        </>
      )}
    </WhenLoaded>
  );
}

const serverText = ({ host, port }: ServerSettings) => `${host} · ${port} · SSL/TLS`;

function SettingsTable({ settings }: { settings: ClientSettings }) {
  const { apps } = useText();
  const rows: [string, string][] = [
    [apps.userName, settings.userName],
    ...(settings.imap ? [[apps.incoming, serverText(settings.imap)] satisfies [string, string]] : []),
    [apps.outgoing, serverText(settings.smtp)],
    [apps.password, apps.anAppPassword],
  ];
  return (
    <dl class="kv">
      {rows.flatMap(([name, value]) => [<dt>{name}</dt>, <dd>{value}</dd>])}
    </dl>
  );
}
