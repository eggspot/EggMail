import { Each, Show, action, derived, loaded, state } from 'eggmail-ui';
import type { Live } from 'eggmail-ui';
import { company } from '../../api/company';
import { SCOPE_NAMES } from '../../api/companyTypes';
import type { CompanyPerson, CompanyRole, Scope } from '../../api/companyTypes';
import { api } from '../../api/endpoints';
import { fieldErrors } from '../../api/errorMessages';
import { QuotaField } from '../../components/QuotaField';
import { SelectField } from '../../components/SelectField';
import {
  ACTIONS,
  Button,
  Card,
  CheckField,
  Chip,
  Confirmation,
  Dialog,
  DoneNote,
  EmptyState,
  Listed,
  OneTimeSecret,
  PageHeader,
  Problem,
  StatusChip,
  Table,
  TextField,
  WhenLoaded,
} from '../../components/ui';
import { pageTitle } from '../../lib/hooks';
import { localPartProblem } from '../../lib/mailboxes';
import { readQuota } from '../../lib/quota';
import { hasScope } from '../../lib/scopes';
import { useApp } from '../../state/app';
import { AddSeveralPeople } from './AddSeveralPeople';

type Rights = 'member' | 'all' | 'some';

const RIGHTS: { value: Rights; label: string }[] = [
  { value: 'member', label: 'Reads and writes mail only' },
  { value: 'all', label: 'Administrator with every right' },
  { value: 'some', label: 'Administrator with some rights' },
];
const SCOPES = Object.keys(SCOPE_NAMES) as Scope[];
const CREATE_FIELDS = ['name', 'userName', 'role', 'scopes', 'mailbox', 'mailbox.address', 'mailbox.quotaBytes', 'address', 'quotaBytes'];

const rightsOf = ({ role, scopes }: Pick<CompanyPerson, 'role' | 'scopes'>): Rights =>
  role === 'member' ? 'member' : scopes ? 'some' : 'all';
const roleOf = (rights: Rights): CompanyRole => (rights === 'member' ? 'member' : 'tenant');

function RightsFields({ rights, onRights, scopes, onScopes, errorOf }: {
  rights: Live<Rights>;
  onRights: (rights: Rights) => void;
  scopes: Live<Scope[]>;
  onScopes: (scopes: Scope[]) => void;
  errorOf: (field: string) => string | undefined;
}) {
  const choosesScopes = derived(() => rights() === 'some');
  const toggle = (scope: Scope, isOn: boolean) =>
    onScopes(isOn ? [...scopes(), scope] : scopes().filter((other) => other !== scope));
  return (
    <>
      <SelectField label="What they may do" value={rights} onChange={onRights} choices={RIGHTS} error={() => errorOf('role')} />
      <Show when={choosesScopes}>
        {() => (
          <fieldset>
            <legend>Rights</legend>
            <div class="stack">
              {SCOPES.map((scope) => (
                <CheckField label={SCOPE_NAMES[scope]} checked={() => scopes().includes(scope)} onChange={(isOn) => toggle(scope, isOn)} />
              ))}
            </div>
            {() => errorOf('scopes') && <div class="error-text">{errorOf('scopes')}</div>}
          </fieldset>
        )}
      </Show>
    </>
  );
}

