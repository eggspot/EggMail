import { Each, action, derived, loaded, state, untracked } from 'eggmail-ui';
import type { Child, Live, State } from 'eggmail-ui';
import { mail } from '../../api/mail';
import type { Folder, Label, Rule, RuleAction, RuleBody, RuleCondition, TextTest } from '../../api/types';
import { ProblemBanner } from '../../components/Banner';
import { Button, IconButton } from '../../components/Button';
import { DialogHead } from '../../components/DialogView';
import { CheckField, Field, TextArea } from '../../components/Field';
import { folderName } from '../../components/FolderIcon';
import { WhenLoaded } from '../../components/WhenLoaded';
import { useText } from '../../i18n';
import type { Texts } from '../../i18n';
import { observed } from '../../lib/observable';
import { TIMED_ROLES } from '../../lib/shapes';
import { useApp } from '../../state/app';
import { Choice } from './GeneralSettings';
import { MailboxCard, isManaged } from './MailboxCard';
import { PageHead } from './Settings';
import type { SettingsProps } from './Settings';

type Look = RuleCondition['look'];
type Deed = RuleAction['do'];

const LOOKS: Look[] = [
  'from', 'recipient', 'subject', 'body', 'attachment_name', 'has_attachment', 'is_external', 'is_from_list', 'larger_than', 'header',
];
const TESTS: TextTest[] = ['contains', 'contains_not', 'is', 'begins_with', 'ends_with'];
const DEEDS: Deed[] = ['move_to', 'label', 'mark_read', 'flag', 'delete', 'never_spam', 'forward'];
const MEBIBYTE = 1024 * 1024;

interface Places {
  folders: Folder[];
  labels: Label[];
}

function blankCondition(look: Look): RuleCondition {
  switch (look) {
    case 'has_attachment':
    case 'is_external':
    case 'is_from_list':
      return { look, value: true };
    case 'larger_than':
      return { look, bytes: 5 * MEBIBYTE };
    case 'header':
      return { look, name: '', test: 'contains', value: '' };
    default:
      return { look, test: 'contains', value: '' };
  }
}

function blankAction(kind: Deed, { folders, labels }: Places): RuleAction {
  switch (kind) {
    case 'move_to':
      return { do: kind, folderId: folders[0]?.id ?? '' };
    case 'label':
      return { do: kind, labelId: labels[0]?.id ?? '' };
    case 'forward':
      return { do: kind, addresses: [] };
    default:
      return { do: kind };
  }
}

function describeCondition(condition: RuleCondition, { rules }: Texts): string {
  const look = rules.looks[condition.look];
  switch (condition.look) {
    case 'has_attachment':
    case 'is_external':
    case 'is_from_list':
      return condition.value ? look : rules.not(look);
    case 'larger_than':
      return `${look} ${condition.bytes / MEBIBYTE} MB`;
    case 'header':
      return `${look} ${condition.name} ${rules.tests[condition.test]} “${condition.value}”`;
    default:
      return `${look} ${rules.tests[condition.test]} “${condition.value}”`;
  }
}

function describeAction(act: RuleAction, texts: Texts, { folders, labels }: Places): string {
  const name = texts.rules.deeds[act.do];
  if (act.do === 'forward') return `${name} ${act.addresses.join(', ')}`;
  if (act.do === 'label') return `${name} ${labels.find(({ id }) => id === act.labelId)?.name ?? texts.rules.gone}`;
  if (act.do !== 'move_to') return name;
  const folder = folders.find(({ id }) => id === act.folderId);
  return `${name} ${folder ? folderName(folder, texts) : texts.rules.gone}`;
}

export function describeRule({ rule }: RuleBody, texts: Texts, places: Places): string {
  const { rules } = texts;
  const when = rule.conditions.map((condition) => describeCondition(condition, texts)).join(rule.matches === 'all' ? rules.and : rules.or);
  return `${when} → ${rule.actions.map((act) => describeAction(act, texts, places)).join(', ')}`;
}

export function RuleSettings({ mailbox, onChooseMailbox }: SettingsProps) {
  const { settings, rules } = useText();
  const canChange = derived(() => isManaged(mailbox()));
  return (
    <>
      <PageHead title={settings.tabs.rules}>{rules.intro}</PageHead>
      <MailboxCard title={rules.all} mailbox={mailbox} onChooseMailbox={onChooseMailbox} needsManage>
        {(mailboxId) => <Rules mailboxId={mailboxId} canChange={canChange} />}
      </MailboxCard>
    </>
  );
}

