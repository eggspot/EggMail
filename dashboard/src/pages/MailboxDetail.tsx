import type { ComponentChildren } from 'preact';
import { useState } from 'preact/hooks';
import { api } from '../api/endpoints';
import { fieldErrors } from '../api/errorMessages';
import type { Mailbox, MailboxMember, MailboxPatch, MailboxPermission } from '../api/types';
import { QuotaField } from '../components/QuotaField';
import { SelectField } from '../components/SelectField';
import { Button, Card, ConfirmDialog, EmptyState, ErrorNotice, KeyValue, Loading, Notice, PageHeader, TextField } from '../components/ui';
import { formatDateTime } from '../lib/format';
import { useAction, useApi, useDocumentTitle } from '../lib/hooks';
import { PERMISSIONS, dailyLimitProblem } from '../lib/mailboxes';
import { usePeople } from '../lib/people';
import { quotaText, readQuota } from '../lib/quota';
import { useApp } from '../state/app';
import { MailboxStatusChip } from './Mailboxes';

type OnChanged = (message: string) => void;

const limitText = (limit: number | null) => (limit === null ? '' : String(limit));

function SettingsCard({ mailbox, onChanged }: { mailbox: Mailbox; onChanged: OnChanged }) {
  const [displayName, setDisplayName] = useState(mailbox.displayName);
  const [quota, setQuota] = useState(quotaText(mailbox.quotaBytes));
  const [dailyLimit, setDailyLimit] = useState(limitText(mailbox.dailySendLimit));
  const [found, setFound] = useState<Record<string, string>>({});
  const save = useAction(async (patch: MailboxPatch) => {
    await api.updateMailbox(mailbox.id, patch);
    onChanged('The settings were saved.');
  });
  const errors = { ...fieldErrors(save.error), ...found };
  const patch: MailboxPatch = {};
  if (displayName.trim() !== mailbox.displayName) patch.displayName = displayName.trim() || null;
  if (quota.trim() !== quotaText(mailbox.quotaBytes)) patch.quotaBytes = readQuota(quota).bytes ?? null;
  if (dailyLimit.trim() !== limitText(mailbox.dailySendLimit)) patch.dailySendLimit = dailyLimit.trim() ? Number(dailyLimit) : null;

  const submit = (e: Event) => {
    e.preventDefault();
    const problems: Record<string, string> = {};
    const quotaProblem = readQuota(quota).problem;
    if (quotaProblem) problems.quotaBytes = quotaProblem;
    const limitProblem = dailyLimitProblem(dailyLimit);
    if (limitProblem) problems.dailySendLimit = limitProblem;
    setFound(problems);
    if (!Object.keys(problems).length) void save.run(patch);
  };

  return (
    <Card title="Settings">
      <form class="stack" onSubmit={submit} noValidate>
        <div class="form-grid">
          <TextField label="Display name" value={displayName} onInput={setDisplayName} error={errors.displayName} maxLength={200} autocomplete="off" />
          <QuotaField value={quota} onInput={setQuota} error={errors.quotaBytes} hint="Empty: the server's default. Only an administrator can set more than that." />
          <TextField
            label="Messages it may send a day (optional)"
            value={dailyLimit}
            onInput={setDailyLimit}
            error={errors.dailySendLimit}
            inputMode="numeric"
            autocomplete="off"
            hint="Empty: the server's default. 0: it may not send."
          />
        </div>
        {save.error !== undefined && !Object.keys(errors).length && <ErrorNotice error={save.error} />}
        <div>
          <Button type="submit" variant="primary" busy={save.busy} disabled={!Object.keys(patch).length}>
            Save
          </Button>
        </div>
      </form>
    </Card>
  );
}

function AddPerson({ mailbox, onAdded }: { mailbox: Mailbox; onAdded: OnChanged }) {
  const { people, error, canSeeEverybody } = usePeople();
  const [personId, setPersonId] = useState('');
  const [permission, setPermission] = useState<MailboxPermission>('send');
  const add = useAction(async (userName: string) => {
    await api.setMailboxMember(mailbox.id, personId, permission);
    setPersonId('');
    onAdded(`${userName} can use this mailbox now.`);
  });
  const others = people.filter((person) => !mailbox.members?.some((member) => member.userId === person.id));
  const chosen = others.find((person) => person.id === personId);
  if (error !== undefined) return <ErrorNotice error={error} title="The people of this tenant could not be loaded" />;
  if (!others.length) {
    return <p class="muted">{canSeeEverybody ? 'Everybody of this tenant can use it. Create more people on the Users page.' : 'An administrator can give it to other people.'}</p>;
  }
  return (
    <form
      class="form-grid"
      noValidate
      onSubmit={(e) => {
        e.preventDefault();
        if (chosen) void add.run(chosen.userName);
      }}
    >
      <SelectField label="Person" value={chosen?.id ?? ''} onChange={setPersonId} choices={[{ value: '', label: 'Choose a person' }, ...others.map((person) => ({ value: person.id, label: person.userName }))]} />
      <SelectField label="What they may do" value={permission} onChange={setPermission} choices={PERMISSIONS} />
      <div>
        <Button type="submit" busy={add.busy} disabled={!chosen}>
          Add person
        </Button>
      </div>
      {add.error !== undefined && <ErrorNotice error={add.error} />}
    </form>
  );
}

