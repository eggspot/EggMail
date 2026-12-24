import { Each, derived, loaded } from 'eggmail-ui';
import { mail } from '../../api/mail';
import type { LinkedServer } from '../../api/types';
import { Button } from '../../components/Button';
import { Card } from '../../components/Card';
import { CopyButton } from '../../components/CopyButton';
import { Icon } from '../../components/Icon';
import { WhenLoaded } from '../../components/WhenLoaded';
import { useFormats, useText } from '../../i18n';
import { problemText } from '../../lib/errors';
import { useApp } from '../../state/app';
import { LinkCodeForm } from '../connect/ConnectServer';
import { PageHead } from './Settings';

export function ServerSettings() {
  const { dialogs, toasts } = useApp();
  const texts = useText();
  const { settings, servers } = texts;
  const linked = loaded(() => mail.linkedServers());
  const hasNone = derived(() => linked.data()?.length === 0);
  const command = `mta connect ${window.location.origin}`;
  const unlink = async ({ id, name }: LinkedServer) => {
    const question = { title: servers.unlinkTitle(name), text: servers.unlinkText, action: servers.unlink, isDanger: true };
    if (!(await dialogs.confirm(question))) return;
    await mail.removeLinkedServer(id).catch((problem: unknown) => toasts.show(problemText(problem, texts)));
    linked.reload();
  };
  return (
    <>
      <PageHead title={settings.tabs.servers}>{servers.intro}</PageHead>
      <WhenLoaded of={linked}>
        {(known) => (
          <Each of={known} by={(server) => server.id}>
            {(server) => () => <Server server={server()} onUnlink={() => void unlink(server())} />}
          </Each>
        )}
      </WhenLoaded>
      <Card title={servers.enterCode} text={() => hasNone() && servers.none}>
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
            <div class="perm">
              <dt>{name}</dt>
              <dd>{value}</dd>
            </div>
          ))}
        </dl>
      </div>
    </Card>
  );
}
