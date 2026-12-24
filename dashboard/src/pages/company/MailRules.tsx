import { Each, action, derived, loaded, state, untracked } from 'eggmail-ui';
import type { Child, State } from 'eggmail-ui';
import { company } from '../../api/company';
import type { CompanyAction, MailRule, MailRuleBody, RuleCondition, RuleDirection, TextTest } from '../../api/companyTypes';
import { fieldErrors } from '../../api/errorMessages';
import { AreaField } from '../../components/AreaField';
import { SelectField } from '../../components/SelectField';
import {
  ACTIONS,
  Button,
  Card,
  CheckField,
  Chip,
  Confirmation,
  DoneNote,
  EmptyState,
  Listed,
  PageHeader,
  Problem,
  Table,
  TextField,
  WhenLoaded,
} from '../../components/ui';
import { pageTitle } from '../../lib/hooks';
import { ACTION_NAMES, LOOKS, TESTS, blankAction, blankCondition, describeRule } from '../../lib/mailRules';
import { addressesIn } from './Groups';

const MEBIBYTE = 1024 * 1024;
const YES_NO = [
  { value: 'yes', label: 'yes' },
  { value: 'no', label: 'no' },
] as const;

interface Keyed<T> {
  key: number;
  value: State<T>;
}

let keysMade = 0;
const keyed = <T,>(value: T): Keyed<T> => {
  keysMade += 1;
  return { key: keysMade, value: state(value) };
};

function ConditionFields({ condition, onRemove }: { condition: State<RuleCondition>; onRemove: () => void }) {
  const look = derived(() => condition().look);
  const change = (patch: object) => condition.set({ ...condition(), ...patch } as RuleCondition);
  const details = (): Child => {
    look();
    const current = untracked(condition);
    switch (current.look) {
      case 'has_attachment':
      case 'is_external':
      case 'is_from_list':
        return (
          <SelectField
            label="Is it so"
            value={() => ((condition() as { value: boolean }).value ? 'yes' : 'no')}
            onChange={(value) => change({ value: value === 'yes' })}
            choices={YES_NO}
          />
        );
      case 'larger_than':
        return (
          <TextField
            label="Size in MiB"
            type="number"
            min={0}
            step="0.1"
            value={() => String((condition() as { bytes: number }).bytes / MEBIBYTE)}
            onInput={(text) => change({ bytes: Math.max(0, Math.round(Number(text) * MEBIBYTE)) })}
          />
        );
      default:
        return (
          <>
            {current.look === 'header' && (
              <TextField label="Name of the header" value={() => (condition() as { name: string }).name} onInput={(name) => change({ name })} maxLength={100} placeholder="X-Mailer" />
            )}
            <SelectField label="Test" value={() => (condition() as { test: TextTest }).test} onChange={(test) => change({ test })} choices={TESTS} />
            <TextField label="Text" value={() => (condition() as { value: string }).value} onInput={(value) => change({ value })} maxLength={500} />
          </>
        );
    }
  };
  return (
    <div class="form-grid rule-part">
      <SelectField label="Look at" value={look} onChange={(next) => condition.set(blankCondition(next))} choices={LOOKS} />
      {details}
      <div>
        <Button class="btn-small" onClick={onRemove}>
          Remove condition
        </Button>
      </div>
    </div>
  );
}

