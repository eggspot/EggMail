import type { ComponentChildren } from 'preact';
import { useState } from 'preact/hooks';
import { mail } from '../../api/mail';
import type { AppPassword, ClientSettings, Mailbox, ServerSettings } from '../../api/types';
import { Banner, ProblemBanner } from '../../components/Banner';
import { Button } from '../../components/Button';
import { Card } from '../../components/Card';
import { Secret } from '../../components/CopyButton';
import { DialogHead } from '../../components/DialogView';
import { Field } from '../../components/Field';
import { Icon } from '../../components/Icon';
import { MailboxSelect } from '../../components/MailboxSelect';
import { LoadingLines } from '../../components/Placeholder';
import { useFormats, useText } from '../../i18n';
import { problemText } from '../../lib/errors';
import { useAction, useLoaded } from '../../lib/hooks';
import { useVersion } from '../../lib/observable';
import { useApp } from '../../state/app';
import { PageHead } from './Settings';
import type { SettingsProps } from './Settings';

export function MailAppSettings({ mailbox, onChooseMailbox }: SettingsProps) {
  const { store } = useApp();
  const { settings, apps } = useText();
  useVersion(store);
  return (
    <>
      <PageHead title={settings.tabs.apps}>{apps.intro}</PageHead>
      <AppPasswords />
      <Card
        title={apps.setUp}
        text={store.mailboxes.length < 2 ? mailbox.address : undefined}
        end={
          <MailboxSelect label={apps.pickMailbox} mailboxes={store.mailboxes} value={mailbox.id} onChoose={onChooseMailbox} />
        }
      >
        <SetUp key={mailbox.id} mailbox={mailbox} />
      </Card>
    </>
  );
}

function AppPasswords() {
  const { dialogs, toasts } = useApp();
  const texts = useText();
  const { apps } = texts;
  const { data, error, reload, setData } = useLoaded(() => mail.appPasswords(), []);
  const [made, setMade] = useState<AppPassword | null>(null);

  const create = () =>
    dialogs.show(apps.create, (close) => (
      <NewPassword
        close={close}
        onMade={(password) => {
          setMade(password);
          setData([password, ...(data ?? [])]);
        }}
      />
    ));
  const revoke = async ({ id, name }: AppPassword) => {
    const question = { title: apps.revokeTitle(name), text: apps.revokeText, action: apps.revoke, isDanger: true };
    if (!(await dialogs.confirm(question))) return;
    try {
      await mail.removeAppPassword(id);
      if (made?.id === id) setMade(null);
      setData((data ?? []).filter((password) => password.id !== id));
    } catch (problem) {
      toasts.show(problemText(problem, texts));
      reload();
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
      {(made?.password || !data?.length) && (
        <div class="card-body">
          {made?.password && (
            <>
              <Banner kind="ok" title={apps.ready(made.name)}>
                {apps.once}
              </Banner>
              <Secret text={made.password} />
            </>
          )}
          <ProblemBanner error={error} onRetry={reload} />
          {!data && !error && <LoadingLines />}
          {data?.length === 0 && <p class="muted">{apps.none}</p>}
        </div>
      )}
      {!!data?.length && (
        <ul class="item-list">
          {data.map((password) => (
            <PasswordItem key={password.id} password={password} onRevoke={() => void revoke(password)} />
          ))}
        </ul>
      )}
    </Card>
  );
}

function PasswordItem({ password, onRevoke }: { password: AppPassword; onRevoke: () => void }) {
  const { apps } = useText();
  const { day, ago } = useFormats();
  const { name, createdAt, lastUsedAt } = password;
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
  const [name, setName] = useState('');
  const make = useAction(async () => {
    onMade(await mail.createAppPassword(name.trim()));
    close();
  });
  return (
    <form
      onSubmit={(event) => {
        event.preventDefault();
        if (name.trim()) void make.run();
      }}
    >
      <DialogHead title={apps.create} onClose={close} />
      <Field
        label={apps.name}
        placeholder={apps.nameExample}
        maxLength={100}
        autofocus
        value={name}
        problem={make.error ? problemText(make.error, texts) : undefined}
        onChangeText={setName}
      />
      <div class="button-row button-row-end">
        <Button onClick={close}>{texts.cancel}</Button>
        <Button kind="primary" type="submit" disabled={!name.trim()} isBusy={make.isBusy}>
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

function SetUp({ mailbox }: { mailbox: Mailbox }) {
  const { apps } = useText();
  const [kind, setKind] = useState<Kind>(likelyKind);
  const { data, error, reload } = useLoaded(() => mail.clientSettings(mailbox.id), [mailbox.id]);
  if (!data) {
    return <div class="card-body">{error ? <ProblemBanner error={error} onRetry={reload} /> : <LoadingLines />}</div>;
  }
  const hasProfile = kind === 'apple' && data.imap !== null;
  return (
    <>
      <div class="tabs" role="tablist" aria-label={apps.setUp}>
        {KINDS.map((each) => (
          <button
            key={each}
            type="button"
            class={`tab${each === kind ? ' is-active' : ''}`}
            role="tab"
            aria-selected={each === kind}
            onClick={() => setKind(each)}
          >
            {apps.kinds[each]}
          </button>
        ))}
      </div>
      <div class="card-body" role="tabpanel" aria-label={apps.kinds[kind]}>
        {!data.imap && <Banner kind="info">{apps.receivingOff}</Banner>}
        <ol class="steps">
          {apps[kind].map((step) => (
            <li key={step}>
              <span>{step}</span>
            </li>
          ))}
        </ol>
        {hasProfile && (
          <div>
            <a class="btn btn-primary" href={mail.appleProfileAddress(mailbox.id)}>
              <Icon name="download" />
              {apps.profile}
            </a>
          </div>
        )}
        <SettingsTable settings={data} />
      </div>
    </>
  );
}

const serverText = ({ host, port }: ServerSettings) => `${host} · ${port} · SSL/TLS`;

function SettingsTable({ settings }: { settings: ClientSettings }) {
  const { apps } = useText();
  const rows: [string, ComponentChildren][] = [
    [apps.userName, settings.userName],
    ...(settings.imap ? [[apps.incoming, serverText(settings.imap)] as [string, string]] : []),
    [apps.outgoing, serverText(settings.smtp)],
    [apps.password, apps.anAppPassword],
  ];
  return (
    <dl class="kv">
      {rows.flatMap(([name, value]) => [<dt key={name}>{name}</dt>, <dd key={`${name}-value`}>{value}</dd>])}
    </dl>
  );
}
