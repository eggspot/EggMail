import { Each, action, derived, loaded, state } from 'eggmail-ui';
import type { Live } from 'eggmail-ui';
import { company } from '../../api/company';
import type { GroupMember, GroupWriters, MailGroup } from '../../api/companyTypes';
import { api } from '../../api/endpoints';
import { fieldErrors } from '../../api/errorMessages';
import type { Domain } from '../../api/types';
import { AreaField } from '../../components/AreaField';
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
  Notice,
  PageHeader,
  Problem,
  RowMenu,
  Table,
  TextField,
  WhenLoaded,
  numeric,
} from '../../components/ui';
import { pageTitle } from '../../lib/hooks';
import { localPartProblem } from '../../lib/mailboxes';

const WRITERS: { value: GroupWriters; label: string }[] = [
  { value: 'company', label: 'People of the company' },
  { value: 'members', label: 'Members only' },
  { value: 'everyone', label: 'Everyone, also outside' },
];
const SHOWN_FIELDS = ['address', 'name', 'whoMayWrite', 'members'];

export const addressesIn = (text: string): string[] =>
  [...new Set(text.split(/[\s,;]+/).map((address) => address.trim().toLowerCase()).filter(Boolean))];

function GroupForm({ domains, group, onDone, onCancel }: {
  domains: Live<Domain[]>;
  group?: MailGroup;
  onDone: (group: MailGroup) => void;
  onCancel: () => void;
}) {
  const [ownName = '', ownDomain = ''] = group?.address.split('@') ?? [];
  const mailName = state(ownName);
  const domain = state(ownDomain);
  const name = state(group?.name ?? '');
  const writers = state<GroupWriters>(group?.whoMayWrite ?? 'company');
  const isModerated = state(group?.isModerated ?? false);
  const ofKind = (moderates: boolean) =>
    (group?.members ?? []).filter((member) => member.isModerator === moderates).map((member) => member.address).join('\n');
  const members = state(ofKind(false));
  const moderators = state(ofKind(true));
  const found = state<string | undefined>(undefined);
  const chosenDomain = derived(() => domain() || domains()[0]?.name || '');
  const save = action(() => {
    const people: GroupMember[] = [
      ...addressesIn(moderators()).map((address) => ({ address, isModerator: true })),
      ...addressesIn(members())
        .filter((address) => !addressesIn(moderators()).includes(address))
        .map((address) => ({ address, isModerator: false })),
    ];
    const body = {
      address: `${mailName().trim()}@${chosenDomain()}`,
      ...(name().trim() ? { name: name().trim() } : {}),
      whoMayWrite: writers(),
      isModerated: isModerated(),
      members: people,
    };
    return group ? company.changeGroup(group.id, body) : company.createGroup(body);
  });
  const refused = derived(() => fieldErrors(save.error()));
  const memberProblem = () => Object.entries(refused()).find(([field]) => field.startsWith('members'))?.[1];
  const isExplained = derived(() => Object.keys(refused()).some((field) => SHOWN_FIELDS.includes(field.split('[')[0] ?? '')));

  const submit = async (e: Event) => {
    e.preventDefault();
    const problem = localPartProblem(mailName().trim());
    found.set(problem);
    if (problem) return;
    const saved = await save.run();
    if (saved) onDone(saved);
  };

  return (
    <form class="stack" onSubmit={submit} noValidate>
      <div class="form-grid">
        <TextField
          label="Address before the @"
          value={mailName}
          onInput={mailName.set}
          error={() => found() ?? refused().address}
          placeholder="team"
          autocomplete="off"
          autocapitalize="none"
          spellcheck={false}
          maxLength={64}
        />
        <SelectField label="Domain" value={chosenDomain} onChange={domain.set} choices={() => domains().map((one) => ({ value: one.name, label: one.name }))} />
        <TextField label="Name" value={name} onInput={name.set} error={() => refused().name} placeholder="The whole team" autocomplete="off" maxLength={200} />
        <SelectField label="Who may write to it" value={writers} onChange={writers.set} choices={WRITERS} />
      </div>
      <AreaField
        label="Members"
        value={members}
        onInput={members.set}
        error={memberProblem}
        hint="One address per line: people of the company, people outside, or other groups."
        rows={5}
      />
      <AreaField label="Members who decide" value={moderators} onInput={moderators.set} hint="They get the mail too, and decide about waiting mail when the group is moderated." rows={2} />
      <CheckField
        label="Mail waits until somebody decides"
        hint="Members who decide see waiting mail in their webmail. Their own mail goes through at once."
        checked={isModerated}
        onChange={isModerated.set}
      />
      <Problem of={() => (isExplained() ? undefined : save.error())} />
      <div class="row end">
        <Button onClick={onCancel}>Cancel</Button>
        <Button type="submit" variant="primary" busy={save.isBusy}>
          {group ? 'Save group' : 'Create group'}
        </Button>
      </div>
    </form>
  );
}

