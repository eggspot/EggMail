import { useState } from 'preact/hooks';
import { useLocation } from 'preact-iso';
import { api } from '../api/endpoints';
import { fieldErrors } from '../api/errorMessages';
import type { Domain, Mailbox, MailboxPermission, MailboxStatus } from '../api/types';
import { QuotaField } from '../components/QuotaField';
import { SelectField } from '../components/SelectField';
import { Button, Card, EmptyState, ErrorNotice, LoadMore, Loading, Notice, PageHeader, StatusChip, TextField } from '../components/ui';
import { formatBytes, formatDateTime } from '../lib/format';
import { useAction, useApi, useDocumentTitle, usePages } from '../lib/hooks';
import { PERMISSIONS, localPartProblem } from '../lib/mailboxes';
import { usePeople } from '../lib/people';
import { readQuota } from '../lib/quota';

const NOBODY = '';
const PERSON_FIELDS = ['members', 'members[0].userId', 'members[0].permission'];
const SHOWN_FIELDS = ['address', 'displayName', 'quotaBytes', ...PERSON_FIELDS];

export function MailboxStatusChip({ status }: { status: MailboxStatus }) {
  return <StatusChip status={status === 'suspended' ? 'deferred' : status} label={status} />;
}

function CreateMailbox({ domains, onCreated }: { domains: Domain[]; onCreated: (mailbox: Mailbox) => void }) {
  const { people, error: peopleError, canSeeEverybody } = usePeople();
  const [name, setName] = useState('');
  const [domain, setDomain] = useState(domains[0].name);
  const [displayName, setDisplayName] = useState('');
  const [quota, setQuota] = useState('');
  const [personId, setPersonId] = useState(NOBODY);
  const [permission, setPermission] = useState<MailboxPermission>('manage');
  const [found, setFound] = useState<Record<string, string>>({});
  const create = useAction(() => {
    const { bytes } = readQuota(quota);
    return api.createMailbox({
      address: `${name.trim()}@${domain}`,
      ...(displayName.trim() ? { displayName: displayName.trim() } : {}),
      ...(bytes ? { quotaBytes: bytes } : {}),
      ...(personId ? { members: [{ userId: personId, permission }] } : {}),
    });
  });
  const refused = fieldErrors(create.error);
  const errors = { ...refused, ...found };
  const isExplained = Object.keys(refused).some((field) => SHOWN_FIELDS.includes(field));

  const submit = async (e: Event) => {
    e.preventDefault();
    const problems: Record<string, string> = {};
    const nameProblem = localPartProblem(name.trim());
    if (nameProblem) problems.address = nameProblem;
    const { problem } = readQuota(quota);
    if (problem) problems.quotaBytes = problem;
    setFound(problems);
    if (Object.keys(problems).length) return;
    const created = await create.run();
    if (created) onCreated(created);
  };

  return (
    <Card title="Create a mailbox">
      <form class="stack" onSubmit={submit} noValidate>
        <div class="form-grid">
          <TextField label="Name before the @" value={name} onInput={setName} error={errors.address} autocomplete="off" autocapitalize="none" spellcheck={false} placeholder="anna" maxLength={64} />
          <SelectField label="Domain" value={domain} onChange={setDomain} choices={domains.map((one) => ({ value: one.name, label: one.name }))} />
          <TextField label="Display name (optional)" value={displayName} onInput={setDisplayName} error={errors.displayName} hint="Shown to the people who receive mail from it." maxLength={200} autocomplete="off" />
          <QuotaField value={quota} onInput={setQuota} error={errors.quotaBytes} hint="Empty: the server's default." />
          <SelectField
            label="Person who uses it"
            value={personId}
            onChange={setPersonId}
            error={PERSON_FIELDS.map((field) => errors[field]).find(Boolean)}
            hint={canSeeEverybody ? 'Add more people afterwards.' : 'An administrator can give it to other people.'}
            choices={[{ value: NOBODY, label: 'Nobody yet' }, ...people.map((person) => ({ value: person.id, label: canSeeEverybody ? person.userName : `Me (${person.userName})` }))]}
          />
          {personId !== NOBODY && <SelectField label="What they may do" value={permission} onChange={setPermission} choices={PERMISSIONS} />}
        </div>
        {peopleError !== undefined && <ErrorNotice error={peopleError} title="The people of this tenant could not be loaded" />}
        {create.error !== undefined && !isExplained && <ErrorNotice error={create.error} />}
        <div>
          <Button type="submit" variant="primary" busy={create.busy}>
            Create mailbox
          </Button>
        </div>
      </form>
    </Card>
  );
}

