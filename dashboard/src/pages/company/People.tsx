import { Each, Show, action, derived, loaded, state, useLocation } from 'eggmail-ui';
import type { Live } from 'eggmail-ui';
import { company } from '../../api/company';
import { SCOPE_NAMES } from '../../api/companyTypes';
import type { CompanyPerson, CompanyRole, Scope } from '../../api/companyTypes';
import { api } from '../../api/endpoints';
import { fieldErrors } from '../../api/errorMessages';
import { QuotaField } from '../../components/QuotaField';
import { ChoiceList } from '../../components/ChoiceList';
import type { Option } from '../../components/ChoiceList';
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
  FilterChip,
  Listed,
  OneTimeSecret,
  PageHeader,
  Person,
  Problem,
  RowMenu,
  SearchField,
  Table,
  Tabs,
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

const RIGHTS: Option<Rights>[] = [
  { value: 'member', label: 'Mail only', about: 'Reads and writes mail, calendar and contacts.' },
  { value: 'all', label: 'Administrator with every right', about: 'Everything in this dashboard, for the whole company.' },
  { value: 'some', label: 'Administrator with some rights', about: 'You choose the parts of this dashboard they may use.' },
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
      <ChoiceList label="What they may do" value={rights} onChange={onRights} choices={RIGHTS} error={() => errorOf('role')} />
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

function AddPerson({ onAdded, onCancel }: { onAdded: (person: CompanyPerson) => void; onCancel: () => void }) {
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
    <form class="stack" onSubmit={submit} noValidate>
      <TextField label="Name" value={name} onInput={name.set} error={() => errorOf('name')} autocomplete="off" maxLength={200} placeholder="Anna Nguyen" />
      {canAddMailbox && <CheckField label="Create a mailbox for this person" checked={hasMailbox} onChange={hasMailbox.set} />}
      <Show when={hasMailbox}>
        {() => (
          <div class="form-grid">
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
          </div>
        )}
      </Show>
      <div class="form-grid">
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
        <Show when={hasMailbox}>
          {() => <QuotaField value={quota} onInput={quota.set} error={() => errorOf('mailbox.quotaBytes', 'quotaBytes')} hint="Empty: the server's default." />}
        </Show>
      </div>
      <RightsFields rights={rights} onRights={rights.set} scopes={scopes} onScopes={scopes.set} errorOf={errorOf} />
      <Problem of={() => (isExplained() ? undefined : add.error())} />
      <div class="row end">
        <Button onClick={onCancel}>Cancel</Button>
        <Button type="submit" variant="primary" busy={add.isBusy}>
          Add person
        </Button>
      </div>
    </form>
  );
}

const WAYS = [
  { id: 'one', label: 'One person' },
  { id: 'several', label: 'Several from a list or a file' },
];

