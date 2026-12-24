import { Each, Show, derived, every, loaded, untracked, useLocation } from 'eggmail-ui';
import type { Live } from 'eggmail-ui';
import { mail } from '../../api/mail';
import type { ImportSource, Mailbox, MailImport } from '../../api/types';
import { Banner } from '../../components/Banner';
import { Button } from '../../components/Button';
import { Card } from '../../components/Card';
import { Icon } from '../../components/Icon';
import type { IconName } from '../../components/Icon';
import { MailboxSelect } from '../../components/MailboxSelect';
import { WhenLoaded } from '../../components/WhenLoaded';
import { canWrite } from '../../components/Rail';
import { useFormats, useText } from '../../i18n';
import { problemText } from '../../lib/errors';
import { observed } from '../../lib/observable';
import { settingsPath } from '../../lib/places';
import { useApp } from '../../state/app';
import { AccountForm, FilesForm, PasswordAgainForm } from './ImportForms';
import { ImportJob, isActive, STATE_TAGS } from './ImportJob';
import { PageHead } from './Settings';
import type { SettingsProps } from './Settings';

const POLL_MS = 3_000;

type SourceChoice = 'gmail' | 'microsoft' | 'imap' | 'files';

const SOURCES: { choice: SourceChoice; source: ImportSource; icon: IconName }[] = [
  { choice: 'gmail', source: 'imap', icon: 'mail' },
  { choice: 'microsoft', source: 'microsoft', icon: 'key' },
  { choice: 'imap', source: 'imap', icon: 'globe' },
  { choice: 'files', source: 'file', icon: 'upload' },
];

export function ImportSettings({ mailbox, onChooseMailbox }: SettingsProps) {
  const { store, session } = useApp();
  const { settings, imports } = useText();
  const importing = observed(session, ({ capabilities }) => capabilities?.mailImport);
  const isOff = derived(() => !importing());
  const writable = observed(store, ({ mailboxes }) => mailboxes.filter(canWrite));
  const target = derived(() => writable().find(({ id }) => id === mailbox().id) ?? writable()[0]);
  const targetId = derived(() => target()?.id);
  return (
    <>
      <PageHead title={settings.tabs.import}>{imports.intro}</PageHead>
      <ReturnedProblem />
      {() => isOff() && <Banner kind="info">{imports.off}</Banner>}
      {() => {
        targetId();
        const { sources = [], partBytes = 0 } = importing() ?? {};
        const chosen = untracked(target);
        return (
          chosen && (
            <ImportsOf
              mailbox={chosen}
              writable={writable}
              sources={sources}
              partBytes={partBytes}
              onChooseMailbox={onChooseMailbox}
            />
          )
        );
      }}
    </>
  );
}

function ReturnedProblem() {
  const texts = useText();
  const { query, route } = useLocation();
  const { importError: problem, import: started } = query();
  if (started || problem) route(settingsPath('import'), true);
  if (!problem) return null;
  return <Banner kind="bad">{texts.reasons[problem] ?? texts.problems[problem] ?? texts.unknownProblem}</Banner>;
}

interface ImportsOfProps {
  mailbox: Mailbox;
  writable: Live<Mailbox[]>;
  sources: ImportSource[];
  partBytes: number;
  onChooseMailbox: (mailbox: Mailbox) => void;
}

