import { Each, loaded, state } from 'eggmail-ui';
import { api } from '../../api/endpoints';
import type { LinkedServer } from '../../api/types';
import { Button, Card, Confirmation, DoneNote, EmptyState, Listed, PageHeader, Table, WhenLoaded, numeric } from '../../components/ui';
import { formatBytes, formatDateTime, formatNumber, formatRelative } from '../../lib/format';
import { pageTitle } from '../../lib/hooks';

const COLUMNS = ['Server', 'Addresses', 'Last connected', numeric('Mail waiting'), numeric('Sent today'), 'Linked', 'Actions'];

function ServerRow({ server, onRemove }: { server: LinkedServer; onRemove: () => void }) {
  return (
    <tr>
      <th scope="row">
        {server.name}
        <div class="muted small">{server.domain}</div>
      </th>
      <td>
        {server.addresses.map((address) => (
          <div>
            <code>{address}</code>
          </div>
        ))}
      </td>
      <td>{server.lastConnectedAt ? formatRelative(server.lastConnectedAt) : 'Never'}</td>
      <td class="num">{server.waitingMessages ? `${formatNumber(server.waitingMessages)} (${formatBytes(server.waitingBytes)})` : '0'}</td>
      <td class="num">{formatNumber(server.sentToday)}</td>
      <td>{formatDateTime(server.createdAt)}</td>
      <td>
        <Button class="btn-small" variant="danger" onClick={onRemove} aria-label={`Remove ${server.name}`}>
          Remove
        </Button>
      </td>
    </tr>
  );
}

export default function LinkedServers() {
  pageTitle('Linked servers');
  const list = loaded(() => api.linkedServers());
  const removing = state<LinkedServer | null>(null);
  const message = state('');
  const empty = () => (
    <EmptyState title="No linked servers">
      People link a server of theirs by running <code>mta connect</code> on it.
    </EmptyState>
  );
  return (
    <>
      <PageHeader title="Linked servers" subtitle="Servers without a public address, at home or on a laptop, that receive and send mail through this one." />
      <DoneNote of={message} />
      <WhenLoaded of={list}>
        {(servers) => (
          <Card title="All linked servers">
            <Listed items={servers} empty={empty}>
              {() => (
                <Table caption="Linked servers" columns={COLUMNS}>
                  <Each of={servers} by={(server) => server.id}>
                    {(server) => () => <ServerRow server={server()} onRemove={() => removing.set(server())} />}
                  </Each>
                </Table>
              )}
            </Listed>
          </Card>
        )}
      </WhenLoaded>
      <Confirmation
        about={removing}
        title={(server) => `Remove ${server.name}?`}
        confirmLabel="Remove server"
        act={(server) => api.removeLinkedServer(server.id)}
        onDone={(server) => {
          message.set(`${server.name} was removed.`);
          list.reload();
        }}
      >
        {() => <p>The server can no longer receive or send mail through this one. Mail that still waits for it goes back to its senders.</p>}
      </Confirmation>
    </>
  );
}