function AddPeople({ onClose, onPerson, onSeveral }: { onClose: () => void; onPerson: (person: CompanyPerson) => void; onSeveral: (count: number) => void }) {
  const { me } = useApp();
  const way = state('one');
  return (
    <Dialog title="Add people" onClose={onClose} isWide>
      <Tabs tabs={WAYS} active={way} onChange={way.set} label="How many people" />
      <div id="panel-one" role="tabpanel" aria-labelledby="tab-one" hidden={() => way() !== 'one'}>
        <AddPerson onAdded={onPerson} onCancel={onClose} />
      </div>
      <div id="panel-several" role="tabpanel" aria-labelledby="tab-several" hidden={() => way() !== 'several'}>
        <AddSeveralPeople canAddMailbox={hasScope(me(), 'mailboxes')} onAdded={onSeveral} />
      </div>
    </Dialog>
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

type Kind = 'all' | 'administrators' | 'unprotected' | 'disabled';

const KINDS: { id: Kind; label: string }[] = [
  { id: 'all', label: 'All' },
  { id: 'administrators', label: 'Administrators' },
  { id: 'unprotected', label: 'No second step' },
  { id: 'disabled', label: 'Disabled' },
];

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
  const isAdding = state(false);
  const asked = useLocation().query().show;
  const kind = state<Kind>(KINDS.find(({ id }) => id === asked)?.id ?? 'all');
  const fits: Record<Kind, (person: CompanyPerson) => boolean> = {
    all: () => true,
    administrators: ({ role }) => role === 'tenant',
    unprotected: ({ hasSecondFactor, enabled }) => enabled && !hasSecondFactor,
    disabled: ({ enabled }) => !enabled,
  };
  const everybody = derived(() => list.data() ?? []);
  const shown = derived(() => {
    const wanted = filter().trim().toLowerCase();
    const texts = (person: CompanyPerson) => [person.userName, person.name ?? '', ...person.mailboxes.map((mailbox) => mailbox.address)];
    return everybody().filter((person) => fits[kind()](person) && texts(person).some((text) => text.toLowerCase().includes(wanted)));
  });

  const row = (person: CompanyPerson) => (
    <tr class={person.enabled ? undefined : 'is-off'}>
      <td>
        <Person name={person.name} address={person.userName}>
          {isSelf(person) && <Chip>You</Chip>}
        </Person>
      </td>
      <td class="cell-minor">
        {person.mailboxes.length ? (
          person.mailboxes.map((mailbox) => (
            <div>
              <a class="quiet-link" href={`/mailboxes/${mailbox.id}`}>
                {mailbox.address}
              </a>
            </div>
          ))
        ) : (
          <span class="muted">None</span>
        )}
      </td>
      <td class={person.role === 'tenant' ? 'cell-flow' : 'cell-minor'}>
        {person.role === 'tenant' ? (
          <>
            <Chip tone="info">Administrator</Chip> <span class="muted small">{person.scopes ? `${person.scopes.length} rights` : 'every right'}</span>
          </>
        ) : (
          'Mail only'
        )}
      </td>
      <td class={person.hasSecondFactor ? 'cell-minor' : 'cell-flow'} data-label="Second step">
        {person.hasSecondFactor ? 'On' : <Chip tone="warn">Off</Chip>}
      </td>
      <td class={person.enabled ? 'cell-minor' : 'cell-flow'}>
        <span class={`state ${person.enabled ? 'state-ok' : 'state-off'}`}>{person.enabled ? 'Active' : 'Disabled'}</span>
      </td>
      <td>
        {person.mayChange && (
          <RowMenu
            about={nameOf(person)}
            actions={[
              { label: 'Change', icon: 'pencil', onChoose: () => editing.set(person), name: `Change ${nameOf(person)}` },
              { label: 'Reset password', icon: 'key', onChoose: () => resetting.set(person), name: `Reset password of ${nameOf(person)}`, isDisabled: isSelf(person) },
              person.hasSecondFactor &&
                !isSelf(person) && { label: 'Remove second steps', icon: 'shield', onChoose: () => freeing.set(person), name: `Remove second steps of ${nameOf(person)}` },
              {
                label: person.enabled ? 'Disable' : 'Enable',
                icon: person.enabled ? 'pause' : 'check',
                onChoose: () => toggling.set(person),
                name: `${person.enabled ? 'Disable' : 'Enable'} ${nameOf(person)}`,
              },
              { label: 'Remove', icon: 'trash', onChoose: () => removing.set(person), name: `Remove ${nameOf(person)}`, isDanger: true, isDisabled: isSelf(person) },
            ]}
          />
        )}
      </td>
    </tr>
  );
  const countOf = (which: Kind) => () => everybody().filter(fits[which]).length;

  return (
    <>
      <PageHeader
        title="People"
        subtitle="Everybody in the company who signs in here. Nobody can sign up by themselves."
        actions={
          <Button variant="primary" icon="plus" onClick={() => isAdding.set(true)}>
            Add people
          </Button>
        }
      />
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
          <Card>
            <div class="toolbar">
              <SearchField label="Find by name or address" value={filter} onInput={filter.set} />
              <div class="chips">
                {KINDS.map(({ id, label }) => (
                  <FilterChip label={label} count={countOf(id)} isOn={() => kind() === id} onChoose={() => kind.set(id)} />
                ))}
              </div>
            </div>
            <Listed items={() => people() && shown()} empty={() => <EmptyState icon="users" title="Nobody matches">Change the search or the filter above.</EmptyState>}>
              {() => (
                <Table caption="People" class="has-avatars" columns={['Person', 'Mailboxes', 'Rights', 'Second step', 'Status', ACTIONS]}>
                  <Each of={shown} by={(person) => person.id}>
                    {(person) => () => row(person())}
                  </Each>
                </Table>
              )}
            </Listed>
            <div class="table-foot">
              <span>{() => `${shown().length} of ${everybody().length} ${everybody().length === 1 ? 'person' : 'people'}`}</span>
            </div>
          </Card>
        )}
      </WhenLoaded>
      <Show when={isAdding}>
        {() => (
          <AddPeople
            onClose={() => isAdding.set(false)}
            onPerson={(person) => {
              isAdding.set(false);
              showSecret(`Password for ${person.userName}`, person.password);
              done(`${nameOf(person)} was added.`);
            }}
            onSeveral={(count) => done(count === 1 ? '1 person was added.' : `${count} people were added.`)}
          />
        )}
      </Show>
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