function ImportsOf({ mailbox, writable, sources, partBytes, onChooseMailbox }: ImportsOfProps) {
  const { dialogs, toasts } = useApp();
  const texts = useText();
  const { imports } = texts;
  const { id: mailboxId } = mailbox;
  const jobs = loaded(() => mail.imports(mailboxId));
  const { reload } = jobs;
  const active = derived(() => jobs.data()?.filter(isActive) ?? []);
  const earlier = derived(() => jobs.data()?.filter((each) => !isActive(each)) ?? []);
  const hasActive = derived(() => active().length > 0);
  const hasEarlier = derived(() => earlier().length > 0);
  every(POLL_MS, reload, hasActive);

  const signInToMicrosoft = async (importId?: string) => {
    try {
      const { authorizationUrl } = await mail.startMicrosoftImport(mailboxId, settingsPath('import'), importId);
      window.location.assign(authorizationUrl);
    } catch (problem) {
      toasts.show(problemText(problem, texts));
    }
  };
  const start = (choice: SourceChoice) => {
    if (choice === 'microsoft') return void signInToMicrosoft();
    const { title } = imports.sources[choice];
    dialogs.show(title, (close) => {
      const done = () => {
        close();
        reload();
      };
      if (choice === 'files') return <FilesForm mailboxId={mailboxId} partBytes={partBytes} close={close} onStarted={done} />;
      return <AccountForm mailboxId={mailboxId} isGmail={choice === 'gmail'} close={close} onStarted={done} />;
    });
  };
  const runAgain = (each: MailImport) => {
    if (each.source === 'microsoft') return void signInToMicrosoft(each.id);
    dialogs.show(imports.runAgain, (close) => (
      <PasswordAgainForm
        mailboxId={mailboxId}
        started={each}
        close={close}
        onStarted={() => {
          close();
          reload();
        }}
      />
    ));
  };

  return (
    <>
      <WhenLoaded of={jobs}>
        {() => (
          <Each of={active} by={(job) => job.id}>
            {(job) => <ImportJob mailbox={mailbox} job={job} partBytes={partBytes} onChanged={reload} />}
          </Each>
        )}
      </WhenLoaded>
      {sources.length > 0 && (
        <Card
          title={() => (hasActive() ? imports.startAnother : imports.start)}
          text={() => writable().length > 1 && imports.into}
          end={<MailboxSelect label={imports.into} mailboxes={writable} value={() => mailboxId} onChoose={onChooseMailbox} />}
        >
          <div class="card-body">
            <div class="source-grid">
              {SOURCES.filter(({ source }) => sources.includes(source)).map(({ choice, icon }) => (
                <button class="source" type="button" onClick={() => start(choice)}>
                  <Icon name={icon} size="lg" />
                  <strong>{imports.sources[choice].title}</strong>
                  <span>{imports.sources[choice].text}</span>
                </button>
              ))}
            </div>
          </div>
        </Card>
      )}
      <Show when={hasEarlier}>
        {() => (
          <Card title={imports.earlier}>
            <ul class="item-list">
              <Each of={earlier} by={(job) => job.id}>
                {(job) => <EarlierImport job={job()} onRunAgain={job().source === 'file' ? null : () => runAgain(job())} />}
              </Each>
            </ul>
          </Card>
        )}
      </Show>
    </>
  );
}

const SOURCE_ICONS: Record<ImportSource, IconName> = { imap: 'globe', microsoft: 'key', file: 'file' };

function EarlierImport({ job, onRunAgain }: { job: MailImport; onRunAgain: (() => void) | null }) {
  const texts = useText();
  const { imports } = texts;
  const { day, number } = useFormats();
  const { leftOut, tooLarge, unreadable } = job.notCopied;
  const notes = [
    day(job.finishedAt ?? job.createdAt),
    imports.summary(number(job.copiedMessages), job.folders.length),
    leftOut > 0 && imports.notCopied.leftOut(number(leftOut)),
    tooLarge > 0 && imports.notCopied.tooLarge(number(tooLarge)),
    unreadable > 0 && imports.notCopied.unreadable(number(unreadable)),
  ];
  return (
    <li class="item">
      <span class="item-icon">
        <Icon name={SOURCE_ICONS[job.source]} />
      </span>
      <span class="item-text">
        <span class="item-title">
          {imports.names[job.source]} · {job.name}
          <span class={`tag ${STATE_TAGS[job.state]}`}>{imports.states[job.state]}</span>
        </span>
        <span class="item-sub">{notes.filter(Boolean).join(' · ')}</span>
        {job.state === 'failed' && job.problem && <span class="error-text">{texts.reasons[job.problem] ?? job.problem}</span>}
      </span>
      {onRunAgain && (
        <Button size="sm" icon="refresh" title={imports.runAgainHint} onClick={onRunAgain}>
          {imports.runAgain}
        </Button>
      )}
    </li>
  );
}
