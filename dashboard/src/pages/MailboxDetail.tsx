import { Each, Show, action, derived, loaded, state } from 'eggmail-ui';
import type { Child, Live } from 'eggmail-ui';
import { api } from '../api/endpoints';
import { fieldErrors } from '../api/errorMessages';
import type { Mailbox, MailboxMember, MailboxPatch, MailboxPermission } from '../api/types';
import { QuotaField } from '../components/QuotaField';
import { SelectField } from '../components/SelectField';
import {
  Button,
  Card,
  Confirmation,
  EmptyState,
  ErrorNotice,
  KeyValue,
  Listed,
  Loading,
  Notice,
  PageHeader,
  Problem,
  Table,
  TextField,
} from '../components/ui';
import { formatDateTime } from '../lib/format';
import { pageTitle } from '../lib/hooks';
import { PERMISSIONS, dailyLimitProblem } from '../lib/mailboxes';
import { loadedPeople } from '../lib/people';
import { quotaText, readQuota } from '../lib/quota';
import { useApp } from '../state/app';
import { MailboxStatusChip } from './Mailboxes';

interface CardProps {
  mailbox: Live<Mailbox>;
  onChanged: (message: string) => void;
}

const limitText = (limit: number | null) => (limit === null ? '' : String(limit));

function SettingsCard({ mailbox, onChanged }: CardProps) {
  const { id } = mailbox();
  const displayName = state(mailbox().displayName);
  const quota = state(quotaText(mailbox().quotaBytes));
  const dailyLimit = state(limitText(mailbox().dailySendLimit));
  const found = state<Record<string, string>>({});
  const save = action(async (patch: MailboxPatch) => {
    await api.updateMailbox(id, patch);
    onChanged('The settings were saved.');
  });
  const errors = derived((): Record<string, string | undefined> => ({ ...fieldErrors(save.error()), ...found() }));
  const patch = derived(() => {
    const [now, wanted] = [mailbox(), {} as MailboxPatch];
    const [name, limit] = [displayName().trim(), dailyLimit().trim()];
    if (name !== now.displayName) wanted.displayName = name || null;
    if (quota().trim() !== quotaText(now.quotaBytes)) wanted.quotaBytes = readQuota(quota()).bytes ?? null;
    if (limit !== limitText(now.dailySendLimit)) wanted.dailySendLimit = limit ? Number(limit) : null;
    return wanted;
  });

  const submit = (e: Event) => {
    e.preventDefault();
    const problems: Record<string, string> = {};
    const quotaProblem = readQuota(quota()).problem;
    if (quotaProblem) problems.quotaBytes = quotaProblem;
    const limitProblem = dailyLimitProblem(dailyLimit());
    if (limitProblem) problems.dailySendLimit = limitProblem;
    found.set(problems);
    if (!Object.keys(problems).length) void save.run(patch());
  };

  return (
    <Card title="Settings">
      <form class="stack" onSubmit={submit} noValidate>
        <div class="form-grid">
          <TextField
            label="Display name"
            value={displayName}
            onInput={displayName.set}
            error={() => errors().displayName}
            maxLength={200}
            autocomplete="off"
          />
          <QuotaField
            value={quota}
            onInput={quota.set}
            error={() => errors().quotaBytes}
            hint="Empty: the server's default. Only an administrator can set more than that."
          />
          <TextField
            label="Messages it may send a day (optional)"
            value={dailyLimit}
            onInput={dailyLimit.set}
            error={() => errors().dailySendLimit}
            inputMode="numeric"
            autocomplete="off"
            hint="Empty: the server's default. 0: it may not send."
          />
        </div>
        <Problem of={() => (Object.keys(errors()).length ? undefined : save.error())} />
        <div>
          <Button type="submit" variant="primary" busy={save.isBusy} disabled={() => !Object.keys(patch()).length}>
            Save
          </Button>
        </div>
      </form>
    </Card>
  );
}

