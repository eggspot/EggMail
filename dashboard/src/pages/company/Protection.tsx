import { Each, action, derived, loaded, state } from 'eggmail-ui';
import type { Live } from 'eggmail-ui';
import { company } from '../../api/company';
import type { CompanyPolicy, DangerousFileRule, ForwardingRule, SenderEntry } from '../../api/companyTypes';
import { fieldErrors } from '../../api/errorMessages';
import { AreaField } from '../../components/AreaField';
import { SelectField } from '../../components/SelectField';
import {
  ACTIONS,
  Button,
  Card,
  CheckField,
  Chip,
  DoneNote,
  EmptyState,
  Listed,
  PageHeader,
  Problem,
  Table,
  TextField,
  WhenLoaded,
} from '../../components/ui';
import { formatDateTime } from '../../lib/format';
import { pageTitle } from '../../lib/hooks';

const FILES: { value: DangerousFileRule; label: string }[] = [
  { value: 'hold', label: 'Put the message into quarantine' },
  { value: 'refuse', label: 'Refuse the message' },
  { value: 'deliver', label: 'Deliver it' },
];
const FORWARDING: { value: ForwardingRule; label: string }[] = [
  { value: 'anywhere', label: 'To any address' },
  { value: 'company', label: 'Only inside the company' },
  { value: 'nobody', label: 'Not at all' },
];

function PolicyForm({ policy, onSaved }: { policy: CompanyPolicy; onSaved: () => void }) {
  const files = state(policy.dangerousFiles);
  const types = state(policy.dangerousFileTypes.join(', '));
  const forwarding = state(policy.forwarding);
  const marks = state(policy.marksExternalSenders);
  const releases = state(policy.peopleReleaseMail);
  const save = action(async () => {
    await company.changePolicy({
      dangerousFiles: files(),
      dangerousFileTypes: types().split(/[\s,;]+/).filter(Boolean),
      forwarding: forwarding(),
      marksExternalSenders: marks(),
      peopleReleaseMail: releases(),
    });
    onSaved();
  });
  const refused = derived(() => fieldErrors(save.error()));
  return (
    <form
      class="stack"
      onSubmit={(e) => {
        e.preventDefault();
        void save.run();
      }}
      noValidate
    >
      <div class="form-grid">
        <SelectField label="Mail with dangerous files" value={files} onChange={files.set} choices={FILES} hint="Programs, scripts and the like. Files inside a zip are looked at too." />
        <SelectField label="People may forward their mail" value={forwarding} onChange={forwarding.set} choices={FORWARDING} />
      </div>
      <AreaField label="Dangerous file types" value={types} onInput={types.set} error={() => refused().dangerousFileTypes} hint="Endings without the dot, separated by commas." rows={3} />
      <CheckField label="Mark mail from outside the company" hint="The webmail shows a note above it, so people notice a stranger who uses a familiar name." checked={marks} onChange={marks.set} />
      <CheckField
        label="People may release their own mail from quarantine"
        hint="Never mail with a virus or a dangerous file: only an administrator decides about that."
        checked={releases}
        onChange={releases.set}
      />
      <Problem of={() => (refused().dangerousFileTypes ? undefined : save.error())} />
      <div>
        <Button type="submit" variant="primary" busy={save.isBusy}>
          Save
        </Button>
      </div>
    </form>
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
  return (
    <Card title="Blocked and trusted senders">
      <form
        class="form-grid"
        onSubmit={(e) => {
          e.preventDefault();
          if (sender().trim()) void add.run();
        }}
        noValidate
      >
        <TextField label="Address or domain" value={sender} onInput={sender.set} error={refused} placeholder="shop.example" autocomplete="off" autocapitalize="none" spellcheck={false} />
        <SelectField
          label="Mail from there is"
          value={kind}
          onChange={kind.set}
          choices={[
            { value: 'blocked', label: 'blocked: refused for the whole company' },
            { value: 'trusted', label: 'trusted: never treated as spam' },
          ]}
        />
        <div>
          <Button type="submit" variant="primary" busy={add.isBusy} disabled={() => !sender().trim()}>
            Add
          </Button>
        </div>
      </form>
      <Problem of={() => (refused() ? undefined : (add.error() ?? remove.error()))} />
      <Listed items={list} empty={() => <EmptyState title="Nobody on the list" />}>
        {() => (
          <Table caption="Blocked and trusted senders" columns={['Sender', 'Kind', 'Added', ACTIONS]}>
            <Each of={list} by={(entry) => entry.id}>
              {(entry) => (
                <tr>
                  <th scope="row">{() => entry().sender}</th>
                  <td>{() => (entry().isTrusted ? <Chip tone="ok">trusted</Chip> : <Chip tone="bad">blocked</Chip>)}</td>
                  <td>{() => formatDateTime(entry().createdAt)}</td>
                  <td>
                    <Button class="btn-small" onClick={() => void remove.run(entry())} aria-label={() => `Remove ${entry().sender}`} disabled={remove.isBusy}>
                      Remove
                    </Button>
                  </td>
                </tr>
              )}
            </Each>
          </Table>
        )}
      </Listed>
    </Card>
  );
}

export default function Protection() {
  pageTitle('Protection');
  const policy = loaded(() => company.policy());
  const senders = loaded(() => company.senders());
  const message = state('');
  return (
    <>
      <PageHeader title="Protection" subtitle="What may come in, where mail may go, and who is always or never welcome." />
      <DoneNote of={message} />
      <WhenLoaded of={policy}>
        {(known) => (
          <Card title="Files, forwarding and outside mail">
            <PolicyForm policy={known()} onSaved={() => message.set('Saved. It applies to mail from now on.')} />
          </Card>
        )}
      </WhenLoaded>
      <WhenLoaded of={senders}>
        {(list) => (
          <Senders
            list={list}
            onChanged={(text) => {
              message.set(text);
              senders.reload();
            }}
          />
        )}
      </WhenLoaded>
    </>
  );
}
