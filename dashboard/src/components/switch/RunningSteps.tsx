import { Show, derived, state } from 'eggmail-ui';
import type { Live } from 'eggmail-ui';
import type { SwitchStatus } from '../../api/types';
import { formatNumber } from '../../lib/format';
import { stateLabel, stateText } from '../../lib/switchFlow';
import { Button, Chip, ConfirmDialog, Notice, Problem, Table, numeric } from '../ui';

export function RollbackControl({ onRollback, busy, error }: { onRollback: () => Promise<unknown>; busy: Live<boolean>; error: Live<unknown> }) {
  const isOpen = state(false);
  const close = () => isOpen.set(false);
  return (
    <>
      <Button variant="danger" onClick={() => isOpen.set(true)}>
        Roll back
      </Button>
      <Show when={isOpen}>
        {() => (
          <ConfirmDialog
            title="Roll back the switch?"
            confirmLabel="Roll back"
            busy={busy}
            error={error}
            onCancel={close}
            onConfirm={() => void onRollback().then(close)}
          >
            <p>
              This discards the data imported into the target, clears the transfer marks and the fence on the source, and resumes the source. Nothing was sent from the target, so no duplicates are possible.
            </p>
          </ConfirmDialog>
        )}
      </Show>
    </>
  );
}

interface ProgressStepProps {
  status: Live<SwitchStatus>;
  canRollback: Live<boolean>;
  onRollback: () => Promise<unknown>;
  busy: Live<boolean>;
  error: Live<unknown>;
}

export function ProgressStep({ status, canRollback, onRollback, busy, error }: ProgressStepProps) {
  const switchState = derived(() => status().state);
  const hasFailed = derived(() => switchState() === 'failed');
  return (
    <div class="stack">
      <p>
        {() => <Chip tone={hasFailed() ? 'bad' : 'info'}>{stateLabel(switchState())}</Chip>} {() => stateText(switchState())}
      </p>
      {() =>
        hasFailed() ? (
          <Notice tone="bad" title="The switch failed">
            {status().error || 'The server reported a failure.'} The source stays fenced. Roll back to resume it.
          </Notice>
        ) : (
          <Progress status={status()} />
        )
      }
      {() =>
        switchState() === 'fenced' && (
          <Notice tone="info">
            The source is fenced. At most one side may ever dispatch mail, so the source will not accept or send until you roll back, even after a restart. This page keeps updating on its own; you do not need to stay.
          </Notice>
        )
      }
      <Problem of={error} />
      <Show when={canRollback}>
        {() => (
          <div class="row">
            <RollbackControl onRollback={onRollback} busy={busy} error={error} />
            <span class="muted small">Rollback is available until you activate.</span>
          </div>
        )}
      </Show>
    </div>
  );
}

function Progress({ status }: { status: SwitchStatus }) {
  const p = status.progress;
  const percent = p && `${Math.round(p.percent)}%`;
  return (
    <div>
      <label for="switch-progress">
        Progress: {p?.phase ?? status.state}
        {percent && ` (${percent})`}
      </label>
      <progress id="switch-progress" max={100} value={p?.percent}>
        {percent}
      </progress>
      {p?.rowsDone !== undefined && p.rowsTotal !== undefined && (
        <p class="muted small">
          {formatNumber(p.rowsDone)} of {formatNumber(p.rowsTotal)} rows
        </p>
      )}
    </div>
  );
}

export function VerifyStep({
  status,
  canConfirm,
  onConfirm,
  onRollback,
  busy,
  error,
}: {
  status: SwitchStatus;
  canConfirm: boolean;
  onConfirm: () => void;
  onRollback: () => Promise<unknown>;
  busy: Live<boolean>;
  error: Live<unknown>;
}) {
  const report = status.verifyReport;
  const ok = report?.ok === true;
  return (
    <div class="stack">
      {report ? (
        <>
          <p>
            <Chip tone={ok ? 'ok' : 'bad'}>{ok ? 'verification passed' : 'verification failed'}</Chip> <Chip tone={report.checksumsOk ? 'ok' : 'bad'}>{report.checksumsOk ? 'checksums match' : 'checksum mismatch'}</Chip>
          </p>
          <Table
            caption="Row counts per table, expected from the manifest and actual in the target"
            columns={['Table', numeric('Expected'), numeric('Actual'), 'Result']}
          >
            {report.tables.map((t) => (
              <tr>
                <th scope="row">
                  <code>{t.table}</code>
                </th>
                <td class="num">{formatNumber(t.expected)}</td>
                <td class="num">{formatNumber(t.actual)}</td>
                <td>{t.expected === t.actual ? <Chip tone="ok">match</Chip> : <Chip tone="bad">differs</Chip>}</td>
              </tr>
            ))}
          </Table>
        </>
      ) : (
        <Notice tone="warn">The server did not return a verification report. Do not confirm; roll back or reload.</Notice>
      )}
      {ok ? (
        <Notice tone="info" title="Nothing is live yet">
          Confirming records your approval. The target still does not send mail until you activate it in the next step.
        </Notice>
      ) : (
        <Notice tone="bad" title="Do not continue">
          The target does not match the source. Only rollback is offered; the source resumes unchanged.
        </Notice>
      )}
      <Problem of={error} />
      <div class="row">
        {canConfirm && (
          <Button variant="primary" onClick={onConfirm} busy={busy}>
            Confirm the verified target
          </Button>
        )}
        <RollbackControl onRollback={onRollback} busy={busy} error={error} />
      </div>
    </div>
  );
}
