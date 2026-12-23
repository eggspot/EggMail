import { HttpError, daysAgo, minutesAgo, newId } from '../lib.mjs';

const seed = () => [
  { id: newId(), name: 'study', domain: 'home.example.net', isShared: true, addresses: ['anna@home.example.net'], waitingMessages: 0, waitingBytes: 0, sentToday: 4, createdAt: daysAgo(18), lastConnectedAt: minutesAgo(1) },
  { id: newId(), name: 'laptop', domain: 'garden.example.org', isShared: false, addresses: ['hello@garden.example.org', 'orders@garden.example.org'], waitingMessages: 12, waitingBytes: 3_460_000, sentToday: 0, createdAt: daysAgo(44), lastConnectedAt: daysAgo(3) },
];

export function register(r, state) {
  const servers = () => (state.shared.linkedServers ??= seed());

  r.get('/api/v1/admin/linked-servers', () => ({ items: servers(), next_cursor: null }));
  r.delete('/api/v1/admin/linked-servers/:id', (ctx) => {
    const at = servers().findIndex((server) => server.id === ctx.params.id);
    if (at < 0) throw new HttpError(404, 'not_found', 'Linked server not found.');
    servers().splice(at, 1);
  });
}
