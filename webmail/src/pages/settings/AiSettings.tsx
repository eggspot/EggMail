import { useState } from 'preact/hooks';
import { mail } from '../../api/mail';
import type { Agent, AgentActivity } from '../../api/types';
import { AiAddressAdvice } from '../../components/AiAddressDialog';
import { Banner, ProblemBanner } from '../../components/Banner';
import { Button } from '../../components/Button';
import { Card } from '../../components/Card';
import { Secret } from '../../components/CopyButton';
import { LoadingLines } from '../../components/Placeholder';
import { useText } from '../../i18n';
import { problemText } from '../../lib/errors';
import { useLoaded } from '../../lib/hooks';
import { useObserved } from '../../lib/observable';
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
  const access = useObserved(session, (state) => state.capabilities?.aiAccess);
  const agents = useLoaded(() => mail.agents(), []);
  const [made, setMade] = useState<Agent | null>(null);
  const [shownAgent, setShownAgent] = useState<Agent | null>(null);

  const createKey = () =>
    openGrantDialog(app, {
      title: ai.createKey,
      action: ai.createKey,
      save: async (grant) => {
        setMade(await mail.createAgent(grant));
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
    if (made?.id === id) setMade(null);
    if (shownAgent?.id === id) setShownAgent(null);
    agents.reload();
  };

  return (
    <>
      <PageHead title={settings.tabs.ai}>{ai.intro}</PageHead>
      {!access && <Banner kind="info">{ai.off}</Banner>}
      {access && (
        <AiAddressAdvice
          title={ai.ownAddress}
          text={ai.ownAddressText}
          action={ai.createAddress}
          onCreated={() => undefined}
        />
      )}
      {made?.key && (
        <Card title={ai.keyReady(made.name)}>
          <div class="card-body">
            <Banner kind="ok">{ai.keyOnce}</Banner>
            <Secret text={made.key} />
          </div>
        </Card>
      )}
      <ProblemBanner error={agents.error} onRetry={agents.reload} />
      {!agents.data && !agents.error && <LoadingLines />}
      {agents.data?.map((agent) => (
        <AiConnection
          key={agent.id}
          agent={agent}
          onEdit={() => edit(agent)}
          onShowActivity={() => setShownAgent(agent)}
          onDisconnect={() => void disconnect(agent)}
        />
      ))}
      {access && (
        <Card
          title={ai.connect}
          text={agents.data?.length === 0 ? ai.none : undefined}
          end={
            <Button icon="plus" onClick={createKey}>
              {ai.createKey}
            </Button>
          }
        >
          <div class="card-body">
            {access.url ? (
              <>
                <p>{ai.connectText}</p>
                <Secret text={access.url} />
              </>
            ) : (
              <p>{ai.connectKeyOnly}</p>
            )}
            <p class="hint">{ai.keyInstead}</p>
          </div>
        </Card>
      )}
      {!!agents.data?.length && (
        <Activity
          key={shownAgent?.id ?? 'all'}
          agents={agents.data}
          only={shownAgent}
          onShowAll={() => setShownAgent(null)}
        />
      )}
    </>
  );
}

function Activity({ agents, only, onShowAll }: { agents: Agent[]; only: Agent | null; onShowAll: () => void }) {
  const { ai } = useText();
  const [limit, setLimit] = useState(only ? MANY_ACTIONS : FEW_ACTIONS);
  const { data, error, reload } = useLoaded<AgentActivity[]>(() => mail.agentActivity(only?.id, limit), [limit]);
  const mayHaveMore = !only && data?.length === FEW_ACTIONS && limit === FEW_ACTIONS;
  const showMore = only ? onShowAll : () => setLimit(MANY_ACTIONS);
  return (
    <Card
      title={only ? `${ai.activity} · ${only.name}` : ai.recent}
      end={
        (only || mayHaveMore) && (
          <Button kind="ghost" size="sm" onClick={showMore}>
            {ai.seeAll}
          </Button>
        )
      }
    >
      {error !== undefined && (
        <div class="card-body">
          <ProblemBanner error={error} onRetry={reload} />
        </div>
      )}
      {!data && !error && (
        <div class="card-body">
          <LoadingLines />
        </div>
      )}
      {data && <ActivityTable activity={data} agents={agents} />}
    </Card>
  );
}
