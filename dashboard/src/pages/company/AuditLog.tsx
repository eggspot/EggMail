import { action, derived, state } from 'eggmail-ui';
import { company } from '../../api/company';
import type { AuditQuery } from '../../api/companyTypes';
import { AuditTable } from '../../components/AuditTable';
import { Button, Card, EmptyState, PageHeader, PagedList, Problem, TextField } from '../../components/ui';
import { saveBlob } from '../../lib/download';
import { loadedPages, pageTitle } from '../../lib/hooks';
import { endOfDay, startOfDay } from '../../lib/times';

export default function AuditLog() {
  pageTitle('Audit log');
  const [who, what, about, from, until] = [state(''), state(''), state(''), state(''), state('')];
  const asked = state<AuditQuery>({});
  const list = loadedPages((cursor) => company.audit({ ...asked(), cursor }));
  const isFiltered = derived(() => Object.values(asked()).some(Boolean));
  const save = action(async () => saveBlob(await company.downloadAudit(asked()), 'audit-log.csv'));
  const search = (e: Event) => {
    e.preventDefault();
    asked.set({ actor: who().trim(), action: what().trim(), object: about().trim(), from: startOfDay(from()), to: endOfDay(until()) });
  };
  const empty = () => () => (
    <EmptyState title={isFiltered() ? 'Nothing matches' : 'Nothing yet'}>
      {isFiltered() ? 'Change the search above.' : 'Every change and every sign-in appears here from now on.'}
    </EmptyState>
  );
  return (
    <>
      <PageHeader
        title="Audit log"
        subtitle="Who changed what, who signed in, and who looked into whose mail. Entries cannot be changed."
        actions={
          <Button onClick={() => void save.run()} busy={save.isBusy}>
            Download as CSV
          </Button>
        }
      />
      <Problem of={save.error} />
      <Card title="Search">
        <form class="form-grid" onSubmit={search} noValidate>
          <TextField label="Who" value={who} onInput={who.set} placeholder="anna@example.com" autocomplete="off" />
          <TextField label="What" value={what} onInput={what.set} placeholder="people, sign-in" autocomplete="off" hint="The beginning of the name of the change." />
          <TextField label="About" value={about} onInput={about.set} autocomplete="off" />
          <TextField label="From" type="date" value={from} onInput={from.set} />
          <TextField label="Until" type="date" value={until} onInput={until.set} />
          <div>
            <Button type="submit" variant="primary">
              Search
            </Button>
          </div>
        </form>
      </Card>
      <Card title="Entries">
        <PagedList of={list} empty={empty}>
          {(items) => <AuditTable entries={items} />}
        </PagedList>
      </Card>
    </>
  );
}
