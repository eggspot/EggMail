import { Each } from 'eggmail-ui';
import type { Live } from 'eggmail-ui';
import type { AuditEntry } from '../api/companyTypes';
import { formatDateTime } from '../lib/format';
import { Table } from './ui';

const KINDS: Record<string, string> = { api_key: 'API key', admin_key: 'Admin key', assistant: 'AI connection', server: 'Server' };

function detailText(detail: Record<string, unknown>): string {
  const shown = (value: unknown) => (Array.isArray(value) ? value.join(', ') : typeof value === 'object' ? JSON.stringify(value) : String(value));
  return Object.entries(detail)
    .filter(([, value]) => value !== null && value !== '')
    .map(([name, value]) => `${name}: ${shown(value)}`)
    .join('; ');
}

export function AuditTable({ entries }: { entries: Live<AuditEntry[]> }) {
  const row = (entry: AuditEntry) => (
    <tr>
      <td>{formatDateTime(entry.at)}</td>
      <td>
        {entry.actor}
        <div class="muted small">{[KINDS[entry.actorKind], entry.address].filter(Boolean).join(', ')}</div>
      </td>
      <td>
        <code>{entry.action}</code>
      </td>
      <td>
        {entry.object ?? entry.objectId ?? ''}
        <div class="muted small">{detailText(entry.detail)}</div>
      </td>
    </tr>
  );
  return (
    <Table caption="Audit log" columns={['When', 'Who', 'What', 'Details']}>
      <Each of={entries} by={(entry) => entry.id}>
        {(entry) => () => row(entry())}
      </Each>
    </Table>
  );
}