function MailboxTable({ mailboxes }: { mailboxes: Mailbox[] }) {
  return (
    <div class="table-wrap">
      <table>
        <caption class="sr-only">Mailboxes</caption>
        <thead>
          <tr>
            <th scope="col">Address</th>
            <th scope="col">Name</th>
            <th scope="col">Status</th>
            <th scope="col" class="num">
              Limit
            </th>
            <th scope="col">Created</th>
          </tr>
        </thead>
        <tbody>
          {mailboxes.map((mailbox) => (
            <tr key={mailbox.id}>
              <th scope="row">
                <a href={`/mailboxes/${mailbox.id}`}>{mailbox.address}</a>
              </th>
              <td>{mailbox.displayName}</td>
              <td>
                <MailboxStatusChip status={mailbox.status} />
              </td>
              <td class="num">{mailbox.quotaBytes === null ? 'Default' : formatBytes(mailbox.quotaBytes)}</td>
              <td>{formatDateTime(mailbox.createdAt)}</td>
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}

type Shown = 'in-use' | MailboxStatus;

export default function Mailboxes(_props: Record<string, unknown>) {
  useDocumentTitle('Mailboxes');
  const { route } = useLocation();
  const domains = useApi(() => api.domains(), []);
  const [domainId, setDomainId] = useState('');
  const [shown, setShown] = useState<Shown>('in-use');
  const list = usePages((cursor) => api.mailboxes({ domainId: domainId || undefined, status: shown === 'in-use' ? undefined : shown, cursor }), [domainId, shown]);
  const isFiltered = domainId !== '' || shown !== 'in-use';

  return (
    <>
      <PageHeader title="Mailboxes" subtitle="Addresses that people read and write mail with, in the webmail or a mail app." />
      {domains.error !== undefined && <ErrorNotice error={domains.error} onRetry={domains.reload} />}
      <Card title="All mailboxes">
        <div class="form-grid">
          <SelectField
            label="Domain shown"
            value={domainId}
            onChange={setDomainId}
            choices={[{ value: '', label: 'All domains' }, ...(domains.data ?? []).map((domain) => ({ value: domain.id, label: domain.name }))]}
          />
          <SelectField
            label="Status shown"
            value={shown}
            onChange={setShown}
            choices={[
              { value: 'in-use', label: 'All except deleted' },
              { value: 'active', label: 'Active' },
              { value: 'suspended', label: 'Suspended' },
              { value: 'deleted', label: 'Deleted' },
            ]}
          />
        </div>
        {list.loading && !list.items && <Loading />}
        {list.error !== undefined && <ErrorNotice error={list.error} onRetry={list.reload} />}
        {list.items?.length === 0 && (
          <EmptyState title={isFiltered ? 'No mailbox matches' : 'No mailboxes yet'}>{isFiltered ? 'Change the filters above.' : 'Create the first one below.'}</EmptyState>
        )}
        {!!list.items?.length && <MailboxTable mailboxes={list.items} />}
        {list.more.error !== undefined && <ErrorNotice error={list.more.error} />}
        <LoadMore hasMore={list.hasMore} busy={list.more.busy} onClick={() => void list.more.run()} />
      </Card>
      {domains.data?.length === 0 && (
        <Notice title="Add a domain first">
          A mailbox needs a domain of this tenant. <a href="/domains">Open the domains page</a>.
        </Notice>
      )}
      {!!domains.data?.length && <CreateMailbox domains={domains.data} onCreated={(mailbox) => route(`/mailboxes/${mailbox.id}`)} />}
    </>
  );
}
