import { mail } from '../../api/mail';
import type { LinkedServer } from '../../api/types';
import { ProblemBanner } from '../../components/Banner';
import { Button } from '../../components/Button';
import { Card } from '../../components/Card';
import { CopyButton } from '../../components/CopyButton';
import { Icon } from '../../components/Icon';
import { LoadingLines } from '../../components/Placeholder';
import { useFormats, useText } from '../../i18n';
import { problemText } from '../../lib/errors';
import { useLoaded } from '../../lib/hooks';
import { useApp } from '../../state/app';
import { LinkCodeForm } from '../connect/ConnectServer';
import { PageHead } from './Settings';

export function ServerSettings() {
  const { dialogs, toasts } = useApp();
  const texts = useText();
  const { settings, servers } = texts;
  const { data, error, reload } = useLoaded(() => mail.linkedServers(), []);
  const command = `mta connect ${window.location.origin}`;
  const unlink = async ({ id, name }: LinkedServer) => {
    const question = { title: servers.unlinkTitle(name), text: servers.unlinkText, action: servers.unlink, isDanger: true };
    if (!(await dialogs.confirm(question))) return;
    await mail.removeLinkedServer(id).catch((problem: unknown) => toasts.show(problemText(problem, texts)));
    reload();
  };
  return (
    <>
      <PageHead title={settings.tabs.servers}>{servers.intro}</PageHead>
      <ProblemBanner error={error} onRetry={reload} />
      {!data && !error && <LoadingLines />}
      {data?.map((server) => (
        <Server key={server.id} server={server} onUnlink={() => void unlink(server)} />
      ))}
      <Card title={servers.enterCode} text={data?.length === 0 ? servers.none : undefined}>
        <div class="card-body">
          <p>{servers.howTo}</p>
          <div class="secret">
            <code>{command}</code>
            <CopyButton text={command} />
          </div>
          <LinkCodeForm />
        </div>
      </Card>
    </>
  );
}

function Server({ server, onUnlink }: { server: LinkedServer; onUnlink: () => void }) {
  const { servers } = useText();
  const { day, ago, bytes, number, names } = useFormats();
  const rows: [string, string][] = [
    [servers.addresses, names(server.addresses)],
    [servers.waiting, servers.waitingMail(server.waitingMessages, bytes(server.waitingBytes))],
    [servers.sentToday, number(server.sentToday)],
  ];
  return (
    <Card
      lead={
        <span class="item-icon">
          <Icon name="globe" />
        </span>
      }
      title={server.name}
      text={`${servers.linked(day(server.createdAt))} · ${servers.lastConnected(ago(server.lastConnectedAt))}`}
      end={
        <Button kind="danger" size="sm" onClick={onUnlink}>
          {servers.unlink}
        </Button>
      }
    >
      <div class="card-body">
        <dl class="perm-list">
          {rows.map(([name, value]) => (
            <div class="perm" key={name}>
              <dt>{name}</dt>
              <dd>{value}</dd>
            </div>
          ))}
        </dl>
      </div>
    </Card>
  );
}
