import { Each, derived } from 'eggmail-ui';
import type { Live } from 'eggmail-ui';
import { Icon } from '../../../web-shared/components/Icon';
import type { AuditEntry } from '../api/companyTypes';
import { detailText, sentenceOf } from '../lib/auditSentences';
import { dayName, timeOfDay } from '../lib/times';
import { Chip, Table } from './ui';

const KINDS: Record<string, string> = { api_key: 'API key', admin_key: 'Admin key', assistant: 'AI connection', server: 'Server' };
const COLUMNS = ['Time', 'What', 'About', 'Who', 'Details'];

interface Line {
  key: string;
  day?: string;
  entry?: AuditEntry;
}

function linesOf(entries: AuditEntry[]): Line[] {
  const lines: Line[] = [];
  let shownDay = '';
  for (const entry of entries) {
    const day = dayName(entry.at);
    if (day !== shownDay) lines.push({ key: `day-${day}`, day });
    shownDay = day;
    lines.push({ key: entry.id, entry });
  }
  return lines;
}

function DayRow({ day }: { day: string }) {
  return (
    <tr class="group-row">
      <td colSpan={COLUMNS.length}>{day}</td>
    </tr>
  );
}

function EntryRow({ entry }: { entry: AuditEntry }) {
  const { text, icon, mark } = sentenceOf(entry);
  const about = entry.object ?? '';
  const details = detailText(entry.detail);
  return (
    <tr>
      <td class="num cell-sub cell-aside">
        <time dateTime={entry.at}>{timeOfDay(entry.at)}</time>
      </td>
      <td class="cell-main">
        <span class="cell-icon">
          <Icon name={icon} />
          <span class="cell-title">
            {text} {mark && <Chip tone={mark.tone}>{mark.label}</Chip>}
          </span>
        </span>
      </td>
      <td class={about ? 'cell-line' : 'cell-minor'} data-label="About">
        <span>{about}</span>
      </td>
      <td class="cell-line" data-label="Who">
        <span class="cell-stack">
          <span>{entry.actor}</span>
          <span class="cell-sub only-desktop">{[KINDS[entry.actorKind], entry.address].filter(Boolean).join(', ')}</span>
        </span>
      </td>
      <td class={details ? 'cell-line cell-sub' : 'cell-minor'} data-label="Details">
        <span>{details}</span>
      </td>
    </tr>
  );
}

export function AuditTable({ entries }: { entries: Live<AuditEntry[]> }) {
  const lines = derived(() => linesOf(entries()));
  return (
    <Table caption="Audit log" class="audit-table" columns={COLUMNS}>
      <Each of={lines} by={(line) => line.key}>
        {(line) => () => {
          const { day, entry } = line();
          return entry ? <EntryRow entry={entry} /> : <DayRow day={day ?? ''} />;
        }}
      </Each>
    </Table>
  );
}
