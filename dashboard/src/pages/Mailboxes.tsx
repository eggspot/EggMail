import { Each, Show, action, derived, loaded, state, useLocation } from 'eggmail-ui';
import { api } from '../api/endpoints';
import { fieldErrors } from '../api/errorMessages';
import type { Domain, Mailbox, MailboxPermission, MailboxStatus } from '../api/types';
import { QuotaField } from '../components/QuotaField';
import { SelectField } from '../components/SelectField';
import { Button, Card, EmptyState, Notice, PageHeader, PagedList, Problem, StatusChip, Table, TextField, numeric } from '../components/ui';
import { formatBytes, formatDateTime } from '../lib/format';
import { loadedPages, pageTitle } from '../lib/hooks';
import { PERMISSIONS, localPartProblem } from '../lib/mailboxes';
import { loadedPeople } from '../lib/people';
import { readQuota } from '../lib/quota';

const NOBODY = '';
const PERSON_FIELDS = ['members', 'members[0].userId', 'members[0].permission'];
const SHOWN_FIELDS = ['address', 'displayName', 'quotaBytes', ...PERSON_FIELDS];

export function MailboxStatusChip({ status }: { status: MailboxStatus }) {
  return <StatusChip status={status === 'suspended' ? 'deferred' : status} label={status} />;
}

function CreateMailbox({ domains, onCreated }: { domains: Domain[]; onCreated: (mailbox: Mailbox) => void }) {
  const { people, error: peopleError, canSeeEverybody } = loadedPeople();
  const name = state('');
  const domain = state(domains[0]?.name ?? '');
  const displayName = state('');
  const quota = state('');
  const personId = state(NOBODY);
  const permission = state<MailboxPermission>('manage');
  const found = state<Record<string, string>>({});
  const create = action(() => {
    const { bytes } = readQuota(quota());
    const shownName = displayName().trim();
    return api.createMailbox({
      address: `${name().trim()}@${domain()}`,
      ...(shownName ? { displayName: shownName } : {}),
      ...(bytes ? { quotaBytes: bytes } : {}),
      ...(personId() ? { members: [{ userId: personId(), permission: permission() }] } : {}),
    });
  });
  const refused = derived(() => fieldErrors(create.error()));
  const errorOf = (field: string) => found()[field] ?? refused()[field];
  const isExplained = derived(() => Object.keys(refused()).some((field) => SHOWN_FIELDS.includes(field)));
  const hasPerson = derived(() => personId() !== NOBODY);

  const submit = async (e: Event) => {
    e.preventDefault();
    const problems: Record<string, string> = {};
    const nameProblem = localPartProblem(name().trim());
    if (nameProblem) problems.address = nameProblem;
    const { problem } = readQuota(quota());
    if (problem) problems.quotaBytes = problem;
    found.set(problems);
    if (Object.keys(problems).length) return;
    const created = await create.run();
    if (created) onCreated(created);
  };
  const choices = () => [
    { value: NOBODY, label: 'Nobody yet' },
    ...people().map((person) => ({ value: person.id, label: canSeeEverybody ? person.userName : `Me (${person.userName})` })),
  ];

  return (
    <Card title="Create a mailbox">
      <form class="stack" onSubmit={submit} noValidate>
        <div class="form-grid">
          <TextField
            label="Name before the @"
            value={name}
            onInput={name.set}
            error={() => errorOf('address')}
            autocomplete="off"
            autocapitalize="none"
            spellcheck={false}
            placeholder="anna"
            maxLength={64}
          />
          <SelectField label="Domain" value={domain} onChange={domain.set} choices={domains.map((one) => ({ value: one.name, label: one.name }))} />
          <TextField
            label="Display name (optional)"
            value={displayName}
            onInput={displayName.set}
            error={() => errorOf('displayName')}
            hint="Shown to the people who receive mail from it."
            maxLength={200}
            autocomplete="off"
          />
          <QuotaField value={quota} onInput={quota.set} error={() => errorOf('quotaBytes')} hint="Empty: the server's default." />
          <SelectField
            label="Person who uses it"
            value={personId}
            onChange={personId.set}
            error={() => PERSON_FIELDS.map(errorOf).find(Boolean)}
            hint={canSeeEverybody ? 'Add more people afterwards.' : 'An administrator can give it to other people.'}
            choices={choices}
          />
          <Show when={hasPerson}>
            {() => <SelectField label="What they may do" value={permission} onChange={permission.set} choices={PERMISSIONS} />}
          </Show>
        </div>
        <Problem of={peopleError} title="The people of this tenant could not be loaded" />
        <Problem of={() => (isExplained() ? undefined : create.error())} />
        <div>
          <Button type="submit" variant="primary" busy={create.isBusy}>
            Create mailbox
          </Button>
        </div>
      </form>
    </Card>
  );
}

function MailboxRow({ mailbox }: { mailbox: Mailbox }) {
  return (
    <tr>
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
  );
}

type Shown = 'in-use' | MailboxStatus;

export default function Mailboxes() {
  pageTitle('Mailboxes');
  const { route } = useLocation();
  const domains = loaded(() => api.domains());
  const domainId = state('');
  const shown = state<Shown>('in-use');
  const list = loadedPages((cursor) =>
    api.mailboxes({ domainId: domainId() || undefined, status: statusOf(shown()), cursor }),
  );
  const isFiltered = derived(() => domainId() !== '' || shown() !== 'in-use');
  const empty = () => () => (
    <EmptyState title={isFiltered() ? 'No mailbox matches' : 'No mailboxes yet'}>
      {isFiltered() ? 'Change the filters above.' : 'Create the first one below.'}
    </EmptyState>
  );

  return (
    <>
      <PageHeader title="Mailboxes" subtitle="Addresses that people read and write mail with, in the webmail or a mail app." />
      <Problem of={domains.error} onRetry={domains.reload} />
      <Card title="All mailboxes">
        <div class="form-grid">
          <SelectField
            label="Domain shown"
            value={domainId}
            onChange={domainId.set}
            choices={() => [
              { value: '', label: 'All domains' },
              ...(domains.data() ?? []).map((domain) => ({ value: domain.id, label: domain.name })),
            ]}
          />
          <SelectField
            label="Status shown"
            value={shown}
            onChange={shown.set}
            choices={[
              { value: 'in-use', label: 'All except deleted' },
              { value: 'active', label: 'Active' },
              { value: 'suspended', label: 'Suspended' },
              { value: 'deleted', label: 'Deleted' },
            ]}
          />
        </div>
        <PagedList of={list} empty={empty}>
          {(items) => (
            <Table caption="Mailboxes" columns={['Address', 'Name', 'Status', numeric('Limit'), 'Created']}>
              <Each of={items} by={(mailbox) => mailbox.id}>
                {(mailbox) => () => <MailboxRow mailbox={mailbox()} />}
              </Each>
            </Table>
          )}
        </PagedList>
      </Card>
      {() => {
        const known = domains.data();
        if (!known) return null;
        if (!known.length) return <DomainNeeded />;
        return <CreateMailbox domains={known} onCreated={(mailbox) => route(`/mailboxes/${mailbox.id}`)} />;
      }}
    </>
  );
}

function statusOf(shown: Shown): MailboxStatus | undefined {
  return shown === 'in-use' ? undefined : shown;
}

function DomainNeeded() {
  return (
    <Notice title="Add a domain first">
      A mailbox needs a domain of this tenant. <a href="/domains">Open the domains page</a>.
    </Notice>
  );
}
