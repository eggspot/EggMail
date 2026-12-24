import type { ComponentChildren } from 'preact';
import { useEffect } from 'preact/hooks';
import type { Agent } from '../../api/types';
import { AiAvatar } from '../../components/Avatar';
import { Button } from '../../components/Button';
import { Card } from '../../components/Card';
import { Icon } from '../../components/Icon';
import { useFormats, useText } from '../../i18n';
import { useVersion } from '../../lib/observable';
import { APPROVALS, mailPath } from '../../lib/places';
import { useApp } from '../../state/app';

interface AiConnectionProps {
  agent: Agent;
  onEdit: () => void;
  onShowActivity: () => void;
  onDisconnect: () => void;
}

export function AiConnection({ agent, onEdit, onShowActivity, onDisconnect }: AiConnectionProps) {
  const { ai } = useText();
  const { day, ago } = useFormats();
  const { client, createdAt, lastUsedAt } = agent;
  const notes = client
    ? [client.isVerified ? client.host : [client.host, ai.unverified].filter(Boolean).join(', '), ai.connected(day(createdAt))]
    : [ai.agentKey, ai.created(day(createdAt))];
  notes.push(lastUsedAt ? ai.lastUsed(ago(lastUsedAt)) : ai.neverUsed);
  return (
    <Card
      lead={<AiAvatar />}
      title={agent.name}
      text={notes.filter(Boolean).join(' · ')}
      end={<WaitingDrafts agent={agent} />}
      foot={
        <>
          <Button onClick={onEdit}>{ai.editPermissions}</Button>
          <Button kind="ghost" onClick={onShowActivity}>
            {ai.activity}
          </Button>
          <Button kind="danger" class="push-end" onClick={onDisconnect}>
            {ai.disconnect}
          </Button>
        </>
      }
    >
      <div class="card-body">
        <Permissions agent={agent} />
      </div>
    </Card>
  );
}

function WaitingDrafts({ agent }: { agent: Agent }) {
  const { store } = useApp();
  const { ai } = useText();
  useVersion(store);
  const { mailboxIds } = agent;
  useEffect(() => {
    for (const id of mailboxIds) if (!store.approvals(id)) void store.refreshApprovals(id);
  }, [mailboxIds.join()]);
  const waiting = mailboxIds.map((id) => ({
    id,
    count: store.approvals(id)?.filter(({ connection }) => connection?.id === agent.id).length ?? 0,
  }));
  const count = waiting.reduce((sum, each) => sum + each.count, 0);
  const place = waiting.find((each) => each.count > 0);
  if (place) {
    return (
      <a class="tag tag-ai" href={mailPath(place.id, APPROVALS)}>
        <Icon name="spark" size="sm" />
        {ai.draftsWaiting(count)}
      </a>
    );
  }
  return agent.sending === 'direct' ? <span class="tag tag-warn">{ai.sendsDirectly}</span> : null;
}

function Permissions({ agent }: { agent: Agent }) {
  const { store } = useApp();
  const { ai } = useText();
  const { names } = useFormats();
  const addresses = agent.mailboxIds.map((id) => store.mailbox(id)?.address).filter((address) => address !== undefined);
  const sends = agent.sending !== 'never';
  const towards = {
    known_contacts: ai.recipients.known_contacts,
    anyone: ai.recipients.anyone,
    list: ai.recipients.list(names(agent.allowedRecipients)),
  };
  return (
    <dl class="perm-list">
      <Permission name={ai.permissions.mailboxes}>{names(addresses)}</Permission>
      <Allowed name={ai.permissions.read} isAllowed />
      <Allowed name={ai.permissions.drafts} isAllowed={agent.canDraft} />
      <Allowed name={ai.permissions.organize} isAllowed={agent.canOrganize} />
      <Permission name={ai.permissions.send} isOff={!sends}>
        {sends ? `${ai.sending[agent.sending]}, ${towards[agent.recipients]}` : ai.sending.never}
      </Permission>
      {sends && (
        <Permission name={ai.permissions.limit}>{ai.limit(agent.dailySendLimit, agent.sentToday)}</Permission>
      )}
    </dl>
  );
}

function Allowed({ name, isAllowed }: { name: string; isAllowed: boolean }) {
  const { ai } = useText();
  return (
    <Permission name={name} isOff={!isAllowed}>
      {isAllowed && <Icon name="check" size="sm" />}
      {isAllowed ? ai.allowed : ai.notAllowed}
    </Permission>
  );
}

function Permission({ name, isOff, children }: { name: string; isOff?: boolean; children: ComponentChildren }) {
  return (
    <div class="perm">
      <dt>{name}</dt>
      <dd class={isOff ? 'is-off' : undefined}>{children}</dd>
    </div>
  );
}
