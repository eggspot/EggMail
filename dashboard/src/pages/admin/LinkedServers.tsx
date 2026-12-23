import { useState } from 'preact/hooks';
import { api } from '../../api/endpoints';
import type { LinkedServer } from '../../api/types';
import { Button, Card, ConfirmDialog, EmptyState, ErrorNotice, Loading, Notice, PageHeader } from '../../components/ui';
import { formatBytes, formatDateTime, formatNumber, formatRelative } from '../../lib/format';
import { useAction, useApi, useDocumentTitle } from '../../lib/hooks';

function ServerTable({ servers, onRemove }: { servers: LinkedServer[]; onRemove: (server: LinkedServer) => void }) {
  return (
    <div class="table-wrap">
      <table>
        <caption class="sr-only">Linked servers</caption>
        <thead>
          <tr>
            <th scope="col">Server</th>
            <th scope="col">Addresses</th>
            <th scope="col">Last connected</th>
            <th scope="col" class="num">
              Mail waiting
            </th>
            <th scope="col" class="num">
              Sent today
            </th>
            <th scope="col">Linked</th>
            <th scope="col">Actions</th>
          </tr>
        </thead>
        <tbody>
          {servers.map((server) => (
            <tr key={server.id}>
              <th scope="row">
                {server.name}
                <div class="muted small">{server.isShared ? `${server.domain} (shared)` : server.domain}</div>
              </th>
              <td>
                {server.addresses.map((address) => (
                  <div key={address}>
                    <code>{address}</code>
                  </div>
                ))}
              </td>
              <td>{server.lastConnectedAt ? formatRelative(server.lastConnectedAt) : 'Never'}</td>
              <td class="num">{server.waitingMessages ? `${formatNumber(server.waitingMessages)} (${formatBytes(server.waitingBytes)})` : '0'}</td>
              <td class="num">{formatNumber(server.sentToday)}</td>
              <td>{formatDateTime(server.createdAt)}</td>
              <td>
                <Button class="btn-small" variant="danger" onClick={() => onRemove(server)} aria-label={`Remove ${server.name}`}>
                  Remove
                </Button>
              </td>
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}

export default function LinkedServers(_props: Record<string, unknown>) {
  useDocumentTitle('Linked servers');
  const list = useApi(() => api.linkedServers(), []);
  const [removing, setRemoving] = useState<LinkedServer | null>(null);
  const [message, setMessage] = useState('');
  const remove = useAction(async (server: LinkedServer) => {
    await api.removeLinkedServer(server.id);
    setRemoving(null);
    setMessage(`${server.name} was removed.`);
    list.reload();
  });
  return (
    <>
      <PageHeader title="Linked servers" subtitle="Servers without a public address, at home or on a laptop, that receive and send mail through this one." />
      {message && <Notice tone="ok">{message}</Notice>}
      {list.loading && !list.data && <Loading />}
      {list.error !== undefined && <ErrorNotice error={list.error} onRetry={list.reload} />}
      {list.data && (
        <Card title="All linked servers">
          {list.data.length === 0 ? (
            <EmptyState title="No linked servers">
              People link a server of theirs by running <code>mta connect</code> on it.
            </EmptyState>
          ) : (
            <ServerTable servers={list.data} onRemove={setRemoving} />
          )}
        </Card>
      )}
      {removing && (
        <ConfirmDialog
          title={`Remove ${removing.name}?`}
          confirmLabel="Remove server"
          busy={remove.busy}
          error={remove.error}
          onCancel={() => {
            setRemoving(null);
            remove.clearError();
          }}
          onConfirm={() => void remove.run(removing)}
        >
          <p>The server can no longer receive or send mail through this one. Mail that still waits for it goes back to its senders.</p>
        </ConfirmDialog>
      )}
    </>
  );
}
