import { Each, Show, action, batch, derived, loaded, state } from 'eggmail-ui';
import type { Live, Loaded } from 'eggmail-ui';
import { company } from '../../api/company';
import type { CompanyPolicy, FoundMail, LegalHold, MailSearch } from '../../api/companyTypes';
import { fieldErrors } from '../../api/errorMessages';
import type { Mailbox } from '../../api/types';
import { FilterBar } from '../../components/FilterBar';
import type { SetFilter } from '../../components/FilterBar';
import { NumberRow, SettingsForm } from '../../components/settings';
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
  IconButton,
  Listed,
  LoadMore,
  PageHeader,
  Problem,
  Table,
  TextField,
  WhenLoaded,
  numeric,
} from '../../components/ui';
import { everyMailbox } from '../../lib/allMailboxes';
import { saveBlob } from '../../lib/download';
import { draftOf } from '../../lib/draft';
import { formatBytes, formatDateTime } from '../../lib/format';
import { pageTitle } from '../../lib/hooks';
import { endOfDay, startOfDay } from '../../lib/times';
import { useApp } from '../../state/app';

const daysOf = (text: string): number | null => (text.trim() ? Number(text) : null);
const DAY_FIELDS = ['keepsMailDays', 'keepsDiscardedDays', 'keepsAuditDays'] as const;

function RetentionForm({ policy, known, onSaved }: { policy: Loaded<CompanyPolicy>; known: Live<CompanyPolicy>; onSaved: () => void }) {
  const days = draftOf(
    derived(() => ({
      keepsMailDays: known().keepsMailDays?.toString() ?? '',
      keepsDiscardedDays: known().keepsDiscardedDays?.toString() ?? '',
      keepsAuditDays: String(known().keepsAuditDays),
    })),
  );
  const save = action(async () => {
    const wanted = Object.entries(days.changes()).map(([field, text]) => [field, daysOf(text)]);
    policy.setData(await company.changePolicy(Object.fromEntries(wanted) as Partial<CompanyPolicy>));
    days.discard();
    onSaved();
  });
  const refused = derived(() => fieldErrors(save.error()));
  const field = (name: (typeof DAY_FIELDS)[number]) => ({ value: days.get(name), onInput: days.set(name), error: () => refused()[name] });
  return (
    <SettingsForm
      title="How long things are kept"
      about="Mail under a hold is never deleted by these rules."
      save={save}
      changeCount={days.count}
      onDiscard={days.discard}
      isExplained={() => DAY_FIELDS.some((name) => refused()[name])}
    >
      <NumberRow label="Delete all mail after" hint="Empty: mail is kept." unit="days" min={1} {...field('keepsMailDays')} />
      <NumberRow label="Empty Spam and Trash after" hint="Empty: people empty them." unit="days" min={1} {...field('keepsDiscardedDays')} />
      <NumberRow label="Keep the audit log for" unit="days" min={1} {...field('keepsAuditDays')} />
    </SettingsForm>
  );
}

function AddHold({ mailboxes, onAdded, onCancel }: { mailboxes: Live<Mailbox[]>; onAdded: (hold: LegalHold) => void; onCancel: () => void }) {
  const name = state('');
  const isForAll = state(true);
  const chosen = state<string[]>([]);
  const isForSome = derived(() => !isForAll());
  const add = action(async () => {
    onAdded(await company.addHold(name().trim(), isForAll() ? [] : chosen()));
  });
  const refused = derived(() => fieldErrors(add.error()));
  const toggle = (id: string, isOn: boolean) => chosen.update((ids) => (isOn ? [...ids, id] : ids.filter((other) => other !== id)));
  return (
    <form
      class="stack"
      onSubmit={(e) => {
        e.preventDefault();
        if (name().trim() && (isForAll() || chosen().length)) void add.run();
      }}
      noValidate
    >
      <TextField label="Name of the hold" value={name} onInput={name.set} error={() => refused().name} placeholder="Case 2027-01" maxLength={200} autocomplete="off" />
      <CheckField label="Every mailbox, also new ones" checked={isForAll} onChange={isForAll.set} />
      <Show when={isForSome}>
        {() => (
          <fieldset>
            <legend>Mailboxes</legend>
            <div class="stack scroll-list">
              <Each of={mailboxes} by={(mailbox) => mailbox.id}>
                {(mailbox) => (
                  <CheckField
                    label={mailbox().address}
                    checked={() => chosen().includes(mailbox().id)}
                    onChange={(isOn) => toggle(mailbox().id, isOn)}
                  />
                )}
              </Each>
            </div>
          </fieldset>
        )}
      </Show>
      <Problem of={() => (refused().name ? undefined : add.error())} />
      <div class="row end">
        <Button onClick={onCancel}>Cancel</Button>
        <Button type="submit" variant="primary" busy={add.isBusy} disabled={() => !name().trim() || (!isForAll() && !chosen().length)}>
          Hold this mail
        </Button>
      </div>
    </form>
  );
}

