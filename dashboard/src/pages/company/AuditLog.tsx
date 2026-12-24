import { action, batch, derived, state } from 'eggmail-ui';
import { company } from '../../api/company';
import type { AuditQuery } from '../../api/companyTypes';
import { AuditTable } from '../../components/AuditTable';
import { FilterBar } from '../../components/FilterBar';
import type { SetFilter } from '../../components/FilterBar';
import { SelectField } from '../../components/SelectField';
import { Button, Card, EmptyState, PageHeader, PagedList, Problem, TextField } from '../../components/ui';
import { AUDIT_SUBJECTS } from '../../lib/auditSentences';
import { saveBlob } from '../../lib/download';
import { loadedPages, pageTitle } from '../../lib/hooks';
import { endOfDay, startOfDay } from '../../lib/times';

export default function AuditLog() {
  pageTitle('Audit log');
  const [who, what, about, from, until] = [state(''), state(''), state(''), state(''), state('')];
  const asked = state<AuditQuery>({});
  const list = loadedPages((cursor) => company.audit({ ...asked(), cursor }));
  const search = () => asked.set({ actor: who().trim(), action: what(), object: about().trim(), from: startOfDay(from()), to: endOfDay(until()) });
  const filters = derived((): SetFilter[] => {
    const now = asked();
    const subject = AUDIT_SUBJECTS.find(({ value }) => value === now.action)?.label ?? '';
    const named: [string | undefined, string, typeof who][] = [
      [now.actor, `Who: ${now.actor}`, who],
      [now.action, subject, what],
      [now.object, `About: ${now.object}`, about],
      [now.from, `From ${from()}`, from],
      [now.to, `Until ${until()}`, until],
    ];
    const clear = (field: typeof who) => () =>
      batch(() => {
        field.set('');
        search();
      });
    return named.filter(([value]) => value).map(([, label, field]) => ({ label, clear: clear(field) }));
  });
  const save = action(async () => saveBlob(await company.downloadAudit(asked()), 'audit-log.csv'));
  const empty = () => () => (
    <EmptyState icon="log" title={filters().length ? 'Nothing matches' : 'Nothing yet'}>
      {filters().length ? 'Change the search above.' : 'Every change and every sign-in appears here from now on.'}
    </EmptyState>
  );
  return (
    <>
      <PageHeader
        title="Audit log"
        subtitle="Who changed what, who signed in, and who looked into whose mail. Entries cannot be changed."
        actions={
          <Button icon="download" onClick={() => void save.run()} busy={save.isBusy}>
            Download as CSV
          </Button>
        }
      />
      <Problem of={save.error} />
      <Card>
        <FilterBar label="Search the log" set={filters} onSearch={search}>
          <TextField label="Who" value={who} onInput={who.set} placeholder="Anyone" autocomplete="off" />
          <SelectField label="What" value={what} onChange={what.set} choices={AUDIT_SUBJECTS} />
          <TextField label="About" value={about} onInput={about.set} placeholder="A person, mailbox or domain" autocomplete="off" />
          <TextField label="From" type="date" value={from} onInput={from.set} />
          <TextField label="Until" type="date" value={until} onInput={until.set} />
        </FilterBar>
        <PagedList of={list} empty={empty}>
          {(items) => <AuditTable entries={items} />}
        </PagedList>
      </Card>
    </>
  );
}
