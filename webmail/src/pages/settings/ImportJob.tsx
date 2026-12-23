import { useRef } from 'preact/hooks';
import { mail } from '../../api/mail';
import type { ImportFolder, ImportState, Mailbox, MailImport } from '../../api/types';
import { Banner, ProblemBanner } from '../../components/Banner';
import { Button } from '../../components/Button';
import { Card } from '../../components/Card';
import { folderName } from '../../components/FolderIcon';
import { Icon } from '../../components/Icon';
import { useFormats, useText } from '../../i18n';
import type { Texts } from '../../i18n';
import { useAction } from '../../lib/hooks';
import { useObserved } from '../../lib/observable';
import { useApp } from '../../state/app';
import type { FileImport } from '../../state/fileImports';
import { FilePicker, RefusedFiles, useRefusedFiles } from './ImportForms';

const SHORTEST_SAMPLE_MS = 10_000;

export const STATE_TAGS: Record<ImportState, string> = {
  pending: 'tag-info',
  running: 'tag-info',
  paused: 'tag-warn',
  completed: 'tag-ok',
  failed: 'tag-bad',
  cancelled: '',
};

export function isActive({ state }: MailImport): boolean {
  return state === 'pending' || state === 'running' || state === 'paused';
}

export interface Pace {
  at: number;
  done: number;
}

export function timeLeft(first: Pace, now: Pace, total: number | null): number | null {
  const [elapsed, done] = [now.at - first.at, now.done - first.done];
  if (total === null || done <= 0 || elapsed < SHORTEST_SAMPLE_MS) return null;
  return (elapsed / done) * Math.max(0, total - now.done);
}

function useTimeLeft(job: MailImport): number | null {
  const first = useRef<Pace | null>(null);
  const now = { at: Date.now(), done: job.copiedMessages + job.skippedMessages };
  if (job.state !== 'running') {
    first.current = null;
    return null;
  }
  first.current ??= now;
  return timeLeft(first.current, now, job.totalMessages);
}

interface ImportJobProps {
  mailbox: Mailbox;
  job: MailImport;
  partBytes: number;
  onChanged: () => void;
}

export function ImportJob({ mailbox, job, partBytes, onChanged }: ImportJobProps) {
  const { dialogs, fileImports } = useApp();
  const texts = useText();
  const { imports } = texts;
  const { ago } = useFormats();
  const sending = useObserved(fileImports, (state) => (state.running?.importId === job.id ? state.running : null));
  const change = useAction(async (step: 'pause' | 'resume' | 'cancel') => {
    await mail.changeImport(mailbox.id, job.id, step);
    if (step === 'cancel') fileImports.stop(job.id);
    onChanged();
  });
  const cancel = async () => {
    const question = { title: imports.cancelTitle, text: imports.cancelText, action: imports.cancelImport, isDanger: true };
    if (await dialogs.confirm(question)) void change.run('cancel');
  };
  const isFile = job.source === 'file';
  const hasTrouble = job.problem !== null && job.state !== 'running';
  const isMoving = job.state === 'running' && (!isFile || sending !== null);
  return (
    <Card
      lead={
        <span class="item-icon">
          <Icon name="download" />
        </span>
      }
      title={`${imports.names[job.source]} · ${job.name}`}
      text={imports.startedAt(mailbox.address, ago(job.createdAt))}
      end={
        <span class={`tag ${STATE_TAGS[job.state]}`}>
          <Icon name={isMoving ? 'spinner' : job.state === 'paused' ? 'pause' : 'clock'} size="sm" />
          {imports.states[job.state]}
        </span>
      }
      foot={
        <>
          {!isFile && job.state !== 'paused' && (
            <Button icon="pause" isBusy={change.isBusy} onClick={() => void change.run('pause')}>
              {imports.pause}
            </Button>
          )}
          {!isFile && job.state === 'paused' && (
            <Button kind="primary" isBusy={change.isBusy} onClick={() => void change.run('resume')}>
              {imports.resume}
            </Button>
          )}
          <Button kind="danger" onClick={() => void cancel()}>
            {imports.cancelImport}
          </Button>
        </>
      }
    >
      <div class="card-body">
        <ProblemBanner error={change.error} />
        {hasTrouble && (
          <Banner kind="warn">
            {texts.reasons[job.problem ?? ''] ?? job.problem}{' '}
            {job.nextTryAt && imports.triesAgain(ago(job.nextTryAt))}
          </Banner>
        )}
        {isFile ? (
          <FileProgress mailbox={mailbox} job={job} sending={sending} partBytes={partBytes} />
        ) : (
          <AccountProgress job={job} />
        )}
        <ul class="job-folders">
          {job.folders.map((folder) => (
            <FolderProgress key={folder.name} folder={folder} isMoving={isMoving} />
          ))}
        </ul>
        <p class="hint">{isFile ? imports.keepOpen : imports.keepsRunning}</p>
      </div>
    </Card>
  );
}