function AddPerson({ mailbox, onChanged }: CardProps): Child {
  const { people, error, canSeeEverybody } = loadedPeople();
  const personId = state('');
  const permission = state<MailboxPermission>('send');
  const add = action(async (userName: string) => {
    await api.setMailboxMember(mailbox().id, personId(), permission());
    personId.set('');
    onChanged(`${userName} can use this mailbox now.`);
  });
  const others = derived(() => people().filter((person) => !mailbox().members?.some((member) => member.userId === person.id)));
  const hasOthers = derived(() => others().length > 0);
  const chosen = derived(() => others().find((person) => person.id === personId()));
  const nobodyLeft = () => (
    <p class="muted">
      {canSeeEverybody
        ? 'Everybody of this tenant can use it. Create more people on the Users page.'
        : 'An administrator can give it to other people.'}
    </p>
  );
  return () => {
    if (error() !== undefined) return <ErrorNotice error={error()} title="The people of this tenant could not be loaded" />;
    return (
      <Show when={hasOthers} otherwise={nobodyLeft}>
        {() => (
          <form
            class="form-grid"
            noValidate
            onSubmit={(e) => {
              e.preventDefault();
              const person = chosen();
              if (person) void add.run(person.userName);
            }}
          >
            <SelectField
              label="Person"
              value={() => chosen()?.id ?? ''}
              onChange={personId.set}
              choices={() => [
                { value: '', label: 'Choose a person' },
                ...others().map((person) => ({ value: person.id, label: person.userName })),
              ]}
            />
            <SelectField label="What they may do" value={permission} onChange={permission.set} choices={PERMISSIONS} />
            <div>
              <Button type="submit" busy={add.isBusy} disabled={() => !chosen()}>
                Add person
              </Button>
            </div>
            <Problem of={add.error} />
          </form>
        )}
      </Show>
    );
  };
}

function PeopleCard({ mailbox, onChanged }: CardProps) {
  const { id } = mailbox();
  const members = derived(() => mailbox().members ?? []);
  const change = action(async (member: MailboxMember, permission: MailboxPermission) => {
    await api.setMailboxMember(id, member.userId, permission);
    onChanged(`The access of ${member.userName} was changed.`);
  });
  const remove = action(async (member: MailboxMember) => {
    await api.removeMailboxMember(id, member.userId);
    onChanged(`${member.userName} can no longer open this mailbox.`);
  });
  const empty = () => <EmptyState title="Nobody can read this mailbox">Mail arrives, but no one can open it. Add a person.</EmptyState>;
  return (
    <Card title="People">
      <div class="stack">
        <Listed items={members} empty={empty}>
          {() => (
            <Table caption="People who use this mailbox" columns={['Person', 'What they may do', 'Actions']}>
              <Each of={members} by={(member) => member.userId}>
                {(member) => {
                  const { userName } = member();
                  return (
                    <tr>
                      <th scope="row">{userName}</th>
                      <td>
                        <select
                          value={() => member().permission}
                          aria-label={`What ${userName} may do`}
                          disabled={change.isBusy}
                          onChange={(e) => void change.run(member(), e.currentTarget.value as MailboxPermission)}
                        >
                          {PERMISSIONS.map(({ value, label }) => (
                            <option value={value}>{label}</option>
                          ))}
                        </select>
                      </td>
                      <td>
                        <Button
                          class="btn-small"
                          variant="danger"
                          disabled={remove.isBusy}
                          onClick={() => void remove.run(member())}
                          aria-label={`Remove ${userName}`}
                        >
                          Remove
                        </Button>
                      </td>
                    </tr>
                  );
                }}
              </Each>
            </Table>
          )}
        </Listed>
        <Problem of={() => change.error() ?? remove.error()} />
        <AddPerson mailbox={mailbox} onChanged={onChanged} />
      </div>
    </Card>
  );
}

function AliasesCard({ mailbox, onChanged }: CardProps) {
  const { id, address: mainAddress } = mailbox();
  const address = state('');
  const aliases = derived(() => mailbox().aliases ?? []);
  const hasAliases = derived(() => aliases().length > 0);
  const add = action(async () => {
    const added = address().trim().toLowerCase();
    await api.addMailboxAlias(id, added);
    address.set('');
    onChanged(`Mail to ${added} arrives here now.`);
  });
  const remove = action(async (alias: string) => {
    await api.removeMailboxAlias(id, alias);
    onChanged(`${alias} was removed.`);
  });
  const addressError = derived(() => fieldErrors(add.error()).address);
  return (
    <Card title="Other addresses">
      <div class="stack">
        <p class="muted">Mail to these addresses arrives in the same mailbox, and people can write from them.</p>
        <Show when={hasAliases}>
          {() => (
            <ul class="plain-list">
              <Each of={aliases} by={(alias) => alias}>
                {(alias) => (
                  <li class="row between">
                    <code>{alias()}</code>
                    <Button
                      class="btn-small"
                      variant="danger"
                      disabled={remove.isBusy}
                      onClick={() => void remove.run(alias())}
                      aria-label={`Remove ${alias()}`}
                    >
                      Remove
                    </Button>
                  </li>
                )}
              </Each>
            </ul>
          )}
        </Show>
        <form
          class="form-grid"
          noValidate
          onSubmit={(e) => {
            e.preventDefault();
            void add.run();
          }}
        >
          <TextField
            label="Address"
            value={address}
            onInput={address.set}
            error={addressError}
            placeholder={`hello@${mainAddress.split('@')[1]}`}
            autocomplete="off"
            autocapitalize="none"
            spellcheck={false}
          />
          <div>
            <Button type="submit" busy={add.isBusy} disabled={() => !address().trim()}>
              Add address
            </Button>
          </div>
        </form>
        <Problem of={() => (addressError() ? remove.error() : (add.error() ?? remove.error()))} />
      </div>
    </Card>
  );
}

