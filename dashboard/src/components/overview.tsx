import { derived, loaded, uniqueId } from 'eggmail-ui';
import type { Child, Live, Loaded } from 'eggmail-ui';
import { Icon } from '../../../web-shared/components/Icon';
import type { IconName } from '../../../web-shared/components/Icon';
import { company } from '../api/company';
import type { CompanyPerson, HeldMail } from '../api/companyTypes';
import { api } from '../api/endpoints';
import type { Domain, Page, TenantUsage } from '../api/types';
import { sentenceOf } from '../lib/auditSentences';
import { formatBytes, formatNumber, formatRelative } from '../lib/format';
import { Loading, Problem } from './ui';

export interface CompanyFacts {
  people?: Loaded<CompanyPerson[]>;
  domains?: Loaded<Domain[]>;
  held?: Loaded<Page<HeldMail>>;
  usage: Loaded<TenantUsage>;
  mayOpenMailboxes: boolean;
}

export function companyFacts(may: (scope: string) => boolean): CompanyFacts {
  return {
    people: may('people') ? loaded(() => company.people()) : undefined,
    domains: may('domains') ? loaded(() => api.domains()) : undefined,
    held: may('protection') ? loaded(() => company.quarantine()) : undefined,
    usage: loaded(() => api.usage()),
    mayOpenMailboxes: may('mailboxes'),
  };
}

interface OverviewCardProps {
  title: string;
  span: 'span-4' | 'span-8';
  mark?: Child;
  link?: { href: string; label: string };
  children: Child;
}

export function OverviewCard({ title, span, mark, link, children }: OverviewCardProps) {
  const headingId = uniqueId();
  return (
    <section class={`card ${span}`} aria-labelledby={headingId}>
      <div class="card-head">
        <h2 id={headingId}>{title}</h2>
        {mark}
        {link && (
          <a class="card-head-end" href={link.href}>
            {link.label}
          </a>
        )}
      </div>
      {children}
    </section>
  );
}

interface Task {
  icon: IconName;
  tone: 'warn' | 'bad' | 'info';
  title: string;
  about: string;
  href: string;
  action: string;
}

const counted = (count: number, one: string, many: string) => (count === 1 ? `1 ${one}` : `${formatNumber(count)} ${many}`);

function heldTask(page: Page<HeldMail> | undefined): Task[] {
  if (!page?.items.length) return [];
  const count = page.items.length;
  const oldest = page.items.reduce((first, mail) => (mail.receivedAt < first ? mail.receivedAt : first), page.items[0].receivedAt);
  return [
    {
      icon: 'spam',
      tone: 'warn',
      title: page.next_cursor ? `More than ${count} messages are held in quarantine` : `${counted(count, 'message is', 'messages are')} held in quarantine`,
      about: page.next_cursor ? 'Nobody gets them until you decide.' : `The oldest arrived ${formatRelative(oldest)}. Nobody gets them until you decide.`,
      href: '/quarantine',
      action: 'Review',
    },
  ];
}

function domainTask({ id, name, status, readyToSend, sendingPaused }: Domain): Task[] {
  const task = (tone: Task['tone'], title: string, about: string): Task[] => [{ icon: 'globe', tone, title: `${name}: ${title}`, about, href: `/domains/${id}`, action: 'Show records' }];
  if (status === 'failed' || sendingPaused) return task('bad', 'sending is paused', 'Its DNS records could not be verified.');
  if (status === 'temporary_failure') return task('warn', 'a DNS record is missing or changed', 'Sending goes on for now, and stops when it stays broken.');
  if (!readyToSend) return task('info', 'not ready to send', 'Publish its DNS records, then check them.');
  return [];
}

function secondStepTask(people: CompanyPerson[] | undefined): Task[] {
  const count = people?.filter(({ enabled, hasSecondFactor }) => enabled && !hasSecondFactor).length ?? 0;
  if (!count) return [];
  return [
    {
      icon: 'shield',
      tone: 'info',
      title: `${counted(count, 'person signs in', 'people sign in')} without a second step`,
      about: 'A stolen password is enough to read their mail.',
      href: '/people?show=unprotected',
      action: 'Show them',
    },
  ];
}

const TASK_TONES: Record<Task['tone'], number> = { bad: 0, warn: 1, info: 2 };

export function WaitingTasks({ facts: { people, domains, held } }: { facts: CompanyFacts }) {
  const sources = [people, domains, held].filter((source) => source !== undefined);
  const tasks = derived(() =>
    [...heldTask(held?.data()), ...(domains?.data() ?? []).flatMap(domainTask), ...secondStepTask(people?.data())].sort(
      (one, other) => TASK_TONES[one.tone] - TASK_TONES[other.tone],
    ),
  );
  const isWaiting = derived(() => sources.some((source) => source.data() === undefined && source.error() === undefined));
  const problem = derived(() => sources.map((source) => source.error()).find((error) => error !== undefined));
  return (
    <OverviewCard title="Waiting for you" span="span-8" mark={() => tasks().length > 0 && <span class="tag tag-warn">{tasks().length}</span>}>
      <Problem of={problem} title="Not everything could be checked" />
      {() => isWaiting() && <Loading label="Checking" />}
      {() => !isWaiting() && !tasks().length && problem() === undefined && <NothingWaits />}
      <ul class="task-list">
        {() =>
          tasks().map(({ icon, tone, title, about, href, action }) => (
            <li>
              <span class={`task-mark is-${tone}`}>
                <Icon name={icon} />
              </span>
              <div class="task-text">
                <strong>{title}</strong>
                <span>{about}</span>
              </div>
              <a class="btn btn-outline" href={href} aria-label={`${action}: ${title}`}>
                {action}
              </a>
            </li>
          ))
        }
      </ul>
    </OverviewCard>
  );
}