function AccountProgress({ job }: { job: MailImport }) {
  const { imports } = useText();
  const { number, percent, duration } = useFormats();
  const left = useTimeLeft(job);
  const { totalMessages } = job;
  const done = job.copiedMessages + job.skippedMessages;
  if (totalMessages === null) return <p class="muted">{imports.counting}</p>;
  const share = totalMessages ? done / totalMessages : 1;
  return (
    <div class="job-progress">
      <div class="job-numbers">
        <span>
          <strong>{number(done)}</strong>
          {imports.of}
          <strong>{number(totalMessages)}</strong> {imports.messages} · {percent(share)}
        </span>
        {left !== null && <span class="muted">{imports.left(duration(left))}</span>}
      </div>
      <progress class="progress" value={done} max={Math.max(1, totalMessages)} aria-label={imports.progress} />
    </div>
  );
}

interface FileProgressProps {
  mailbox: Mailbox;
  job: MailImport;
  sending: FileImport | null;
  partBytes: number;
}

function FileProgress({ mailbox, job, sending, partBytes }: FileProgressProps) {
  const { fileImports } = useApp();
  const { imports } = useText();
  const { number, percent } = useFormats();
  const { refused, setRefused } = useRefusedFiles();
  const current = sending?.current;
  const isWaitingForFiles = !sending || sending.error !== undefined;
  return (
    <>
      <div class="job-progress">
        <div class="job-numbers">
          <span>{imports.copied(number(job.copiedMessages))}</span>
          {current && <span class="muted">{imports.sendingFile(current.name, percent(current.share))}</span>}
        </div>
        {current && <progress class="progress" value={current.share} max={1} aria-label={imports.progress} />}
      </div>
      {sending?.error !== undefined && <ProblemBanner error={sending?.error} />}
      {sending?.skipped.map((name) => (
        <p class="hint" key={name}>
          {imports.skippedFile(name)}
        </p>
      ))}
      <RefusedFiles refused={refused} />
      {isWaitingForFiles && (
        <FilePicker
          text={job.upload ? imports.continueFile(job.upload.file) : imports.filesText}
          onPick={(files) => void fileImports.continue(mailbox.id, job, files, partBytes).then(setRefused)}
        />
      )}
    </>
  );
}

function importedInto(folder: ImportFolder, texts: Texts): string {
  if (!folder.role) return folder.folder ?? folder.name;
  return folderName({ role: folder.role, name: folder.name }, texts);
}

function FolderProgress({ folder, isMoving }: { folder: ImportFolder; isMoving: boolean }) {
  const texts = useText();
  const { imports } = texts;
  const { number } = useFormats();
  const done = folder.copied + folder.skipped;
  const isRunning = isMoving && !folder.isDone && done > 0;
  const total = folder.total === null ? '' : number(folder.total);
  const numbers = folder.isDone
    ? number(done)
    : done > 0
      ? [number(done), total].filter(Boolean).join(' / ')
      : [imports.waitingFolder, total].filter(Boolean).join(' · ');
  return (
    <li>
      <Icon name={folder.isDone ? 'check' : isRunning ? 'spinner' : 'clock'} size="sm" />
      <span class="grow">{importedInto(folder, texts)}</span>
      <span class="muted">{numbers}</span>
    </li>
  );
}