function ActionFields({ act, direction, onRemove }: { act: State<CompanyAction>; direction: () => RuleDirection; onRemove: () => void }) {
  const kind = derived(() => act().do);
  const change = (patch: object) => act.set({ ...act(), ...patch } as CompanyAction);
  const text = () => (act() as { text: string }).text;
  const details = (): Child => {
    switch (kind()) {
      case 'refuse':
        return <TextField label="What the sender is told" value={text} onInput={(value) => change({ text: value })} maxLength={200} hint="Plain ASCII: mail servers pass it on." />;
      case 'add_to_subject':
        return <TextField label="Note" value={text} onInput={(value) => change({ text: value })} maxLength={60} />;
      case 'add_text':
        return (
          <>
            <SelectField
              label="Where"
              value={() => ((act() as { atTop: boolean }).atTop ? 'top' : 'end')}
              onChange={(place) => change({ atTop: place === 'top' })}
              choices={[
                { value: 'end', label: 'At the end' },
                { value: 'top', label: 'At the top' },
              ]}
            />
            <AreaField label="Text" value={text} onInput={(value) => change({ text: value })} rows={3} />
          </>
        );
      case 'copy_to':
        return (
          <AreaField
            label="Addresses"
            value={() => (act() as { addresses: string[] }).addresses.join('\n')}
            onInput={(value) => change({ addresses: addressesIn(value) })}
            hint="One per line, at most 5."
            rows={2}
          />
        );
      default:
        return null;
    }
  };
  const choices = () => ACTION_NAMES.filter((choice) => !choice.onlyIncoming || direction() === 'incoming');
  return (
    <div class="form-grid rule-part">
      <SelectField label="Then" value={kind} onChange={(next) => act.set(blankAction(next))} choices={choices} />
      {details}
      <div>
        <Button class="btn-small" onClick={onRemove}>
          Remove action
        </Button>
      </div>
    </div>
  );
}

function RuleForm({ rule, order, onDone, onCancel }: { rule?: MailRule; order: number; onDone: (rule: MailRule) => void; onCancel: () => void }) {
  const name = state(rule?.name ?? '');
  const direction = state<RuleDirection>(rule?.direction ?? 'incoming');
  const matches = state(rule?.rule.matches ?? 'all');
  const stops = state(rule?.rule.stops ?? false);
  const enabled = state(rule?.enabled ?? true);
  const conditions = state((rule?.rule.conditions ?? [blankCondition('from')]).map(keyed));
  const actions = state((rule?.rule.actions ?? [blankAction('add_text')]).map(keyed));
  const save = action(() => {
    const body: MailRuleBody = {
      name: name().trim(),
      direction: direction(),
      enabled: enabled(),
      order: rule?.order ?? order,
      rule: {
        matches: matches(),
        conditions: conditions().map(({ value }) => value()),
        actions: actions().map(({ value }) => value()),
        stops: stops(),
      },
    };
    return rule ? company.changeMailRule(rule.id, body) : company.createMailRule(body);
  });
  const refused = derived(() => fieldErrors(save.error()));
  const ruleProblem = () => Object.entries(refused()).find(([field]) => field.startsWith('rule'))?.[1];
  const without = <T,>(parts: State<Keyed<T>[]>, key: number) => () => parts.update((all) => all.filter((part) => part.key !== key));
  const submit = async (e: Event) => {
    e.preventDefault();
    const saved = await save.run();
    if (saved) onDone(saved);
  };
  return (
    <Card title={rule ? `Change "${rule.name}"` : 'New rule'}>
      <form class="stack" onSubmit={submit} noValidate>
        <div class="form-grid">
          <TextField label="Name" value={name} onInput={name.set} error={() => refused().name} maxLength={100} autocomplete="off" placeholder="Legal note on mail to customers" />
          <SelectField
            label="Applies to"
            value={direction}
            onChange={direction.set}
            choices={[
              { value: 'incoming', label: 'Mail that arrives' },
              { value: 'outgoing', label: 'Mail people send' },
            ]}
          />
          <SelectField
            label="When"
            value={matches}
            onChange={matches.set}
            choices={[
              { value: 'all', label: 'every condition is met' },
              { value: 'any', label: 'one condition is met' },
            ]}
          />
        </div>
        <Each of={conditions} by={(part) => part.key}>
          {(part) => <ConditionFields condition={part().value} onRemove={without(conditions, part().key)} />}
        </Each>
        <div>
          <Button class="btn-small" onClick={() => conditions.update((all) => [...all, keyed(blankCondition('subject'))])}>
            Add a condition
          </Button>{' '}
          <span class="muted small">{() => (conditions().length ? '' : 'Without a condition the rule applies to every message.')}</span>
        </div>
        <Each of={actions} by={(part) => part.key}>
          {(part) => <ActionFields act={part().value} direction={direction} onRemove={without(actions, part().key)} />}
        </Each>
        <div>
          <Button class="btn-small" onClick={() => actions.update((all) => [...all, keyed(blankAction('add_to_subject'))])}>
            Add an action
          </Button>
        </div>
        <CheckField label="Leave out the rules after this one when it applies" checked={stops} onChange={stops.set} />
        <CheckField label="The rule is on" checked={enabled} onChange={enabled.set} />
        {() => ruleProblem() && <p class="error-text" role="alert">{ruleProblem()}</p>}
        <Problem of={() => (ruleProblem() || refused().name || refused().direction ? undefined : save.error())} />
        <div class="row">
          <Button type="submit" variant="primary" busy={save.isBusy}>
            Save rule
          </Button>
          <Button onClick={onCancel}>Cancel</Button>
        </div>
      </form>
    </Card>
  );
}

