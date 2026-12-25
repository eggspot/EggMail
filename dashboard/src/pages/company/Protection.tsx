import { Each, action, derived, loaded, state } from 'eggmail-ui';
import type { Live, Loaded } from 'eggmail-ui';
import { company } from '../../api/company';
import type { CompanyPolicy, DangerousFileRule, ForwardingRule, SenderEntry } from '../../api/companyTypes';
import { fieldErrors } from '../../api/errorMessages';
import { SelectRow, SettingRow, SettingsForm, SettingsSection, SwitchRow } from '../../components/settings';
import { ACTIONS, Button, Chip, DoneNote, EmptyState, IconButton, Listed, PageHeader, Problem, Table, WhenLoaded } from '../../components/ui';
import { draftOf } from '../../lib/draft';
import { formatDateTime } from '../../lib/format';
import { pageTitle } from '../../lib/hooks';

const FILES: { value: DangerousFileRule; label: string }[] = [
  { value: 'hold', label: 'Put it into quarantine' },
  { value: 'refuse', label: 'Refuse it' },
  { value: 'deliver', label: 'Deliver it' },
];
const FORWARDING: { value: ForwardingRule; label: string }[] = [
  { value: 'anywhere', label: 'To any address' },
  { value: 'company', label: 'Only inside the company' },
  { value: 'nobody', label: 'Not at all' },
];
const SENDER_KINDS = [
  { value: 'blocked', label: 'Blocked' },
  { value: 'trusted', label: 'Trusted' },
] as const;

const typesIn = (text: string) => text.split(/[\s,;]+/).filter(Boolean);

function PolicyForms({ policy, known, onSaved }: { policy: Loaded<CompanyPolicy>; known: Live<CompanyPolicy>; onSaved: () => void }) {
  const files = draftOf(derived(() => ({ dangerousFiles: known().dangerousFiles, types: known().dangerousFileTypes.join(', ') })));
  const outside = draftOf(known);
  const saveFiles = action(async () => {
    const { types, ...rest } = files.changes();
    policy.setData(await company.changePolicy({ ...rest, ...(types === undefined ? {} : { dangerousFileTypes: typesIn(types) }) }));
    files.discard();
    onSaved();
  });
  const saveOutside = action(async () => {
    policy.setData(await company.changePolicy(outside.changes()));
    outside.discard();
    onSaved();
  });
  const typesProblem = derived(() => fieldErrors(saveFiles.error()).dangerousFileTypes);
  return (
    <>
      <SettingsForm
        title="Dangerous files"
        about="Programs, scripts and the like. Files inside a zip are looked at too."
        save={saveFiles}
        changeCount={files.count}
        onDiscard={files.discard}
        isExplained={() => !!typesProblem()}
      >
        <SelectRow label="Mail with a dangerous file" value={files.get('dangerousFiles')} onChange={files.set('dangerousFiles')} choices={FILES} />
        <SettingRow label="Dangerous file types" hint="Endings without the dot, separated by commas." error={typesProblem} size="stacked">
          {({ id, describedBy, invalid }) => (
            <textarea
              id={id}
              class="mono"
              rows={2}
              value={files.get('types')}
              aria-describedby={describedBy}
              aria-invalid={invalid}
              spellcheck={false}
              onInput={(e) => files.set('types')(e.currentTarget.value)}
            />
          )}
        </SettingRow>
      </SettingsForm>
      <SettingsForm
        title="Forwarding and outside mail"
        about="How mail leaves the company, and how people tell a stranger from a colleague."
        save={saveOutside}
        changeCount={outside.count}
        onDiscard={outside.discard}
      >
        <SelectRow
          label="People may forward their mail"
          hint="Rules that forward mail by themselves, not a message somebody forwards."
          value={outside.get('forwarding')}
          onChange={outside.set('forwarding')}
          choices={FORWARDING}
        />
        <SwitchRow
          label="Mark mail from outside the company"
          hint="The webmail shows a note above it, so people notice a stranger who uses a familiar name."
          checked={outside.get('marksExternalSenders')}
          onChange={outside.set('marksExternalSenders')}
        />
        <SwitchRow
          label="People may release their own mail from quarantine"
          hint="Never mail with a virus or a dangerous file: only an administrator decides about that."
          checked={outside.get('peopleReleaseMail')}
          onChange={outside.set('peopleReleaseMail')}
        />
      </SettingsForm>
    </>
  );
}