function MailFinder({ mailboxes }: { mailboxes: Live<Mailbox[]> }) {
  const [text, sender, mailboxId, from, until] = [state(''), state(''), state(''), state(''), state('')];
  const asked = state<MailSearch | null>(null);
  const found = state<FoundMail[]>([]);
  const cursor = state<string | null>(null);
  const find = action(async () => {
    const search: MailSearch = {
      text: text().trim() || undefined,
      from: sender().trim() || undefined,
      mailboxId: mailboxId() || undefined,
      after: startOfDay(from()),
      before: endOfDay(until()),
    };
    const page = await company.findMail(search);
    batch(() => {
      asked.set(search);
      found.set(page.items);
      cursor.set(page.next_cursor ?? null);
    });
  });
  const more = action(async () => {
    const page = await company.findMail({ ...asked(), cursor: cursor() ?? undefined });
    batch(() => {
      found.update((before) => [...before, ...page.items]);
      cursor.set(page.next_cursor ?? null);
    });
  });
  const saveOne = action(async (mail: FoundMail) => saveBlob(await company.downloadMessage(mail.mailboxId, mail.id), `${mail.subject ?? 'message'}.eml`));
  const saveAll = action(async () => saveBlob(await company.downloadMail(asked() ?? {}), 'messages.mbox'));
  const filters = derived((): SetFilter[] => {
    const now = asked();
    const clear = (field: typeof text) => () => {
      field.set('');
      void find.run();
    };
    const named: [string | undefined, string, typeof text][] = [
      [now?.text, `Words: ${now?.text}`, text],
      [now?.from, `Sender: ${now?.from}`, sender],
      [now?.mailboxId, 'One mailbox', mailboxId],
      [now?.after, `From ${from()}`, from],
      [now?.before, `Until ${until()}`, until],
    ];
    return named.filter(([value]) => value).map(([, label, field]) => ({ label, clear: clear(field) }));
  });
  const results = derived(() => (asked() ? found() : undefined));
  const choices = () => [{ value: '', label: 'Every mailbox' }, ...mailboxes().map(({ id, address }) => ({ value: id, label: address }))];
  const row = (mail: FoundMail) => (
    <tr>
      <td>
        <span class="cell-title">
          {mail.subject || '(no subject)'} {mail.wasDeleted && <Chip tone="warn">Deleted by its owner</Chip>}
        </span>
        <span class="cell-sub">{mail.snippet}</span>
      </td>
      <td>{mail.from ?? ''}</td>
      <td>{mail.mailbox}</td>
      <td class="cell-sub">{formatDateTime(mail.receivedAt)}</td>
      <td class="num">{formatBytes(mail.size)}</td>
      <td>
        <IconButton icon="download" label={`Download ${mail.subject ?? 'message'}`} onClick={() => void saveOne.run(mail)} disabled={saveOne.isBusy} />
      </td>
    </tr>
  );
  return (
    <Card title="Search in the mail of the company">
      <p class="muted small card-note">Every search, every message you open and every export is written to the audit log.</p>
      <FilterBar
        label="Search in the mail of the company"
        set={filters}
        onSearch={() => void find.run()}
        actions={
          <Button onClick={() => void saveAll.run()} busy={saveAll.isBusy} disabled={() => !found().length}>
            Export what was found
          </Button>
        }
        class="is-long"
      >
        <TextField label="Words" value={text} onInput={text.set} autocomplete="off" maxLength={200} />
        <TextField label="Sender" value={sender} onInput={sender.set} autocomplete="off" maxLength={200} />
        <SelectField label="Mailbox" value={mailboxId} onChange={mailboxId.set} choices={choices} />
        <TextField label="From" type="date" value={from} onInput={from.set} />
        <TextField label="Until" type="date" value={until} onInput={until.set} />
      </FilterBar>
      <Problem of={() => find.error() ?? saveOne.error() ?? saveAll.error() ?? more.error()} />
      <Listed items={results} empty={() => <EmptyState icon="search" title="Nothing found" />}>
        {() => (
          <Table caption="Messages found" columns={['Message', 'From', 'Mailbox', 'Arrived', numeric('Size'), ACTIONS]}>
            <Each of={found} by={(mail) => `${mail.mailboxId}/${mail.id}`}>
              {(mail) => () => row(mail())}
            </Each>
          </Table>
        )}
      </Listed>
      <LoadMore hasMore={() => cursor() !== null} busy={more.isBusy} onClick={() => void more.run()} />
    </Card>
  );
}

