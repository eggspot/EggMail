import { Each, Show, action, derived, state } from 'eggmail-ui';
import type { Child, Live } from 'eggmail-ui';
import { mail } from '../../api/mail';
import type { ImportFolder, ImportState, Mailbox, MailImport } from '../../api/types';
import { Banner, ProblemBanner } from '../../components/Banner';
import { Button } from '../../components/Button';
import { Card } from '../../components/Card';
import { folderName } from '../../components/FolderIcon';
import { Icon } from '../../components/Icon';
import { useFormats, useText } from '../../i18n';
import type { Texts } from '../../i18n';
import { observed } from '../../lib/observable';
import { useApp } from '../../state/app';
import type { FileImport } from '../../state/fileImports';
import { FilePicker, RefusedFiles } from './ImportForms';
import type { Refused } from './ImportForms';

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

function timeLeftOf(job: Live<MailImport>): Live<number | null> {
  let first: Pace | null = null;
  return derived(() => {
    const { state: jobState, copiedMessages, skippedMessages, totalMessages } = job();
    if (jobState !== 'running') {
      first = null;
      return null;
    }
    const now = { at: Date.now(), done: copiedMessages + skippedMessages };
    first ??= now;
    return timeLeft(first, now, totalMessages);
  });
}

interface ImportJobProps {
  mailbox: Mailbox;
  job: Live<MailImport>;
  partBytes: number;
  onChanged: () => void;
}

export function ImportJob({ mailbox, job, partBytes, onChanged }: ImportJobProps) {
  const { dialogs, fileImports } = useApp();
  const texts = useText();
  const { imports } = texts;
  const { ago } = useFormats();
  const { id, source, name, createdAt } = job();
  const isFile = source === 'file';
  const sending = observed(fileImports, ({ running }) => (running?.importId === id ? running : null));
  const jobState = derived(() => job().state);
  const isPaused = derived(() => jobState() === 'paused');
  const isMoving = derived(() => jobState() === 'running' && (!isFile || sending() !== null));
  const change = action(async (step: 'pause' | 'resume' | 'cancel') => {
    await mail.changeImport(mailbox.id, id, step);
    if (step === 'cancel') fileImports.stop(id);
    onChanged();
  });
  const cancel = async () => {
    const question = { title: imports.cancelTitle, text: imports.cancelText, action: imports.cancelImport, isDanger: true };
    if (await dialogs.confirm(question)) void change.run('cancel');
  };
  const pauseButton = () =>
    isPaused() ? (
      <Button kind="primary" isBusy={change.isBusy} onClick={() => void change.run('resume')}>
        {imports.resume}
      </Button>
    ) : (
      <Button icon="pause" isBusy={change.isBusy} onClick={() => void change.run('pause')}>
        {imports.pause}
      </Button>
    );
  const trouble = () => {
    const { problem, nextTryAt, state: now } = job();
    if (problem === null || now === 'running') return null;
    return (
      <Banner kind="warn">
        {texts.reasons[problem] ?? problem} {nextTryAt && imports.triesAgain(ago(nextTryAt))}
      </Banner>
    );
  };
  return (
    <Card
      lead={
        <span class="item-icon">
          <Icon name="download" />
        </span>
      }
      title={`${imports.names[source]} · ${name}`}
      text={imports.startedAt(mailbox.address, ago(createdAt))}
      end={
        <span class={() => `tag ${STATE_TAGS[jobState()]}`}>
          <Icon name={() => (isMoving() ? 'spinner' : isPaused() ? 'pause' : 'clock')} size="sm" />
          {() => imports.states[jobState()]}
        </span>
      }
      foot={
        <>
          {!isFile && pauseButton}
          <Button kind="danger" onClick={() => void cancel()}>
            {imports.cancelImport}
          </Button>
        </>
      }
    >
      <div class="card-body">
        <ProblemBanner error={change.error} />
        {trouble}
        {isFile ? (
          <FileProgress mailboxId={mailbox.id} job={job} sending={sending} partBytes={partBytes} />
        ) : (
          <AccountProgress job={job} />
        )}
        <ul class="job-folders">
          <Each of={() => job().folders} by={(folder) => folder.name}>
            {(folder) => () => <FolderProgress folder={folder()} isMoving={isMoving()} />}
          </Each>
        </ul>
        <p class="hint">{isFile ? imports.keepOpen : imports.keepsRunning}</p>
      </div>
    </Card>
  );
}

function AccountProgress({ job }: { job: Live<MailImport> }) {
  const { imports } = useText();
  const { number, percent, duration } = useFormats();
  const left = timeLeftOf(job);
  const done = derived(() => job().copiedMessages + job().skippedMessages);
  const total = derived(() => job().totalMessages ?? 0);
  const isCounted = derived(() => job().totalMessages !== null);
  const counting = () => <p class="muted">{imports.counting}</p>;
  return (
    <Show when={isCounted} otherwise={counting}>
      {() => (
        <div class="job-progress">
          <div class="job-numbers">
            <span>
              <strong>{() => number(done())}</strong>
              {imports.of}
              <strong>{() => number(total())}</strong>
              {() => ` ${imports.messages} · ${percent(total() ? done() / total() : 1)}`}
            </span>
            {() => {
              const milliseconds = left();
              return milliseconds !== null && <span class="muted">{imports.left(duration(milliseconds))}</span>;
            }}
          </div>
          <progress class="progress" max={() => Math.max(1, total())} value={done} aria-label={imports.progress} />
        </div>
      )}
    </Show>
  );
}

interface FileProgressProps {
  mailboxId: string;
  job: Live<MailImport>;
  sending: Live<FileImport | null>;
  partBytes: number;
}

function FileProgress({ mailboxId, job, sending, partBytes }: FileProgressProps) {
  const { fileImports } = useApp();
  const { imports } = useText();
  const { number, percent } = useFormats();
  const refused = state<Refused>([]);
  const current = derived(() => sending()?.current);
  const upload = derived(() => job().upload?.file);
  const isWaitingForFiles = derived(() => sending()?.error !== undefined || sending() === null);
  return (
    <>
      <div class="job-progress">
        <div class="job-numbers">
          <span>{() => imports.copied(number(job().copiedMessages))}</span>
          <Show when={current}>
            {(file) => <span class="muted">{() => imports.sendingFile(file().name, percent(file().share))}</span>}
          </Show>
        </div>
        <Show when={current}>
          {(file) => <progress class="progress" max={1} value={() => file().share} aria-label={imports.progress} />}
        </Show>
      </div>
      <ProblemBanner error={() => sending()?.error} />
      {(): Child => sending()?.skipped.map((name) => <p class="hint">{imports.skippedFile(name)}</p>)}
      <RefusedFiles refused={refused} />
      {() => {
        if (!isWaitingForFiles()) return null;
        const file = upload();
        return (
          <FilePicker
            text={file ? imports.continueFile(file) : imports.filesText}
            onPick={(files) => void fileImports.continue(mailboxId, job(), files, partBytes).then(refused.set)}
          />
        );
      }}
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
