import { Each, action, derived, loaded } from 'eggmail-ui';
import { account } from '../../../web-shared/account';
import type { OwnSession } from '../../../web-shared/account';
import { programName } from '../../../web-shared/programs';
import { formatDateTime } from '../lib/format';
import { ACTIONS, Button, Card, Chip, Problem, Table, WhenLoaded } from './ui';

export function SessionsCard() {
  const list = loaded(() => account.sessions());
  const end = action(async (session: OwnSession) => {
    await account.endSession(session.id);
    list.reload();
  });
  const endOthers = action(async () => {
    await account.endOtherSessions();
    list.reload();
  });
  const row = (session: OwnSession) => (
    <tr>
      <th scope="row">
        {programName(session.program) ?? 'Unknown program'} {session.isThisOne && <Chip tone="info">this one</Chip>}
      </th>
      <td>{session.address ?? ''}</td>
      <td>{formatDateTime(session.createdAt)}</td>
      <td>{formatDateTime(session.lastSeenAt)}</td>
      <td>
        {!session.isThisOne && (
          <Button class="btn-small" onClick={() => void end.run(session)} disabled={end.isBusy} aria-label={`Sign out ${programName(session.program) ?? 'this program'}`}>
            Sign out
          </Button>
        )}
      </td>
    </tr>
  );
  return (
    <Card title="Where you are signed in">
      <WhenLoaded of={list}>
        {(known) => {
          const hasOthers = derived(() => known().items.length > 1);
          return (
            <>
              <Table caption="Your sessions" columns={['Program', 'Address', 'Signed in', 'Last used', ACTIONS]}>
                <Each of={() => known().items} by={(session) => session.id}>
                  {(session) => () => row(session())}
                </Each>
              </Table>
              {() => hasOthers() && (
                <Button onClick={() => void endOthers.run()} busy={endOthers.isBusy}>
                  Sign out everywhere else
                </Button>
              )}
            </>
          );
        }}
      </WhenLoaded>
      <Problem of={() => end.error() ?? endOthers.error()} />
    </Card>
  );
}