function AddPerson({ onAdded }: { onAdded: (person: CompanyPerson) => void }) {
  const domains = loaded(() => api.domains());
  const { me } = useApp();
  const canAddMailbox = hasScope(me(), 'mailboxes');
  const name = state('');
  const hasMailbox = state(canAddMailbox);
  const mailName = state('');
  const domain = state('');
  const userName = state('');
  const quota = state('');
  const rights = state<Rights>('member');
  const scopes = state<Scope[]>([]);
  const found = state<Record<string, string>>({});
  const chosenDomain = derived(() => domain() || domains.data()?.[0]?.name || '');
  const add = action(() => {
    const { bytes } = readQuota(quota());
    const address = `${mailName().trim()}@${chosenDomain()}`;
    return company.createPerson({
      ...(name().trim() ? { name: name().trim() } : {}),
      userName: hasMailbox() && !userName().trim() ? address : userName().trim(),
      role: roleOf(rights()),
      ...(rights() === 'some' ? { scopes: scopes() } : {}),
      ...(hasMailbox() ? { mailbox: { address, ...(bytes ? { quotaBytes: bytes } : {}) } } : {}),
    });
  });
  const refused = derived(() => fieldErrors(add.error()));
  const errorOf = (...fields: string[]) => fields.map((field) => found()[field] ?? refused()[field]).find(Boolean);
  const isExplained = derived(() => Object.keys(refused()).some((field) => CREATE_FIELDS.includes(field)));

  const submit = async (e: Event) => {
    e.preventDefault();
    const problems: Record<string, string> = {};
    if (hasMailbox()) {
      const problem = localPartProblem(mailName().trim()) ?? (chosenDomain() ? undefined : 'Add a domain first.');
      if (problem) problems['mailbox.address'] = problem;
      const { problem: quotaProblem } = readQuota(quota());
      if (quotaProblem) problems['mailbox.quotaBytes'] = quotaProblem;
    } else if (!userName().trim()) {
      problems.userName = 'Enter the name this person signs in with.';
    }
    if (rights() === 'some' && !scopes().length) problems.scopes = 'Choose at least one right.';
    found.set(problems);
    if (Object.keys(problems).length) return;
    const person = await add.run();
    if (!person) return;
    for (const field of [name, mailName, userName, quota]) field.set('');
    onAdded(person);
  };

  return (
    <Card title="Add a person">
      <form class="stack" onSubmit={submit} noValidate>
        <div class="form-grid">
          <TextField label="Name" value={name} onInput={name.set} error={() => errorOf('name')} autocomplete="off" maxLength={200} placeholder="Anna Nguyen" />
          <Show when={hasMailbox}>
            {() => (
              <>
                <TextField
                  label="Address before the @"
                  value={mailName}
                  onInput={mailName.set}
                  error={() => errorOf('mailbox.address', 'address', 'mailbox')}
                  autocomplete="off"
                  autocapitalize="none"
                  spellcheck={false}
                  placeholder="anna"
                  maxLength={64}
                />
                <SelectField
                  label="Domain"
                  value={chosenDomain}
                  onChange={domain.set}
                  choices={() => (domains.data() ?? []).map((one) => ({ value: one.name, label: one.name }))}
                />
                <QuotaField value={quota} onInput={quota.set} error={() => errorOf('mailbox.quotaBytes', 'quotaBytes')} hint="Empty: the server's default." />
              </>
            )}
          </Show>
          <TextField
            label="Sign-in name"
            value={userName}
            onInput={userName.set}
            error={() => errorOf('userName')}
            hint={() => (hasMailbox() ? 'Empty: the mail address.' : 'Usually the mail address.')}
            autocomplete="off"
            autocapitalize="none"
            spellcheck={false}
            maxLength={256}
          />
        </div>
        {canAddMailbox && <CheckField label="Create a mailbox for this person" checked={hasMailbox} onChange={hasMailbox.set} />}
        <RightsFields rights={rights} onRights={rights.set} scopes={scopes} onScopes={scopes.set} errorOf={errorOf} />
        <Problem of={() => (isExplained() ? undefined : add.error())} />
        <div>
          <Button type="submit" variant="primary" busy={add.isBusy}>
            Add person
          </Button>
        </div>
      </form>
    </Card>
  );
}

function EditPerson({ person, onClose, onSaved }: { person: CompanyPerson; onClose: () => void; onSaved: (person: CompanyPerson) => void }) {
  const name = state(person.name ?? '');
  const rights = state<Rights>(rightsOf(person));
  const scopes = state<Scope[]>(person.scopes ?? []);
  const hasNewRights = derived(
    () => rights() !== rightsOf(person) || (rights() === 'some' && [...scopes()].sort().join() !== [...(person.scopes ?? [])].sort().join()),
  );
  const save = action(async () =>
    onSaved(
      await company.changePerson(person.id, {
        ...(name().trim() !== (person.name ?? '') ? { name: name().trim() || null } : {}),
        ...(hasNewRights() ? { role: roleOf(rights()), scopes: rights() === 'some' ? scopes() : null } : {}),
      }),
    ),
  );
  const refused = derived(() => fieldErrors(save.error()));
  const isExplained = derived(() => Object.keys(refused()).some((field) => ['name', 'role', 'scopes'].includes(field)));
  return (
    <Dialog title={`Change ${person.name ?? person.userName}`} onClose={onClose}>
      <form
        class="stack"
        onSubmit={(e) => {
          e.preventDefault();
          void save.run();
        }}
        noValidate
      >
        <TextField label="Name" value={name} onInput={name.set} error={() => refused().name} maxLength={200} autocomplete="off" />
        <RightsFields rights={rights} onRights={rights.set} scopes={scopes} onScopes={scopes.set} errorOf={(field) => refused()[field]} />
        {() => hasNewRights() && <p class="muted small">The person is signed out everywhere when the rights change.</p>}
        <Problem of={() => (isExplained() ? undefined : save.error())} />
        <div class="row end">
          <Button onClick={onClose}>Cancel</Button>
          <Button type="submit" variant="primary" busy={save.isBusy} disabled={() => rights() === 'some' && !scopes().length}>
            Save
          </Button>
        </div>
      </form>
    </Dialog>
  );
}

