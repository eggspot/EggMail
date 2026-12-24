import { Each, action, derived, loaded, state } from 'eggmail-ui';
import { company } from '../../api/company';
import type { SendingAddress } from '../../api/companyTypes';
import { fieldErrors } from '../../api/errorMessages';
import type { Tenant } from '../../api/types';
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
  PageHeader,
  Problem,
  RowMenu,
  Table,
  TextField,
  WhenLoaded,
} from '../../components/ui';
import { pageTitle } from '../../lib/hooks';
import { useApp } from '../../state/app';

const OWN = '';

function AddressForm({ address, onDone, onCancel }: { address?: SendingAddress; onDone: (address: SendingAddress) => void; onCancel: () => void }) {
  const [name, ip, hostName, enabled] = [
    state(address?.name ?? ''),
    state(address?.address ?? ''),
    state(address?.hostName ?? ''),
    state(address?.enabled ?? true),
  ];
  const save = action(() => {
    const body = { name: name().trim(), address: ip().trim(), hostName: hostName().trim(), enabled: enabled() };
    return address ? company.changeSendingAddress(address.id, body) : company.createSendingAddress(body);
  });
  const refused = derived(() => fieldErrors(save.error()));
  const isExplained = derived(() => ['name', 'address', 'hostName'].some((field) => refused()[field]));
  return (
    <form
      class="stack"
      onSubmit={async (e) => {
        e.preventDefault();
        const saved = await save.run();
        if (saved) onDone(saved);
      }}
      noValidate
    >
      <div class="form-grid">
        <TextField label="Name" value={name} onInput={name.set} error={() => refused().name} placeholder="Second address" maxLength={100} autocomplete="off" />
        <TextField label="IP address" value={ip} onInput={ip.set} error={() => refused().address} placeholder="192.0.2.25" autocomplete="off" spellcheck={false} />
        <TextField
          label="Name in DNS"
          value={hostName}
          onInput={hostName.set}
          error={() => refused().hostName}
          placeholder="out2.example.com"
          hint="Its A or AAAA record and the reverse DNS of the address must match."
          autocomplete="off"
          spellcheck={false}
        />
      </div>
      <CheckField label="The address is used" checked={enabled} onChange={enabled.set} />
      <Problem of={() => (isExplained() ? undefined : save.error())} />
      <div class="row end">
        <Button onClick={onCancel}>Cancel</Button>
        <Button type="submit" variant="primary" busy={save.isBusy}>
          {address ? 'Save address' : 'Add address'}
        </Button>
      </div>
    </form>
  );
}

export default function SendingAddresses() {
  pageTitle('Sending addresses');
  const { tenants } = useApp();
  const list = loaded(() => company.sendingAddresses());
  const editing = state<SendingAddress | null>(null);
  const removing = state<SendingAddress | null>(null);
  const message = state('');
  const isAdding = state(false);
  const done = (text: string) => {
    message.set(text);
    list.reload();
  };
  const choose = action(async (tenant: Tenant, id: string) => {
    await company.chooseSendingAddress(tenant.id, id || null);
    done(`${tenant.name} sends from ${id ? (list.data() ?? []).find((address) => address.id === id)?.address : 'the usual address'} within half a minute.`);
  });
  const chosenBy = (tenant: Tenant) => (list.data() ?? []).find((address) => address.tenants.includes(tenant.id))?.id ?? OWN;
  const choices = derived(() => [
    { value: OWN, label: 'The usual address of the server' },
    ...(list.data() ?? []).map(({ id, name, address }) => ({ value: id, label: `${name} (${address})` })),
  ]);
  const row = (address: SendingAddress) => (
    <tr>
      <th scope="row">{address.name}</th>
      <td>
        <code>{address.address}</code>
        {!address.isOnThisServer && (
          <div>
            <Chip tone="bad">not on this machine</Chip>
          </div>
        )}
      </td>
      <td>{address.hostName}</td>
      <td>
        <span class={`state ${address.enabled ? 'state-ok' : 'state-off'}`}>{address.enabled ? 'Used' : 'Off'}</span>
      </td>
      <td>
        <RowMenu
          about={`${address.name}`}
          actions={[
            { label: 'Change', icon: 'pencil', onChoose: () => editing.set(address), name: `Change ${address.name}` },
            { label: 'Delete', icon: 'trash', onChoose: () => removing.set(address), name: `Delete ${address.name}`, isDanger: true },
          ]}
        />
      </td>
    </tr>
  );
  return (
    <>
      <PageHeader
        title="Sending addresses"
        subtitle="More IP addresses to send from, so that one tenant's reputation does not touch another's."
        actions={
          <Button variant="primary" icon="plus" onClick={() => isAdding.set(true)}>
            New address
          </Button>
        }
      />
      <DoneNote of={message} />
      <WhenLoaded of={list}>
        {(addresses) => (
          <Card>
            <Listed items={addresses} empty={() => <EmptyState icon="mail" title="Only the usual address">Everything is sent from the address the system chooses.</EmptyState>}>
              {() => (
                <Table caption="Sending addresses" columns={['Name', 'Address', 'Name in DNS', 'State', ACTIONS]}>
                  <Each of={addresses} by={(address) => address.id}>
                    {(address) => () => row(address())}
                  </Each>
                </Table>
              )}
            </Listed>
          </Card>
        )}
      </WhenLoaded>
      {() => {
        const address = editing();
        if (!address && !isAdding()) return null;
        const close = () => {
          editing.set(null);
          isAdding.set(false);
        };
        const saved = (changed: SendingAddress) => {
          close();
          done(`${changed.address} was saved.`);
        };
        return (
          <Dialog title={address ? `Change ${address.name}` : 'New address'} onClose={close} isWide>
            <AddressForm address={address ?? undefined} onDone={saved} onCancel={close} />
          </Dialog>
        );
      }}
      <Card title="Who sends from where">
        <Problem of={choose.error} />
        <div class="form-grid">
          <Each of={tenants} by={(tenant) => tenant.id}>
            {(tenant) => (
              <SelectField label={tenant().name} value={() => chosenBy(tenant())} onChange={(id) => void choose.run(tenant(), id)} choices={choices} />
            )}
          </Each>
        </div>
        <p class="muted small">The SPF record of a tenant's domains has to name every address its mail is sent from.</p>
      </Card>
      <Confirmation
        about={removing}
        title={(address) => `Delete ${address.name}?`}
        confirmLabel="Delete address"
        act={(address) => company.removeSendingAddress(address.id)}
        onDone={(address) => done(`${address.address} was deleted.`)}
      >
        {() => <p>Tenants that sent from it use the usual address of the server again.</p>}
      </Confirmation>
    </>
  );
}
