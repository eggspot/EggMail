import { action, derived, state } from 'eggmail-ui';
import { api } from '../api/endpoints';
import { fieldErrors } from '../api/errorMessages';
import { SecondFactorsCard } from '../components/SecondFactorsCard';
import { SessionsCard } from '../components/SessionsCard';
import { Button, Card, KeyValue, Notice, PageHeader, Problem, TextField } from '../components/ui';
import { pageTitle } from '../lib/hooks';
import { MIN_PASSWORD, passwordProblem } from '../lib/passwords';
import { ROLE_NAMES } from '../lib/roles';
import { useApp } from '../state/app';

export default function Account() {
  pageTitle('Account');
  const { me, refreshMe } = useApp();
  const person = me();
  const isForced = person?.mustChangePassword === true;
  const needsSecondStep = person?.mustSetUpSecondFactor === true;
  const hasPassword = person?.hasPassword !== false;
  const current = state('');
  const next = state('');
  const again = state('');
  const clientErrors = state<Record<string, string>>({});
  const isDone = state(false);
  const needsReload = state(false);

  const change = action(async () => {
    await api.changePassword(current(), next());
    for (const field of [current, next, again]) field.set('');
    isDone.set(true);
    if (isForced) await refreshMe().catch(() => needsReload.set(true));
  });
  const serverErrors = derived(() => fieldErrors(change.error()));
  const errorOf = (field: string) => () => clientErrors()[field] ?? serverErrors()[field];

  const submit = async (e: Event) => {
    e.preventDefault();
    isDone.set(false);
    const found: Record<string, string> = {};
    if (!current()) found.currentPassword = 'Enter your current password.';
    const problem = passwordProblem(next());
    if (problem) found.newPassword = problem;
    else if (next() === current()) found.newPassword = 'The new password must differ from the current one.';
    if (again() !== next()) found.again = 'The two new passwords are not the same.';
    clientErrors.set(found);
    if (!Object.keys(found).length) await change.run();
  };

  return (
    <>
      <PageHeader title="Account" subtitle="Your own sign-in." />
      {isForced && (
        <Notice tone="warn">
          <span role="alert">
            You signed in with a temporary password (the one the server printed once in its log). Choose your own now: the rest of the dashboard opens after that.
          </span>
        </Notice>
      )}
      {needsSecondStep && (
        <Notice tone="warn">
          <span role="alert">Your company asks for a second step at sign-in. Set one up below: the rest of the dashboard opens after that.</span>
        </Notice>
      )}
      <Card title="Signed in as">
        <KeyValue
          items={[
            ['User', person?.user ?? ''],
            ['Role', person ? ROLE_NAMES[person.role] : ''],
          ]}
        />
      </Card>
      {hasPassword && (
        <Card title="Change your password">
          <form class="form-grid" onSubmit={submit} noValidate>
            <TextField label="Current password" type="password" value={current} onInput={current.set} error={errorOf('currentPassword')} autocomplete="current-password" />
            <TextField
              label="New password"
              type="password"
              value={next}
              onInput={next.set}
              error={errorOf('newPassword')}
              autocomplete="new-password"
              hint={`At least ${MIN_PASSWORD} characters. Your other sessions are signed out; this one stays.`}
            />
            <TextField label="New password again" type="password" value={again} onInput={again.set} error={errorOf('again')} autocomplete="new-password" />
            <div>
              <Button type="submit" variant="primary" busy={change.isBusy}>
                Change password
              </Button>
            </div>
          </form>
          <Problem of={() => (serverErrors().currentPassword || serverErrors().newPassword ? undefined : change.error())} />
          {() => needsReload() && (
            <Notice tone="warn">
              <span role="status">
                Your password was changed, but the dashboard could not load what it needs next.{' '}
                <button type="button" class="btn btn-outline btn-small" onClick={() => window.location.reload()}>
                  Reload the dashboard
                </button>
              </span>
            </Notice>
          )}
          {() => isDone() && (
            <Notice tone="ok">
              <span role="status">Password changed. Your other sessions were signed out.</span>
            </Notice>
          )}
        </Card>
      )}
      {!isForced && <SecondFactorsCard onChanged={() => needsSecondStep && void refreshMe()} />}
      {!isForced && !needsSecondStep && <SessionsCard />}
    </>
  );
}
