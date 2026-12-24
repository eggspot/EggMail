import { Each, Show, action, derived, loaded, state, useLocation } from 'eggmail-ui';
import { api } from '../api/endpoints';
import { fieldErrors } from '../api/errorMessages';
import type { Domain } from '../api/types';
import { DomainStatusChip } from '../components/DnsRecordsTable';
import {
  ACTIONS,
  Button,
  Card,
  Chip,
  Confirmation,
  Dialog,
  EmptyState,
  IconButton,
  Listed,
  PageHeader,
  Problem,
  Table,
  TextField,
  WhenLoaded,
} from '../components/ui';
import { formatRelative } from '../lib/format';
import { pageTitle } from '../lib/hooks';

const HOST_RE = /^(?=.{1,253}$)([a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?\.)+([a-z]{2,63}|xn--[a-z0-9-]{1,58}[a-z0-9])$/i;

export function validateDomainName(value: string): string | undefined {
  const v = value.trim();
  if (!v) return 'Enter a domain name.';
  if (!HOST_RE.test(v)) return 'Enter a valid domain name such as mail.example.com (no scheme, path or spaces).';
  return undefined;
}

export default function Domains() {
  pageTitle('Domains');
  const { route } = useLocation();
  const known = loaded(() => api.domains());
  const name = state('');
  const clientError = state<string | undefined>(undefined);
  const isAdding = state(false);
  const toDelete = state<Domain | null>(null);
  const create = action((wanted: string) => api.createDomain(wanted));
  const serverError = derived(() => fieldErrors(create.error()).name);

  const submit = async (e: Event) => {
    e.preventDefault();
    const problem = validateDomainName(name());
    clientError.set(problem);
    if (problem) return;
    const created = await create.run(name().trim().toLowerCase());
    if (created) route(`/domains/${created.id}`);
  };
  const empty = () => (
    <EmptyState icon="globe" title="No domains yet">
      <p>Add your first domain, then publish the DNS records it shows.</p>
    </EmptyState>
  );

  return (
    <>
      <PageHeader
        title="Domains"
        subtitle="Mail can be sent from a domain once its DNS records are published."
        actions={
          <Button variant="primary" icon="plus" onClick={() => isAdding.set(true)}>
            Add domain
          </Button>
        }
      />
      <Card>
        <WhenLoaded of={known}>
          {(list) => (
            <Listed items={list} empty={empty}>
              {() => (
                <Table caption="Sending domains" columns={['Domain', 'Status', 'Sending', 'Last checked', ACTIONS]}>
                  <Each of={list} by={(domain) => domain.id}>
                    {(domain) => () => <DomainRow d={domain()} onDelete={() => toDelete.set(domain())} />}
                  </Each>
                </Table>
              )}
            </Listed>
          )}
        </WhenLoaded>
      </Card>

      <Show when={isAdding}>
        {() => (
          <Dialog title="Add a domain" onClose={() => isAdding.set(false)}>
            <form class="stack" onSubmit={submit} noValidate>
              <TextField
                label="Domain name"
                value={name}
                onInput={(typed) => {
                  name.set(typed);
                  clientError.set(undefined);
                }}
                error={() => clientError() ?? serverError()}
                hint="For example mail.example.com. The next page shows the DNS records to publish and checks them for you."
                autocomplete="off"
                autocapitalize="none"
                spellcheck={false}
              />
              <Problem of={() => (serverError() ? undefined : create.error())} />
              <div class="row end">
                <Button onClick={() => isAdding.set(false)}>Cancel</Button>
                <Button type="submit" variant="primary" busy={create.isBusy}>
                  Add domain
                </Button>
              </div>
            </form>
          </Dialog>
        )}
      </Show>
      <Confirmation
        about={toDelete}
        title={(domain) => `Delete ${domain.name}?`}
        confirmLabel="Delete domain"
        requirePhrase={(domain) => domain.name}
        act={(domain) => api.deleteDomain(domain.id)}
        onDone={known.reload}
      >
        {() => (
          <p>
            Mail can no longer be sent from this domain, and its DKIM key is deleted. DNS records you published stay in your DNS zone and should be removed there too.
          </p>
        )}
      </Confirmation>
    </>
  );
}

function DomainRow({ d, onDelete }: { d: Domain; onDelete: () => void }) {
  return (
    <tr>
      <td>
        <a class="cell-title" href={`/domains/${d.id}`}>
          {d.name}
        </a>
      </td>
      <td>
        <DomainStatusChip status={d.status} />
      </td>
      <td>{d.sendingPaused ? <Chip tone="bad">Paused</Chip> : <span class="state state-ok">Active</span>}</td>
      <td class="cell-sub">{formatRelative(d.lastCheckedAt)}</td>
      <td>
        <IconButton icon="trash" label={`Delete ${d.name}`} onClick={onDelete} />
      </td>
    </tr>
  );
}
