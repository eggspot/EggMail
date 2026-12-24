import { Each, Show, action, batch, derived, loaded, state } from 'eggmail-ui';
import type { Live } from 'eggmail-ui';
import { company } from '../../api/company';
import type { CompanyPolicy, FoundMail, LegalHold, MailSearch } from '../../api/companyTypes';
import { fieldErrors } from '../../api/errorMessages';
import type { Mailbox } from '../../api/types';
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
import { formatBytes, formatDateTime } from '../../lib/format';
import { pageTitle } from '../../lib/hooks';
import { endOfDay, startOfDay } from '../../lib/times';
import { useApp } from '../../state/app';

const daysOf = (text: string): number | null => (text.trim() ? Number(text) : null);

function RetentionForm({ policy, onSaved }: { policy: CompanyPolicy; onSaved: () => void }) {
  const mail = state(policy.keepsMailDays?.toString() ?? '');
  const discarded = state(policy.keepsDiscardedDays?.toString() ?? '');
  const audit = state(String(policy.keepsAuditDays));
  const save = action(async () => {
    await company.changePolicy({ keepsMailDays: daysOf(mail()), keepsDiscardedDays: daysOf(discarded()), keepsAuditDays: Number(audit()) });
    onSaved();
  });
  const refused = derived(() => fieldErrors(save.error()));
  const isExplained = derived(() => ['keepsMailDays', 'keepsDiscardedDays', 'keepsAuditDays'].some((field) => refused()[field]));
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
        <TextField label="Delete all mail after days" type="number" min={1} value={mail} onInput={mail.set} error={() => refused().keepsMailDays} hint="Empty: mail is kept." />
        <TextField label="Empty Spam and Trash after days" type="number" min={1} value={discarded} onInput={discarded.set} error={() => refused().keepsDiscardedDays} hint="Empty: people empty them." />
        <TextField label="Keep the audit log for days" type="number" min={1} value={audit} onInput={audit.set} error={() => refused().keepsAuditDays} />
      </div>
      <p class="muted small">Mail under a hold is never deleted by these rules.</p>
      <Problem of={() => (isExplained() ? undefined : save.error())} />
      <div>
        <Button type="submit" variant="primary" busy={save.isBusy}>
          Save
        </Button>
      </div>
    </form>
  );
}

function AddHold({ mailboxes, onAdded }: { mailboxes: Live<Mailbox[]>; onAdded: (hold: LegalHold) => void }) {
  const name = state('');
  const isForAll = state(true);
  const chosen = state<string[]>([]);
  const isForSome = derived(() => !isForAll());
  const add = action(async () => {
    const hold = await company.addHold(name().trim(), isForAll() ? [] : chosen());
    batch(() => {
      name.set('');
      chosen.set([]);
    });
    onAdded(hold);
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
      <div>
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
  const results = derived(() => (asked() ? found() : undefined));
  const choices = () => [{ value: '', label: 'Every mailbox' }, ...mailboxes().map(({ id, address }) => ({ value: id, label: address }))];
  const row = (mail: FoundMail) => (
    <tr>
      <td>{formatDateTime(mail.receivedAt)}</td>
      <td>{mail.mailbox}</td>
      <td>{mail.from ?? ''}</td>
      <td>
        {mail.subject || '(no subject)'} {mail.wasDeleted && <Chip tone="warn">deleted by its owner</Chip>}
        <div class="muted small">{mail.snippet}</div>
      </td>
      <td class="num">{formatBytes(mail.size)}</td>
      <td>
        <Button class="btn-small" onClick={() => void saveOne.run(mail)} aria-label={`Download ${mail.subject ?? 'message'}`} disabled={saveOne.isBusy}>
          Download
        </Button>
      </td>
    </tr>
  );
  return (
    <Card title="Search in the mail of the company">
      <p class="muted">Every search, every message you open and every export is written to the audit log.</p>
      <form
        class="form-grid"
        onSubmit={(e) => {
          e.preventDefault();
          void find.run();
        }}
        noValidate
      >
        <TextField label="Words" value={text} onInput={text.set} autocomplete="off" maxLength={200} />
        <TextField label="Sender" value={sender} onInput={sender.set} autocomplete="off" maxLength={200} />
        <SelectField label="Mailbox" value={mailboxId} onChange={mailboxId.set} choices={choices} />
        <TextField label="From" type="date" value={from} onInput={from.set} />
        <TextField label="Until" type="date" value={until} onInput={until.set} />
        <div class="row">
          <Button type="submit" variant="primary" busy={find.isBusy}>
            Search
          </Button>
          <Button onClick={() => void saveAll.run()} busy={saveAll.isBusy} disabled={() => !found().length}>
            Export what was found
          </Button>
        </div>
      </form>
      <Problem of={() => find.error() ?? saveOne.error() ?? saveAll.error() ?? more.error()} />
      <Listed items={results} empty={() => <EmptyState title="Nothing found" />}>
        {() => (
          <Table caption="Messages found" columns={['Arrived', 'Mailbox', 'From', 'Message', numeric('Size'), ACTIONS]}>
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
  const row = (hold: LegalHold) => (
    <tr>
      <th scope="row">{hold.name}</th>
      <td>{() => covered(hold)}</td>
      <td>
        {formatDateTime(hold.createdAt)}
        <div class="muted small">by {hold.createdBy}</div>
      </td>
      <td>{hold.releasedAt ? <Chip>released {formatDateTime(hold.releasedAt)}</Chip> : <Chip tone="info">holds</Chip>}</td>
      <td>
        {!hold.releasedAt && (
          <Button class="btn-small" variant="danger" onClick={() => releasing.set(hold)} aria-label={`Release ${hold.name}`}>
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
        {(rules) => (
          <Card title="How long things are kept">
            <RetentionForm policy={rules()} onSaved={() => message.set('Saved. Old mail is deleted within the next hour.')} />
          </Card>
        )}
      </WhenLoaded>
      <WhenLoaded of={holds}>
        {(list) => (
          <Card title="Legal holds">
            <p class="muted">Mail under a hold stays, even when its owner deletes it or the mailbox is deleted. People do not notice a hold.</p>
            <Listed items={list} empty={() => <EmptyState title="Nothing is held" />}>
              {() => (
                <Table caption="Legal holds" columns={['Hold', 'Mailboxes', 'Since', 'State', ACTIONS]}>
                  <Each of={list} by={(hold) => hold.id}>
                    {(hold) => () => row(hold())}
                  </Each>
                </Table>
              )}
            </Listed>
            <AddHold mailboxes={mailboxes} onAdded={(hold) => done(`"${hold.name}" holds mail from now on.`)} />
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