function PeopleCard({ mailbox, onChanged }: { mailbox: Mailbox; onChanged: OnChanged }) {
  const members = mailbox.members ?? [];
  const change = useAction(async (member: MailboxMember, permission: MailboxPermission) => {
    await api.setMailboxMember(mailbox.id, member.userId, permission);
    onChanged(`The access of ${member.userName} was changed.`);
  });
  const remove = useAction(async (member: MailboxMember) => {
    await api.removeMailboxMember(mailbox.id, member.userId);
    onChanged(`${member.userName} can no longer open this mailbox.`);
  });
  const error = change.error ?? remove.error;
  return (
    <Card title="People">
      <div class="stack">
        {members.length === 0 && <EmptyState title="Nobody can read this mailbox">Mail arrives, but no one can open it. Add a person.</EmptyState>}
        {members.length > 0 && (
          <div class="table-wrap">
            <table>
              <caption class="sr-only">People who use this mailbox</caption>
              <thead>
                <tr>
                  <th scope="col">Person</th>
                  <th scope="col">What they may do</th>
                  <th scope="col">Actions</th>
                </tr>
              </thead>
              <tbody>
                {members.map((member) => (
                  <tr key={member.userId}>
                    <th scope="row">{member.userName}</th>
                    <td>
                      <select value={member.permission} aria-label={`What ${member.userName} may do`} disabled={change.busy} onChange={(e) => void change.run(member, e.currentTarget.value as MailboxPermission)}>
                        {PERMISSIONS.map(({ value, label }) => (
                          <option key={value} value={value}>
                            {label}
                          </option>
                        ))}
                      </select>
                    </td>
                    <td>
                      <Button class="btn-small" variant="danger" disabled={remove.busy} onClick={() => void remove.run(member)} aria-label={`Remove ${member.userName}`}>
                        Remove
                      </Button>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
        {error !== undefined && <ErrorNotice error={error} />}
        <AddPerson mailbox={mailbox} onAdded={onChanged} />
      </div>
    </Card>
  );
}

function AliasesCard({ mailbox, onChanged }: { mailbox: Mailbox; onChanged: OnChanged }) {
  const [address, setAddress] = useState('');
  const aliases = mailbox.aliases ?? [];
  const add = useAction(async () => {
    const added = address.trim().toLowerCase();
    await api.addMailboxAlias(mailbox.id, added);
    setAddress('');
    onChanged(`Mail to ${added} arrives here now.`);
  });
  const remove = useAction(async (alias: string) => {
    await api.removeMailboxAlias(mailbox.id, alias);
    onChanged(`${alias} was removed.`);
  });
  const addressError = fieldErrors(add.error).address;
  const error = addressError ? remove.error : (add.error ?? remove.error);
  return (
    <Card title="Other addresses">
      <div class="stack">
        <p class="muted">Mail to these addresses arrives in the same mailbox, and people can write from them.</p>
        {aliases.length > 0 && (
          <ul class="plain-list">
            {aliases.map((alias) => (
              <li key={alias} class="row between">
                <code>{alias}</code>
                <Button class="btn-small" variant="danger" disabled={remove.busy} onClick={() => void remove.run(alias)} aria-label={`Remove ${alias}`}>
                  Remove
                </Button>
              </li>
            ))}
          </ul>
        )}
        <form
          class="form-grid"
          noValidate
          onSubmit={(e) => {
            e.preventDefault();
            void add.run();
          }}
        >
          <TextField label="Address" value={address} onInput={setAddress} error={addressError} placeholder={`hello@${mailbox.address.split('@')[1]}`} autocomplete="off" autocapitalize="none" spellcheck={false} />
          <div>
            <Button type="submit" busy={add.busy} disabled={!address.trim()}>
              Add address
            </Button>
          </div>
        </form>
        {error !== undefined && <ErrorNotice error={error} />}
      </div>
    </Card>
  );
}

function StatusCard({ mailbox, onChanged }: { mailbox: Mailbox; onChanged: OnChanged }) {
  const [isDeleting, setIsDeleting] = useState(false);
  const isActive = mailbox.status === 'active';
  const toggle = useAction(async () => {
    await api.updateMailbox(mailbox.id, { status: isActive ? 'suspended' : 'active' });
    onChanged(isActive ? 'The mailbox is suspended.' : 'The mailbox is active again.');
  });
  const remove = useAction(async () => {
    await api.deleteMailbox(mailbox.id);
    setIsDeleting(false);
    onChanged('The mailbox was deleted. It can be restored for 30 days.');
  });
  return (
    <Card title="Suspend or delete">
      <div class="stack">
        <p class="muted">A suspended mailbox sends nothing, and servers that bring mail are asked to come back later; its mail is kept. A deleted one can be restored for 30 days, and is then removed for good.</p>
        {toggle.error !== undefined && <ErrorNotice error={toggle.error} />}
        <div class="row">
          <Button busy={toggle.busy} onClick={() => void toggle.run()}>
            {isActive ? 'Suspend mailbox' : 'Activate mailbox'}
          </Button>
          <Button variant="danger" onClick={() => setIsDeleting(true)}>
            Delete mailbox
          </Button>
        </div>
      </div>
      {isDeleting && (
        <ConfirmDialog
          title={`Delete ${mailbox.address}?`}
          confirmLabel="Delete mailbox"
          busy={remove.busy}
          error={remove.error}
          onCancel={() => {
            setIsDeleting(false);
            remove.clearError();
          }}
          onConfirm={() => void remove.run()}
        >
          <p>Nobody can open it any more and mail to its addresses is refused. You can restore it for 30 days.</p>
        </ConfirmDialog>
      )}
    </Card>
  );
}

function DeletedNotice({ mailbox, onChanged }: { mailbox: Mailbox; onChanged: OnChanged }) {
  const restore = useAction(async () => {
    await api.restoreMailbox(mailbox.id);
    onChanged('The mailbox was restored.');
  });
  return (
    <Notice tone="warn" title="This mailbox is deleted">
      <p>Deleted on {formatDateTime(mailbox.deletedAt)}. Its mail and addresses are kept for 30 days.</p>
      {restore.error !== undefined && <ErrorNotice error={restore.error} />}
      <Button busy={restore.busy} onClick={() => void restore.run()}>
        Restore mailbox
      </Button>
    </Notice>
  );
}

export default function MailboxDetail({ id = '' }: { id?: string }) {
  const { me } = useApp();
  const { data: mailbox, error, reload } = useApi(() => api.mailbox(id), [id]);
  const [message, setMessage] = useState('');
  useDocumentTitle(mailbox?.address ?? 'Mailbox');
  const onChanged = (text: string) => {
    setMessage(text);
    reload();
  };
  const back = <a href="/mailboxes">All mailboxes</a>;
  if (!mailbox) return error === undefined ? <Loading /> : <ErrorNotice error={error} onRetry={reload} />;
  const isMine = mailbox.members?.some((member) => member.userId === me?.userId) ?? false;
  const shared = { mailbox, onChanged };
  return (
    <>
      <PageHeader title={mailbox.address} subtitle={back} actions={isMine && mailbox.status !== 'deleted' && <a class="btn" href={`/mail/${mailbox.id}/inbox`}>Open the mail</a>} />
      {message && <Notice tone="ok">{message}</Notice>}
      {error !== undefined && <ErrorNotice error={error} onRetry={reload} />}
      <Card title="Mailbox">
        <KeyValue
          items={[
            ['Status', <MailboxStatusChip key="status" status={mailbox.status} />],
            ['Created', formatDateTime(mailbox.createdAt)],
            ['Id', <code key="id">{mailbox.id}</code>],
            ...(mailbox.externalId ? [['External id', <code key="external">{mailbox.externalId}</code>] as [string, ComponentChildren]] : []),
          ]}
        />
      </Card>
      {mailbox.status === 'deleted' ? (
        <DeletedNotice {...shared} />
      ) : (
        <>
          <PeopleCard {...shared} />
          <AliasesCard {...shared} />
          <SettingsCard key={`${mailbox.displayName}/${mailbox.quotaBytes}/${mailbox.dailySendLimit}`} {...shared} />
          <StatusCard {...shared} />
        </>
      )}
    </>
  );
}
