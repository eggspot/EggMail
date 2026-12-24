import { Each, Show, derived, loaded, state } from 'eggmail-ui';
import type { Live } from 'eggmail-ui';
import { mail } from '../../api/mail';
import type { Agent } from '../../api/types';
import { AiAddressAdvice } from '../../components/AiAddressDialog';
import { Banner } from '../../components/Banner';
import { Button } from '../../components/Button';
import { Card } from '../../components/Card';
import { Secret } from '../../components/CopyButton';
import { WhenLoaded } from '../../components/WhenLoaded';
import { useText } from '../../i18n';
import { problemText } from '../../lib/errors';
import { observed } from '../../lib/observable';
import { grantOf } from '../../lib/grants';
import { useApp } from '../../state/app';
import { ActivityTable } from './AiActivity';
import { AiConnection } from './AiConnection';
import { openGrantDialog } from './GrantDialog';
import { PageHead } from './Settings';

const FEW_ACTIONS = 10;
const MANY_ACTIONS = 200;

export function AiSettings() {
  const app = useApp();
  const { session, dialogs, toasts } = app;
  const texts = useText();
  const { settings, ai } = texts;
  const access = observed(session, ({ capabilities }) => capabilities?.aiAccess);
  const isOff = derived(() => !access());
  const agents = loaded(() => mail.agents());
  const hasAgents = derived(() => (agents.data()?.length ?? 0) > 0);
  const hasNone = derived(() => agents.data()?.length === 0);
  const made = state<Agent | null>(null);
  const shownAgent = state<Agent | null>(null);

  const createKey = () =>
    openGrantDialog(app, {
      title: ai.createKey,
      label: ai.createKey,
      save: async (grant) => {
        made.set(await mail.createAgent(grant));
        agents.reload();
      },
    });
  const edit = (agent: Agent) =>
    openGrantDialog(app, {
      title: ai.editPermissions,
      start: grantOf(agent),
      save: async (grant) => {
        await mail.changeAgent(agent.id, grant);
        agents.reload();
      },
    });
  const disconnect = async (agent: Agent) => {
    const { name, id } = agent;
    const question = { title: ai.disconnectTitle(name), text: ai.disconnectText, action: ai.disconnect, isDanger: true };
    if (!(await dialogs.confirm(question))) return;
    await mail.removeAgent(id).catch((problem: unknown) => toasts.show(problemText(problem, texts)));
    if (made()?.id === id) made.set(null);
    if (shownAgent()?.id === id) shownAgent.set(null);
    agents.reload();
  };

  return (
    <>
      <PageHead title={settings.tabs.ai}>{ai.intro}</PageHead>
      {() =>
        isOff() ? (
          <Banner kind="info">{ai.off}</Banner>
        ) : (
          <AiAddressAdvice title={ai.ownAddress} text={ai.ownAddressText} label={ai.createAddress} onCreated={() => undefined} />
        )
      }
      {() => {
        const agent = made();
        if (!agent?.key) return null;
        return (
          <Card title={ai.keyReady(agent.name)}>
            <div class="card-body">
              <Banner kind="ok">{ai.keyOnce}</Banner>
              <Secret text={agent.key} />
            </div>
          </Card>
        );
      }}
      <WhenLoaded of={agents}>
        {(known) => (
          <Each of={known} by={(agent) => agent.id}>
            {(agent) => () => (
              <AiConnection
                agent={agent()}
                onEdit={() => edit(agent())}
                onShowActivity={() => shownAgent.set(agent())}
                onDisconnect={() => void disconnect(agent())}
              />
            )}
          </Each>
        )}
      </WhenLoaded>
      <Show when={access}>
        {(offered) => (
          <Card
            title={ai.connect}
            text={() => hasNone() && ai.none}
            end={
              <Button icon="plus" onClick={createKey}>
                {ai.createKey}
              </Button>
            }
          >
            <div class="card-body">
              {() => <WhereToConnect url={offered().url} />}
              <p class="hint">{ai.keyInstead}</p>
            </div>
          </Card>
        )}
      </Show>
      <Show when={hasAgents}>
        {() => () => <Activity agents={() => agents.data() ?? []} only={shownAgent()} onShowAll={() => shownAgent.set(null)} />}
      </Show>
    </>
  );
}

function WhereToConnect({ url }: { url: string | null }) {
  const { ai } = useText();
  if (!url) return <p>{ai.connectKeyOnly}</p>;
  return (
    <>
      <p>{ai.connectText}</p>
      <Secret text={url} />
    </>
  );
}

function Activity({ agents, only, onShowAll }: { agents: Live<Agent[]>; only: Agent | null; onShowAll: () => void }) {
  const { ai } = useText();
  const limit = state(only ? MANY_ACTIONS : FEW_ACTIONS);
  const activity = loaded(() => mail.agentActivity(only?.id, limit()));
  const mayHaveMore = derived(() => only !== null || (limit() === FEW_ACTIONS && activity.data()?.length === FEW_ACTIONS));
  const showMore = only ? onShowAll : () => limit.set(MANY_ACTIONS);
  return (
    <Card
      title={only ? `${ai.activity} · ${only.name}` : ai.recent}
      end={
        <Show when={mayHaveMore}>
          {() => (
            <Button kind="ghost" size="sm" onClick={showMore}>
              {ai.seeAll}
            </Button>
          )}
        </Show>
      }
    >
      <WhenLoaded of={activity} class="card-body">
        {(known) => () => <ActivityTable activity={known()} agents={agents()} />}
      </WhenLoaded>
    </Card>
  );
}