export default function MailRules() {
  pageTitle('Mail rules');
  const list = loaded(() => company.mailRules());
  const editing = state<MailRule | 'new' | null>(null);
  const removing = state<MailRule | null>(null);
  const message = state('');
  const done = (text: string) => {
    message.set(text);
    list.reload();
  };
  const move = action(async (rule: MailRule, by: -1 | 1) => {
    const rules = list.data() ?? [];
    const from = rules.findIndex(({ id }) => id === rule.id);
    const to = from + by;
    if (from < 0 || to < 0 || to >= rules.length) return;
    const ordered = [...rules];
    ordered.splice(to, 0, ...ordered.splice(from, 1));
    for (const [order, { id, changedAt: _changedAt, ...body }] of ordered.entries()) {
      if (body.order !== order) await company.changeMailRule(id, { ...body, order });
    }
    list.reload();
  });
  const row = (rule: MailRule) => (
    <tr>
      <th scope="row">
        {rule.name}
        <div class="muted small">{describeRule(rule.rule)}</div>
      </th>
      <td>{rule.direction === 'incoming' ? 'Arriving' : 'Sent'}</td>
      <td>{rule.enabled ? <Chip tone="ok">on</Chip> : <Chip>off</Chip>}</td>
      <td>
        <div class="row">
          <Button class="btn-small" onClick={() => void move.run(rule, -1)} aria-label={`Move ${rule.name} up`} disabled={move.isBusy}>
            Up
          </Button>
          <Button class="btn-small" onClick={() => void move.run(rule, 1)} aria-label={`Move ${rule.name} down`} disabled={move.isBusy}>
            Down
          </Button>
          <Button class="btn-small" onClick={() => editing.set(rule)} aria-label={`Change ${rule.name}`}>
            Change
          </Button>
          <Button class="btn-small" variant="danger" onClick={() => removing.set(rule)} aria-label={`Delete ${rule.name}`}>
            Delete
          </Button>
        </div>
      </td>
    </tr>
  );
  return (
    <>
      <PageHeader
        title="Mail rules"
        subtitle="Rules for all mail of the company: notes under outgoing mail, warnings on mail from outside, copies, and mail that is refused or held."
        actions={
          <Button variant="primary" onClick={() => editing.set('new')}>
            New rule
          </Button>
        }
      />
      <DoneNote of={message} />
      {() => {
        const rule = editing();
        if (!rule) return null;
        const saved = (changed: MailRule) => {
          editing.set(null);
          done(`"${changed.name}" was saved.`);
        };
        return <RuleForm rule={rule === 'new' ? undefined : rule} order={list.data()?.length ?? 0} onDone={saved} onCancel={() => editing.set(null)} />;
      }}
      <WhenLoaded of={list}>
        {(rules) => (
          <Card title="Rules, in the order they are applied">
            <Problem of={move.error} />
            <Listed items={rules} empty={() => <EmptyState title="No rules yet">Mail goes through unchanged.</EmptyState>}>
              {() => (
                <Table caption="Mail rules" columns={['Rule', 'Mail', 'State', ACTIONS]}>
                  <Each of={rules} by={(rule) => rule.id}>
                    {(rule) => () => row(rule())}
                  </Each>
                </Table>
              )}
            </Listed>
          </Card>
        )}
      </WhenLoaded>
      <Confirmation
        about={removing}
        title={(rule) => `Delete "${rule.name}"?`}
        confirmLabel="Delete rule"
        act={(rule) => company.removeMailRule(rule.id)}
        onDone={(rule) => done(`"${rule.name}" was deleted.`)}
      >
        {() => <p>Mail that arrives or is sent from now on is no longer changed by it.</p>}
      </Confirmation>
    </>
  );
}