function StatusCard({ mailbox, onChanged }: CardProps) {
  const { id } = mailbox();
  const deleting = state<Mailbox | null>(null);
  const isActive = derived(() => mailbox().status === 'active');
  const toggle = action(async () => {
    const wasActive = isActive();
    await api.updateMailbox(id, { status: wasActive ? 'suspended' : 'active' });
    onChanged(wasActive ? 'The mailbox is suspended.' : 'The mailbox is active again.');
  });
  return (
    <Card title="Suspend or delete">
      <div class="stack">
        <p class="muted">A suspended mailbox sends nothing, and servers that bring mail are asked to come back later; its mail is kept. A deleted one can be restored for 30 days, and is then removed for good.</p>
        <Problem of={toggle.error} />
        <div class="row">
          <Button busy={toggle.isBusy} onClick={() => void toggle.run()}>
            {() => (isActive() ? 'Suspend mailbox' : 'Activate mailbox')}
          </Button>
          <Button variant="danger" onClick={() => deleting.set(mailbox())}>
            Delete mailbox
          </Button>
        </div>
      </div>
      <Confirmation
        about={deleting}
        title={({ address }) => `Delete ${address}?`}
        confirmLabel="Delete mailbox"
        act={() => api.deleteMailbox(id)}
        onDone={() => onChanged('The mailbox was deleted. It can be restored for 30 days.')}
      >
        {() => <p>Nobody can open it any more and mail to its addresses is refused. You can restore it for 30 days.</p>}
      </Confirmation>
    </Card>
  );
}

function DeletedNotice({ mailbox, onChanged }: CardProps) {
  const restore = action(async () => {
    await api.restoreMailbox(mailbox().id);
    onChanged('The mailbox was restored.');
  });
  return (
    <Notice tone="warn" title="This mailbox is deleted">
      <p>Deleted on {() => formatDateTime(mailbox().deletedAt)}. Its mail and addresses are kept for 30 days.</p>
      <Problem of={restore.error} />
      <Button busy={restore.isBusy} onClick={() => void restore.run()}>
        Restore mailbox
      </Button>
    </Notice>
  );
}

function Facts({ mailbox }: { mailbox: Mailbox }) {
  const { id, status, createdAt, externalId } = mailbox;
  const items: [string, Child][] = [
    ['Status', <MailboxStatusChip status={status} />],
    ['Created', formatDateTime(createdAt)],
    ['Id', <code>{id}</code>],
  ];
  if (externalId) items.push(['External id', <code>{externalId}</code>]);
  return <KeyValue items={items} />;
}

export default function MailboxDetail({ id }: { id: string }) {
  const { me } = useApp();
  const known = loaded(() => api.mailbox(id));
  const message = state('');
  pageTitle(() => known.data()?.address ?? 'Mailbox');
  const onChanged = (text: string) => {
    message.set(text);
    known.reload();
  };
  const waiting = () => () =>
    known.error() === undefined ? <Loading /> : <ErrorNotice error={known.error()} onRetry={known.reload} />;
  return (
    <Show when={known.data} otherwise={waiting}>
      {(mailbox) => {
        const isDeleted = derived(() => mailbox().status === 'deleted');
        const isMine = derived(() => mailbox().members?.some((member) => member.userId === me()?.userId) ?? false);
        const shared = { mailbox, onChanged };
        return (
          <>
            <PageHeader
              title={() => mailbox().address}
              subtitle={<a href="/mailboxes">All mailboxes</a>}
              actions={() =>
                isMine() &&
                !isDeleted() && (
                  <a class="btn" href={`/mail/${id}/inbox`}>
                    Open the mail
                  </a>
                )
              }
            />
            {() => message() && <Notice tone="ok">{message()}</Notice>}
            <Problem of={known.error} onRetry={known.reload} />
            <Card title="Mailbox">{() => <Facts mailbox={mailbox()} />}</Card>
            {() =>
              isDeleted() ? (
                <DeletedNotice {...shared} />
              ) : (
                <>
                  <PeopleCard {...shared} />
                  <AliasesCard {...shared} />
                  <SettingsCard {...shared} />
                  <StatusCard {...shared} />
                </>
              )
            }
          </>
        );
      }}
    </Show>
  );
}