function Senders({ list, onChanged }: { list: Live<SenderEntry[]>; onChanged: (text: string) => void }) {
  const sender = state('');
  const kind = state<'blocked' | 'trusted'>('blocked');
  const add = action(async () => {
    const added = await company.addSender(sender().trim(), kind() === 'trusted');
    sender.set('');
    onChanged(`${added.sender} is ${added.isTrusted ? 'trusted' : 'blocked'}.`);
  });
  const remove = action(async (entry: SenderEntry) => {
    await company.removeSender(entry.id);
    onChanged(`${entry.sender} was taken off the list.`);
  });
  const refused = derived(() => fieldErrors(add.error()).sender);
  const submit = (e: Event) => {
    e.preventDefault();
    if (sender().trim()) void add.run();
  };
  return (
    <SettingsSection title="Blocked and trusted senders" about="For the whole company: blocked mail is refused, trusted mail is never treated as spam. People keep their own lists in the webmail.">
      <form class="add-row" onSubmit={submit} noValidate>
        <input
          class="input"
          aria-label="Address or domain"
          placeholder="Address or domain, for example shop.example"
          value={sender}
          onInput={(e) => sender.set(e.currentTarget.value)}
          aria-invalid={() => !!refused() || undefined}
          autocomplete="off"
          autocapitalize="none"
          spellcheck={false}
        />
        <select class="select" aria-label="Mail from there is" value={kind} onChange={(e) => kind.set(e.currentTarget.value as 'blocked' | 'trusted')}>
          {SENDER_KINDS.map(({ value, label }) => (
            <option value={value}>{label}</option>
          ))}
        </select>
        <Button type="submit" variant="primary" icon="plus" busy={add.isBusy} disabled={() => !sender().trim()}>
          Add
        </Button>
        {() => refused() && <p class="error-text">{refused()}</p>}
      </form>
      <Problem of={() => (refused() ? undefined : (add.error() ?? remove.error()))} />
      <Listed items={list} empty={() => <EmptyState icon="block" title="Nobody on the list" />}>
        {() => (
          <Table caption="Blocked and trusted senders" columns={['Sender', 'Mail from there is', 'Added', ACTIONS]}>
            <Each of={list} by={(entry) => entry.id}>
              {(entry) => () => {
                const { sender: name, isTrusted, createdAt } = entry();
                return (
                  <tr>
                    <td>
                      <span class="cell-title">{name}</span>
                    </td>
                    <td class="cell-flow">{isTrusted ? <Chip tone="ok">Trusted</Chip> : <Chip tone="bad">Blocked</Chip>}</td>
                    <td class="cell-sub">{formatDateTime(createdAt)}</td>
                    <td>
                      <IconButton icon="trash" label={`Remove ${name}`} onClick={() => void remove.run(entry())} disabled={remove.isBusy} />
                    </td>
                  </tr>
                );
              }}
            </Each>
          </Table>
        )}
      </Listed>
    </SettingsSection>
  );
}

export default function Protection() {
  pageTitle('Protection');
  const policy = loaded(() => company.policy());
  const senders = loaded(() => company.senders());
  const message = state('');
  const changed = (text: string) => {
    message.set(text);
    senders.reload();
  };
  return (
    <>
      <PageHeader title="Protection" subtitle="What may come in, where mail may go, and who is always or never welcome." />
      <DoneNote of={message} />
      <WhenLoaded of={policy}>
        {(known) => <PolicyForms policy={policy} known={known} onSaved={() => message.set('Saved. It applies to mail from now on.')} />}
      </WhenLoaded>
      <WhenLoaded of={senders}>{(list) => <Senders list={list} onChanged={changed} />}</WhenLoaded>
    </>
  );
}