function Rules({ mailboxId, canChange }: { mailboxId: string; canChange: Live<boolean> }) {
  const { store, labels, dialogs } = useApp();
  const texts = useText();
  const { rules: words } = texts;
  const list = loaded(async () => {
    const foldersKnown = store.folders(mailboxId) ? undefined : store.loadFolders(mailboxId).catch(() => undefined);
    const [rules] = await Promise.all([mail.rules(mailboxId), labels.refresh(mailboxId), foldersKnown]);
    return rules;
  });
  const isPossible = ({ role }: Folder) => role === null || !['drafts', 'sent', ...TIMED_ROLES].includes(role);
  const folders = observed(store, () => (store.folders(mailboxId) ?? []).filter(isPossible));
  const known = observed(labels, () => labels.of(mailboxId));
  const places = derived((): Places => ({ folders: folders(), labels: known() }));
  const change = action(async (work: () => Promise<unknown>) => {
    await work();
    list.reload();
  });
  const bodyOf = ({ name, enabled, order, rule }: Rule): RuleBody => ({ name, enabled, order, rule });
  const open = (rule?: Rule) => {
    const title = rule ? words.edit : words.create;
    const order = rule?.order ?? Math.max(-1, ...(list.data() ?? []).map((each) => each.order)) + 1;
    dialogs.show(title, (close) => (
      <RuleForm title={title} mailboxId={mailboxId} rule={rule} order={order} places={places} onSaved={list.reload} close={close} />
    ));
  };
  const remove = async (rule: Rule) => {
    const question = { title: words.delete, text: words.deleteText(rule.name), action: words.delete, isDanger: true };
    if (await dialogs.confirm(question)) await change.run(() => mail.removeRule(mailboxId, rule.id));
  };
  const moveUp = (rule: Rule) =>
    change.run(async () => {
      const all = list.data() ?? [];
      const from = all.findIndex(({ id }) => id === rule.id);
      const ordered = [...all];
      ordered.splice(Math.max(0, from - 1), 0, ...ordered.splice(from, 1));
      for (const [order, each] of ordered.entries()) {
        if (each.order !== order) await mail.replaceRule(mailboxId, each.id, { ...bodyOf(each), order });
      }
    });
  const isFixed = () => !canChange() || change.isBusy();
  return (
    <>
      <ProblemBanner error={change.error} />
      <WhenLoaded of={list} class="card-body">
        {(rules) => (
          <>
            {() => !rules().length && <p class="card-body muted">{words.none}</p>}
            <ul class="item-list">
              <Each of={rules} by={(rule) => rule.id}>
                {(rule, index) => (
                  <li class="item">
                    <input
                      type="checkbox"
                      role="switch"
                      class="switch"
                      aria-label={() => words.isOn(rule().name)}
                      checked={() => rule().enabled}
                      disabled={isFixed}
                      onChange={(event) => {
                        const enabled = event.currentTarget.checked;
                        void change.run(() => mail.replaceRule(mailboxId, rule().id, { ...bodyOf(rule()), enabled }));
                      }}
                    />
                    <span class="item-text">
                      <span class="item-title">{() => rule().name}</span>
                      <span class="item-sub">{() => describeRule(rule(), texts, places())}</span>
                    </span>
                    <IconButton
                      icon="chevron-up"
                      label={() => words.moveUp(rule().name)}
                      disabled={() => isFixed() || index() === 0}
                      onClick={() => void moveUp(rule())}
                    />
                    <IconButton icon="pencil" label={() => `${texts.edit}: ${rule().name}`} disabled={isFixed} onClick={() => open(rule())} />
                    <IconButton icon="trash" label={() => `${words.delete}: ${rule().name}`} disabled={isFixed} onClick={() => void remove(rule())} />
                  </li>
                )}
              </Each>
            </ul>
          </>
        )}
      </WhenLoaded>
      <div class="card-foot">
        <Button kind="primary" icon="plus" disabled={() => isFixed() || !list.data()} onClick={() => open()}>
          {words.create}
        </Button>
      </div>
    </>
  );
}

interface Part<T> {
  key: number;
  value: State<T>;
}

let partsMade = 0;
function partOf<T>(value: T): Part<T> {
  partsMade += 1;
  return { key: partsMade, value: state(value) };
}

interface RuleFormProps {
  title: string;
  mailboxId: string;
  rule?: Rule;
  order: number;
  places: Live<Places>;
  onSaved: () => void;
  close: () => void;
}