export default function Groups() {
  pageTitle('Groups');
  const list = loaded(() => company.groups());
  const domainList = loaded(() => api.domains());
  const domains = derived(() => domainList.data() ?? []);
  const editing = state<MailGroup | null>(null);
  const removing = state<MailGroup | null>(null);
  const message = state('');
  const isCreating = state(false);
  const done = (text: string) => {
    message.set(text);
    list.reload();
  };
  const row = (group: MailGroup) => (
    <tr>
      <td>
        <span class="cell-title">{group.name}</span>
        {group.name !== group.address && <span class="cell-sub">{group.address}</span>}
      </td>
      <td class="num">{group.members.length}</td>
      <td>{WRITERS.find(({ value }) => value === group.whoMayWrite)?.label}</td>
      <td>{group.isModerated ? <Chip tone="info">Waits for a decision</Chip> : <span class="muted">Goes through</span>}</td>
      <td>
        <RowMenu
          about={`${group.address}`}
          actions={[
            { label: 'Change', icon: 'pencil', onChoose: () => editing.set(group), name: `Change ${group.address}` },
            { label: 'Delete', icon: 'trash', onChoose: () => removing.set(group), name: `Delete ${group.address}`, isDanger: true },
          ]}
        />
      </td>
    </tr>
  );
  return (
    <>
      <PageHeader
        title="Groups"
        subtitle="One address that reaches several people, such as team@ or sales@."
        actions={
          <Button variant="primary" icon="plus" onClick={() => isCreating.set(true)}>
            New group
          </Button>
        }
      />
      <DoneNote of={message} />
      <WhenLoaded of={list}>
        {(groups) => (
          <Card>
            <Listed items={groups} empty={() => <EmptyState icon="group" title="No groups yet">Create the first one.</EmptyState>}>
              {() => (
                <Table caption="Groups" columns={['Group', numeric('Members'), 'Who may write', 'New mail', ACTIONS]}>
                  <Each of={groups} by={(group) => group.id}>
                    {(group) => () => row(group())}
                  </Each>
                </Table>
              )}
            </Listed>
          </Card>
        )}
      </WhenLoaded>
      {() => {
        if (!isCreating()) return null;
        const close = () => isCreating.set(false);
        const created = (group: MailGroup) => {
          close();
          done(`${group.address} was created.`);
        };
        return (
          <Dialog title="New group" onClose={close} isWide>
            {domainList.data()?.length === 0 ? (
              <Notice title="Add a domain first">
                <p>
                  A group needs a domain of the company. <a href="/domains">Open the domains page</a>.
                </p>
              </Notice>
            ) : (
              <GroupForm domains={domains} onDone={created} onCancel={close} />
            )}
          </Dialog>
        );
      }}
      {() => {
        const group = editing();
        if (!group) return null;
        const close = () => editing.set(null);
        const saved = (changed: MailGroup) => {
          close();
          done(`${changed.address} was changed.`);
        };
        return (
          <Dialog title={`Change ${group.address}`} onClose={close} isWide>
            <GroupForm domains={domains} group={group} onDone={saved} onCancel={close} />
          </Dialog>
        );
      }}
      <Confirmation
        about={removing}
        title={(group) => `Delete ${group.address}?`}
        confirmLabel="Delete group"
        act={(group) => company.removeGroup(group.id)}
        onDone={(group) => done(`${group.address} was deleted.`)}
      >
        {() => <p>Mail to this address is refused from now on. Mail the members have stays.</p>}
      </Confirmation>
    </>
  );
}
