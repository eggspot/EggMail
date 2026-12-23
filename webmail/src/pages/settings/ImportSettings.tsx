import { useLocation } from 'preact-iso';
import { useEffect, useState } from 'preact/hooks';
import { mail } from '../../api/mail';
import type { ImportSource, Mailbox, MailImport } from '../../api/types';
import { Banner, ProblemBanner } from '../../components/Banner';
import { Button } from '../../components/Button';
import { Card } from '../../components/Card';
import { Icon } from '../../components/Icon';
import type { IconName } from '../../components/Icon';
import { MailboxSelect } from '../../components/MailboxSelect';
import { LoadingLines } from '../../components/Placeholder';
import { canWrite } from '../../components/Rail';
import { useFormats, useText } from '../../i18n';
import { problemText } from '../../lib/errors';
import { useInterval, useLoaded } from '../../lib/hooks';
import { useObserved, useVersion } from '../../lib/observable';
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
  useVersion(store);
  const importing = useObserved(session, (state) => state.capabilities?.mailImport);
  const writable = store.mailboxes.filter(canWrite);
  const target = writable.find(({ id }) => id === mailbox.id) ?? writable[0];
  return (
    <>
      <PageHead title={settings.tabs.import}>{imports.intro}</PageHead>
      <ReturnedProblem />
      {!importing && <Banner kind="info">{imports.off}</Banner>}
      {target && (
        <ImportsOf
          key={target.id}
          mailbox={target}
          writable={writable}
          sources={importing?.sources ?? []}
          partBytes={importing?.partBytes ?? 0}
          onChooseMailbox={onChooseMailbox}
        />
      )}
    </>
  );
}

function ReturnedProblem() {
  const texts = useText();
  const { query, route } = useLocation();
  const [problem] = useState(query.importError);
  useEffect(() => {
    if (query.import || query.importError) route(settingsPath('import'), true);
  }, []);
  if (!problem) return null;
  return <Banner kind="bad">{texts.reasons[problem] ?? texts.problems[problem] ?? texts.unknownProblem}</Banner>;
}

interface ImportsOfProps {
  mailbox: Mailbox;
  writable: Mailbox[];
  sources: ImportSource[];
  partBytes: number;
  onChooseMailbox: (mailbox: Mailbox) => void;
}

function ImportsOf({ mailbox, writable, sources, partBytes, onChooseMailbox }: ImportsOfProps) {
  const { dialogs, toasts } = useApp();
  const texts = useText();
  const { imports } = texts;
  const { data, error, reload } = useLoaded(() => mail.imports(mailbox.id), [mailbox.id]);
  const active = data?.filter(isActive) ?? [];
  const earlier = data?.filter((each) => !isActive(each)) ?? [];
  useInterval(reload, POLL_MS, active.length > 0);

  const signInToMicrosoft = async (importId?: string) => {
    try {
      const { authorizationUrl } = await mail.startMicrosoftImport(mailbox.id, settingsPath('import'), importId);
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
      if (choice === 'files') return <FilesForm mailbox={mailbox} partBytes={partBytes} close={close} onStarted={done} />;
      return <AccountForm mailbox={mailbox} isGmail={choice === 'gmail'} close={close} onStarted={done} />;
    });
  };
  const runAgain = (each: MailImport) => {
    if (each.source === 'microsoft') return void signInToMicrosoft(each.id);
    dialogs.show(imports.runAgain, (close) => (
      <PasswordAgainForm
        mailbox={mailbox}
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
      {error !== undefined && <ProblemBanner error={error} onRetry={reload} />}
      {!data && !error && <LoadingLines />}
      {active.map((each) => (
        <ImportJob key={each.id} mailbox={mailbox} job={each} partBytes={partBytes} onChanged={reload} />
      ))}
      {sources.length > 0 && (
        <Card
          title={active.length ? imports.startAnother : imports.start}
          text={writable.length < 2 ? undefined : imports.into}
          end={<MailboxSelect label={imports.into} mailboxes={writable} value={mailbox.id} onChoose={onChooseMailbox} />}
        >
          <div class="card-body">
            <div class="source-grid">
              {SOURCES.filter(({ source }) => sources.includes(source)).map(({ choice, icon }) => (
                <button key={choice} class="source" type="button" onClick={() => start(choice)}>
                  <Icon name={icon} size="lg" />
                  <strong>{imports.sources[choice].title}</strong>
                  <span>{imports.sources[choice].text}</span>
                </button>
              ))}
            </div>
          </div>
        </Card>
      )}
      {earlier.length > 0 && (
        <Card title={imports.earlier}>
          <ul class="item-list">
            {earlier.map((each) => (
              <EarlierImport key={each.id} job={each} onRunAgain={each.source === 'file' ? null : () => runAgain(each)} />
            ))}
          </ul>
        </Card>
      )}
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