function NothingWaits() {
  return (
    <ul class="task-list">
      <li>
        <span class="task-mark is-ok">
          <Icon name="check" />
        </span>
        <div class="task-text">
          <strong>Nothing needs you</strong>
          <span>Held mail, DNS records that break and people without a second step appear here.</span>
        </div>
      </li>
    </ul>
  );
}

const NEARLY_FULL = 0.9;

export function StorageCard({ usage }: { usage: Loaded<TenantUsage> }) {
  const parts = ({ mailboxBytes, inboundBytes, historyBytes }: TenantUsage): [string, number][] => [
    ['Mail in mailboxes', mailboxBytes],
    ['Received mail of routes', inboundBytes],
    ['Message history', historyBytes],
  ];
  const Used = ({ known }: { known: TenantUsage }) => {
    const { mailboxBytes, quotaBytes } = known;
    return (
      <>
        <div class="card-body storage-figure">
          <p class="stat-value">
            {formatBytes(mailboxBytes)} <small>{quotaBytes === null ? 'in mailboxes, no limit' : `of ${formatBytes(quotaBytes)}`}</small>
          </p>
          {quotaBytes !== null && (
            <progress
              class={mailboxBytes > quotaBytes * NEARLY_FULL ? 'meter is-bad' : 'meter'}
              max={quotaBytes}
              value={Math.min(mailboxBytes, quotaBytes)}
              aria-label="Storage in use"
            />
          )}
        </div>
        <ul class="task-list">
          {parts(known).map(([label, bytes]) => (
            <li>
              <div class="task-text">{label}</div>
              <span class="task-time">{formatBytes(bytes)}</span>
            </li>
          ))}
        </ul>
      </>
    );
  };
  return (
    <OverviewCard title="Storage" span="span-4" link={{ href: '/usage', label: 'By mailbox' }}>
      <Problem of={usage.error} onRetry={usage.reload} />
      {() => {
        const known = usage.data();
        return known ? <Used known={known} /> : usage.error() === undefined && <Loading label="Loading storage" />;
      }}
    </OverviewCard>
  );
}

interface TileProps {
  href: string;
  icon: IconName;
  label: string;
  value: Live<number | undefined>;
  hint: Live<string>;
}

function Tile({ href, icon, label, value, hint }: TileProps) {
  return (
    <a class="card stat span-3" href={href}>
      <span class="stat-label">
        <Icon name={icon} size="sm" /> {label}
      </span>
      <span class="stat-value">{() => formatNumber(value())}</span>
      <span class="stat-hint">{() => value() !== undefined && hint()}</span>
    </a>
  );
}

export function CompanyTiles({ facts: { people, domains, held, usage, mayOpenMailboxes } }: { facts: CompanyFacts }) {
  const administrators = derived(() => people?.data()?.filter(({ role }) => role === 'tenant').length ?? 0);
  const troubled = derived(() => domains?.data()?.filter((domain) => domainTask(domain).length).length ?? 0);
  return (
    <>
      {people && (
        <Tile href="/people" icon="users" label="People" value={() => people.data()?.length} hint={() => counted(administrators(), 'administrator', 'administrators')} />
      )}
      {mayOpenMailboxes && (
        <Tile
          href="/mailboxes"
          icon="mailbox"
          label="Mailboxes"
          value={() => usage.data()?.mailboxCount}
          hint={() => counted(usage.data()?.messageCount ?? 0, 'message', 'messages')}
        />
      )}
      {domains && (
        <Tile
          href="/domains"
          icon="globe"
          label="Domains"
          value={() => domains.data()?.length}
          hint={() => (troubled() ? counted(troubled(), 'needs a look', 'need a look') : 'All in order')}
        />
      )}
      {held && (
        <Tile
          href="/quarantine"
          icon="spam"
          label="Held mail"
          value={() => held.data()?.items.length}
          hint={() => (held.data()?.next_cursor ? 'And more' : 'In quarantine now')}
        />
      )}
    </>
  );
}

const SHOWN_CHANGES = 5;

export function LatestChanges() {
  const latest = loaded(() => company.audit({}));
  return (
    <OverviewCard title="Latest changes" span="span-4" link={{ href: '/audit', label: 'Audit log' }}>
      <Problem of={latest.error} onRetry={latest.reload} />
      <ul class="task-list">
        {() =>
          latest.data()?.items.slice(0, SHOWN_CHANGES).map((entry) => (
            <li>
              <div class="task-text">
                <strong>{sentenceOf(entry).text}</strong>
                <span>{[entry.actor, entry.object].filter(Boolean).join(' · ')}</span>
              </div>
              <time class="task-time" dateTime={entry.at}>
                {formatRelative(entry.at)}
              </time>
            </li>
          ))
        }
      </ul>
      {() => latest.data()?.items.length === 0 && <p class="card-body muted">Nothing changed yet.</p>}
    </OverviewCard>
  );
}
