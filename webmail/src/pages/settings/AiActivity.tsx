import type { Agent, AgentActivity } from '../../api/types';
import { useFormats, useText } from '../../i18n';

export function ActivityTable({ activity, agents }: { activity: AgentActivity[]; agents: Agent[] }) {
  const { ai } = useText();
  const { messageTime, fullTime } = useFormats();
  if (!activity.length) {
    return (
      <div class="card-body">
        <p class="muted">{ai.noActivity}</p>
      </div>
    );
  }
  const nameOf = (agentId: string) => agents.find((agent) => agent.id === agentId)?.name ?? '';
  return (
    <div class="table-scroll">
      <table class="log">
        <thead>
          <tr>
            <th>{ai.columns.time}</th>
            <th>{ai.columns.connection}</th>
            <th>{ai.columns.action}</th>
          </tr>
        </thead>
        <tbody>
          {activity.map((each) => (
            <tr key={each.id}>
              <td>
                <time dateTime={each.at} title={fullTime(each.at)}>
                  {messageTime(each.at)}
                </time>
              </td>
              <td>{nameOf(each.agentId)}</td>
              <td>
                {ai.did[each.action]?.(each.detail) ?? each.action}{' '}
                {each.refused && <span class="tag tag-bad">{ai.refused}</span>}
                {!each.refused && each.detail.result === 'waiting_for_approval' && (
                  <span class="tag tag-ai">{ai.waiting}</span>
                )}
              </td>
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}