export default function Compliance() {
  pageTitle('Retention and holds');
  const { isAdmin } = useApp();
  const policy = loaded(() => company.policy());
  const holds = loaded(() => company.holds());
  const known = loaded(() => everyMailbox());
  const mailboxes = derived(() => known.data() ?? []);
  const releasing = state<LegalHold | null>(null);
  const message = state('');
  const done = (text: string) => {
    message.set(text);
    holds.reload();
  };
  const covered = (hold: LegalHold) =>
    hold.mailboxIds.length ? hold.mailboxIds.map((id) => mailboxes().find((mailbox) => mailbox.id === id)?.address ?? id).join(', ') : 'Every mailbox';
  const isAdding = state(false);
  const row = (hold: LegalHold) => (
    <tr>
      <th scope="row">{hold.name}</th>
      <td>{() => covered(hold)}</td>
      <td class="cell-sub">
        {formatDateTime(hold.createdAt)} by {hold.createdBy}
      </td>
      <td>
        <span class={`state ${hold.releasedAt ? 'state-off' : 'state-ok'}`}>{hold.releasedAt ? `Released ${formatDateTime(hold.releasedAt)}` : 'Holds'}</span>
      </td>
      <td>
        {!hold.releasedAt && (
          <Button variant="ghost" onClick={() => releasing.set(hold)} aria-label={`Release ${hold.name}`}>
            Release
          </Button>
        )}
      </td>
    </tr>
  );
  return (
    <>
      <PageHeader title="Retention and holds" subtitle="How long mail is kept, and mail that nobody may lose." />
      <DoneNote of={message} />
      <WhenLoaded of={policy}>
        {(rules) => <RetentionForm policy={policy} known={rules} onSaved={() => message.set('Saved. Old mail is deleted within the next hour.')} />}
      </WhenLoaded>
      <WhenLoaded of={holds}>
        {(list) => (
          <Card
            title="Legal holds"
            actions={
              <Button icon="plus" onClick={() => isAdding.set(true)}>
                New hold
              </Button>
            }
          >
            <p class="muted small card-note">Mail under a hold stays, even when its owner deletes it or the mailbox is deleted. People do not notice a hold.</p>
            <Listed items={list} empty={() => <EmptyState icon="hourglass" title="Nothing is held" />}>
              {() => (
                <Table caption="Legal holds" columns={['Hold', 'Mailboxes', 'Since', 'State', ACTIONS]}>
                  <Each of={list} by={(hold) => hold.id}>
                    {(hold) => () => row(hold())}
                  </Each>
                </Table>
              )}
            </Listed>
          </Card>
        )}
      </WhenLoaded>
      <Problem of={known.error} onRetry={known.reload} title="The mailboxes could not be loaded" />
      {() =>
        isAdmin() ? (
          <Card title="Search in the mail of the company">
            <p class="muted">Only administrators of the company search and read its mail. The operator of the server cannot.</p>
          </Card>
        ) : (
          <MailFinder mailboxes={mailboxes} />
        )
      }
      <Show when={isAdding}>
        {() => (
          <Dialog title="New hold" onClose={() => isAdding.set(false)}>
            <AddHold
              mailboxes={mailboxes}
              onCancel={() => isAdding.set(false)}
              onAdded={(hold) => {
                isAdding.set(false);
                done(`"${hold.name}" holds mail from now on.`);
              }}
            />
          </Dialog>
        )}
      </Show>
      <Confirmation
        about={releasing}
        title={(hold) => `Release "${hold.name}"?`}
        confirmLabel="Release hold"
        act={(hold) => company.releaseHold(hold.id)}
        onDone={(hold) => done(`"${hold.name}" was released.`)}
      >
        {() => <p>Mail its owners deleted meanwhile is deleted for good, unless another hold covers it. This cannot be undone.</p>}
      </Confirmation>
    </>
  );
}