function RuleForm({ title, mailboxId, rule, order, places, onSaved, close }: RuleFormProps) {
  const texts = useText();
  const { rules: words } = texts;
  const name = state(rule?.name ?? '');
  const matches = state(rule?.rule.matches ?? 'all');
  const stops = state(rule?.rule.stops ?? false);
  const conditions = state((rule?.rule.conditions ?? [blankCondition('from')]).map(partOf));
  const actions = state((rule?.rule.actions ?? [blankAction('move_to', places())]).map(partOf));
  const save = action(async () => {
    const body: RuleBody = {
      name: name().trim(),
      enabled: rule?.enabled ?? true,
      order,
      rule: {
        matches: matches(),
        conditions: conditions().map(({ value }) => value()),
        actions: actions().map(({ value }) => value()),
        stops: stops(),
      },
    };
    if (rule) await mail.replaceRule(mailboxId, rule.id, body);
    else await mail.createRule(mailboxId, body);
    onSaved();
    close();
  });
  const isSendable = derived(() => name().trim() !== '' && conditions().length > 0 && actions().length > 0);
  const remove = <T,>(parts: State<Part<T>[]>, key: number) => () => parts.update((all) => all.filter((part) => part.key !== key));
  return (
    <form
      onSubmit={(event) => {
        event.preventDefault();
        if (isSendable()) void save.run();
      }}
    >
      <DialogHead title={title} onClose={close} />
      <ProblemBanner error={save.error} />
      <Field label={words.name} placeholder={words.example} maxLength={100} autofocus value={name} onChangeText={name.set} />
      <Choice
        label={words.when}
        value={matches}
        options={[
          ['all', words.every],
          ['any', words.any],
        ]}
        onChoose={matches.set}
      />
      <Each of={conditions} by={(part) => part.key}>
        {(part) => <ConditionPart condition={part().value} onRemove={remove(conditions, part().key)} />}
      </Each>
      <div>
        <Button size="sm" icon="plus" onClick={() => conditions.update((all) => [...all, partOf(blankCondition('subject'))])}>
          {words.addCondition}
        </Button>
      </div>
      <p class="label">{words.then}</p>
      <Each of={actions} by={(part) => part.key}>
        {(part) => <ActionPart act={part().value} places={places} onRemove={remove(actions, part().key)} />}
      </Each>
      <div>
        <Button size="sm" icon="plus" onClick={() => actions.update((all) => [...all, partOf(blankAction('mark_read', places()))])}>
          {words.addAction}
        </Button>
      </div>
      <CheckField label={words.stops} isOn={stops} onChange={stops.set} />
      <div class="button-row button-row-end">
        <Button onClick={close}>{texts.cancel}</Button>
        <Button kind="primary" type="submit" disabled={() => !isSendable()} isBusy={save.isBusy}>
          {texts.save}
        </Button>
      </div>
    </form>
  );
}

function ConditionPart({ condition, onRemove }: { condition: State<RuleCondition>; onRemove: () => void }) {
  const { rules: words } = useText();
  const look = derived(() => condition().look);
  const change = (patch: object) => condition.update((before) => ({ ...before, ...patch }) as RuleCondition);
  const details = (): Child => {
    look();
    const current = untracked(condition);
    switch (current.look) {
      case 'has_attachment':
      case 'is_external':
      case 'is_from_list':
        return (
          <Choice
            label={words.isSo}
            value={() => ((condition() as { value: boolean }).value ? 'yes' : 'no')}
            options={[
              ['yes', words.yes],
              ['no', words.no],
            ]}
            onChoose={(value) => change({ value: value === 'yes' })}
          />
        );
      case 'larger_than':
        return (
          <Field
            label={words.megabytes}
            type="number"
            min={0}
            step="0.1"
            value={current.bytes / MEBIBYTE}
            onChangeText={(text) => change({ bytes: Math.max(0, Math.round(Number(text) * MEBIBYTE)) })}
          />
        );
      default:
        return (
          <>
            {current.look === 'header' && (
              <Field label={words.header} maxLength={100} value={current.name} onChangeText={(name) => change({ name })} />
            )}
            <Choice
              label={words.test}
              value={() => (condition() as { test: TextTest }).test}
              options={TESTS.map((test) => [test, words.tests[test]])}
              onChoose={(test) => change({ test })}
            />
            <Field label={words.text} maxLength={500} value={current.value} onChangeText={(value) => change({ value })} />
          </>
        );
    }
  };
  return (
    <div class="rule-part">
      <Choice
        label={words.look}
        value={look}
        options={LOOKS.map((each) => [each, words.looks[each]])}
        onChoose={(next) => condition.set(blankCondition(next))}
      />
      {details}
      <IconButton icon="close" label={words.removeCondition} onClick={onRemove} />
    </div>
  );
}

function ActionPart({ act, places, onRemove }: { act: State<RuleAction>; places: Live<Places>; onRemove: () => void }) {
  const texts = useText();
  const { rules: words } = texts;
  const deed = derived(() => act().do);
  const change = (patch: object) => act.update((before) => ({ ...before, ...patch }) as RuleAction);
  const details = (): Child => {
    deed();
    const current = untracked(act);
    switch (current.do) {
      case 'move_to':
        return (
          <Choice
            label={words.folder}
            value={() => (act() as { folderId: string }).folderId}
            options={places().folders.map((folder) => [folder.id, folderName(folder, texts)])}
            onChoose={(folderId) => change({ folderId })}
          />
        );
      case 'label':
        return (
          <Choice
            label={words.label}
            value={() => (act() as { labelId: string }).labelId}
            options={places().labels.map(({ id, name }) => [id, name])}
            onChoose={(labelId) => change({ labelId })}
          />
        );
      case 'forward':
        return (
          <TextArea
            label={words.addresses}
            rows={2}
            value={current.addresses.join('\n')}
            onChangeText={(text) => change({ addresses: text.split(/[\s,;]+/).filter(Boolean) })}
          />
        );
      default:
        return null;
    }
  };
  const possible = () => DEEDS.filter((each) => each !== 'label' || places().labels.length > 0);
  return (
    <div class="rule-part">
      <Choice
        label={words.deed}
        value={deed}
        options={possible().map((each) => [each, words.deeds[each]])}
        onChoose={(next) => act.set(blankAction(next, places()))}
      />
      {details}
      <IconButton icon="close" label={words.removeAction} onClick={onRemove} />
    </div>
  );
}