interface Secret {
  key: number;
  title: string;
  value: string;
}

export default function People() {
  pageTitle('People');
  const { me } = useApp();
  const list = loaded(() => company.people());
  const filter = state('');
  const message = state('');
  const secrets = state<Secret[]>([]);
  const editing = state<CompanyPerson | null>(null);
  const toggling = state<CompanyPerson | null>(null);
  const resetting = state<CompanyPerson | null>(null);
  const freeing = state<CompanyPerson | null>(null);
  const removing = state<CompanyPerson | null>(null);
  let secretsMade = 0;

  const nameOf = (person: CompanyPerson) => person.name ?? person.userName;
  const isSelf = (person: CompanyPerson) => person.id === me()?.userId;
  const done = (text: string) => {
    message.set(text);
    list.reload();
  };
  const showSecret = (title: string, value: string | undefined) => {
    if (!value) return;
    secretsMade += 1;
    const secret = { key: secretsMade, title, value };
    secrets.update((all) => [...all, secret]);
  };
  const shown = derived(() => {
    const wanted = filter().trim().toLowerCase();
    const texts = (person: CompanyPerson) => [person.userName, person.name ?? '', ...person.mailboxes.map((mailbox) => mailbox.address)];
    return (list.data() ?? []).filter((person) => texts(person).some((text) => text.toLowerCase().includes(wanted)));
  });

  const row = (person: CompanyPerson) => (
    <tr>
      <th scope="row">
        {nameOf(person)} {isSelf(person) && <span class="muted small">(you)</span>}
        {person.name && <div class="muted small">{person.userName}</div>}
      </th>
      <td>
        {person.mailboxes.length ? (
          person.mailboxes.map((mailbox) => (
            <div>
              <a href={`/mailboxes/${mailbox.id}`}>{mailbox.address}</a>
            </div>
          ))
        ) : (
          <span class="muted">None</span>
        )}
      </td>
      <td>
        <Chip tone={person.role === 'tenant' ? 'info' : 'neutral'}>{RIGHTS.find(({ value }) => value === rightsOf(person))?.label}</Chip>
      </td>
      <td>{person.hasSecondFactor ? <Chip tone="ok">On</Chip> : <span class="muted">Off</span>}</td>
      <td>
        <StatusChip status={person.enabled ? 'active' : 'deferred'} label={person.enabled ? 'active' : 'disabled'} />
      </td>
      <td>
        {person.mayChange && (
          <div class="row">
            <Button class="btn-small" onClick={() => editing.set(person)} aria-label={`Change ${nameOf(person)}`}>
              Change
            </Button>
            <Button class="btn-small" onClick={() => resetting.set(person)} disabled={isSelf(person)} aria-label={`Reset password of ${nameOf(person)}`}>
              Reset password
            </Button>
            {person.hasSecondFactor && !isSelf(person) && (
              <Button class="btn-small" onClick={() => freeing.set(person)} aria-label={`Remove second steps of ${nameOf(person)}`}>
                Remove second steps
              </Button>
            )}
            <Button class="btn-small" onClick={() => toggling.set(person)} aria-label={`${person.enabled ? 'Disable' : 'Enable'} ${nameOf(person)}`}>
              {person.enabled ? 'Disable' : 'Enable'}
            </Button>
            <Button class="btn-small" variant="danger" onClick={() => removing.set(person)} disabled={isSelf(person)} aria-label={`Remove ${nameOf(person)}`}>
              Remove
            </Button>
          </div>
        )}
      </td>
    </tr>
  );

  return (
    <>
      <PageHeader title="People" subtitle="Everybody in the company who signs in here. Nobody can sign up by themselves: add people here, or connect the directory of the company." />
      <DoneNote of={message} />
      <Each of={secrets} by={(secret) => secret.key}>
        {(secret) => {
          const { key, title, value } = secret();
          return (
            <OneTimeSecret
              title={title}
              secret={value}
              hint="Give it to the person over a safe channel. They choose their own password at the first sign-in."
              onDone={() => secrets.update((all) => all.filter((each) => each.key !== key))}
            />
          );
        }}
      </Each>
      <WhenLoaded of={list}>
        {(people) => (
          <Card title="Everybody">
            <TextField label="Find" type="search" value={filter} onInput={filter.set} autocomplete="off" />
            <Listed items={people} empty={() => <EmptyState title="Nobody yet">Add the first person below.</EmptyState>}>
              {() => (
                <Table caption="People" columns={['Person', 'Mailboxes', 'Rights', 'Second step', 'Status', ACTIONS]}>
                  <Each of={shown} by={(person) => person.id}>
                    {(person) => () => row(person())}
                  </Each>
                </Table>
              )}
            </Listed>
          </Card>
        )}
      </WhenLoaded>
      <AddPerson
        onAdded={(person) => {
          showSecret(`Password for ${person.userName}`, person.password);
          done(`${nameOf(person)} was added.`);
        }}
      />
      <AddSeveralPeople
        canAddMailbox={hasScope(me(), 'mailboxes')}
        onAdded={(count) => done(count === 1 ? '1 person was added.' : `${count} people were added.`)}
      />
      <Confirmation
        about={toggling}
        title={(person) => `${person.enabled ? 'Disable' : 'Enable'} ${nameOf(person)}?`}
        confirmLabel={(person) => (person.enabled ? 'Disable' : 'Enable')}
        danger={(person) => person.enabled}
        act={(person) => company.changePerson(person.id, { enabled: !person.enabled })}
        onDone={(person) => done(`${nameOf(person)} is ${person.enabled ? 'disabled and was signed out everywhere' : 'enabled again'}.`)}
      >
        {(person) => (
          <p>
            {person.enabled
              ? 'The person is signed out everywhere, also in mail apps, and cannot sign in. The mailbox stays and goes on receiving mail.'
              : 'The person can sign in again with the password they had.'}
          </p>
        )}
      </Confirmation>
      <Confirmation
        about={resetting}
        title={(person) => `Reset the password of ${nameOf(person)}?`}
        confirmLabel="Reset password"
        act={async (person) => {
          const changed = await company.resetPassword(person.id);
          showSecret(`New password for ${person.userName}`, changed.password);
        }}
        onDone={(person) => done(`The password of ${nameOf(person)} was reset.`)}
      >
        {() => <p>The person is signed out everywhere. A new password is shown once.</p>}
      </Confirmation>
      <Confirmation
        about={freeing}
        title={(person) => `Remove the second steps of ${nameOf(person)}?`}
        confirmLabel="Remove second steps"
        act={(person) => company.removeSecondFactors(person.id)}
        onDone={(person) => done(`${nameOf(person)} signs in with the password alone until a new second step is set up.`)}
      >
        {() => <p>Do this when the phone or the key is lost. The person is signed out everywhere.</p>}
      </Confirmation>
      <Confirmation
        about={removing}
        title={(person) => `Remove ${nameOf(person)}?`}
        confirmLabel="Remove person"
        act={(person) => company.removePerson(person.id)}
        onDone={(person) => done(`${nameOf(person)} was removed.`)}
      >
        {() => <p>The account, its contacts and its calendars are removed. Mailboxes stay: delete them on the Mailboxes page. This cannot be undone.</p>}
      </Confirmation>
      {() => {
        const person = editing();
        if (!person) return null;
        const saved = (changed: CompanyPerson) => {
          editing.set(null);
          done(`${nameOf(changed)} was changed.`);
        };
        return <EditPerson person={person} onClose={() => editing.set(null)} onSaved={saved} />;
      }}
    </>
  );
}
