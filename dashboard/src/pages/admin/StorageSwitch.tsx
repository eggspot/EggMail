import { Show, action, derived, loaded, state, untracked } from 'eggmail-ui';
import { api } from '../../api/endpoints';
import type { PreflightReport, SwitchState, SwitchStatus } from '../../api/types';
import { ActivateStep, DoneStep, FinalizeStep } from '../../components/switch/FinishSteps';
import { ChooseStep } from '../../components/switch/ChooseStep';
import type { Secrets } from '../../components/switch/ChooseStep';
import { PreflightStep } from '../../components/switch/PreflightStep';
import { ProgressStep, VerifyStep } from '../../components/switch/RunningSteps';
import { StartStep } from '../../components/switch/StartStep';
import { Stepper } from '../../components/switch/Stepper';
import { isPoolPressure, PressureIndicators } from '../../components/PressureIndicators';
import { Card, Chip, Loading, Notice, PageHeader, Problem } from '../../components/ui';
import { pageTitle, poll } from '../../lib/hooks';
import { allowedActions, buildRequest, flowReducer, initialForm, initialLocal, isRunning, stateLabel, stateText, stepFor } from '../../lib/switchFlow';
import type { SwitchForm } from '../../lib/switchFlow';
import { useApp } from '../../state/app';

const POLL_MS = 2000;
const NO_SECRETS: Secrets = { passphrase: '', repeat: '' };
const NO_SWITCH: SwitchStatus = { state: 'none' };

export default function StorageSwitch() {
  pageTitle('Storage switch');
  const status = loaded(() => api.switchStatus());
  const isKnown = derived(() => status.data() !== undefined);
  const waiting = () => (
    <>
      <PageHeader title="Storage switch" />
      {() => status.error() === undefined && <Loading />}
      <Problem of={status.error} onRetry={status.reload} />
    </>
  );
  return (
    <Show when={isKnown} otherwise={waiting}>
      {() => <Wizard status={() => status.data() ?? NO_SWITCH} onStatus={status.setData} />}
    </Show>
  );
}

function Wizard({ status, onStatus }: { status: () => SwitchStatus; onStatus: (status: SwitchStatus) => void }) {
  const { capabilities, refreshCapabilities } = useApp();
  const admin = loaded(() => api.adminStatus());
  const currentBackend = derived(() => capabilities()?.backend ?? 'sqlite');
  const local = state(initialLocal);
  const dispatch = (event: Parameters<typeof flowReducer>[1]) => local.update((before) => flowReducer(before, event));
  const form = state<SwitchForm>(initialForm(currentBackend()));
  const secrets = state(NO_SECRETS);
  const report = state<PreflightReport | undefined>(undefined);
  const wasDismissed = state(false);

  const switchState = derived((): SwitchState => status().state);
  const step = derived(() => stepFor(switchState() === 'finalized' && wasDismissed() ? 'none' : switchState(), local()));
  const actions = () => allowedActions(switchState(), status().verifyReport?.ok);

  poll(
    async () => {
      try {
        const next = await api.switchStatus();
        onStatus(next);
        return isRunning(next.state);
      } catch {
        return true;
      }
    },
    POLL_MS,
    derived(() => isRunning(switchState())),
  );

  const apply = (next: SwitchStatus | undefined) => {
    if (next) onStatus(next);
    admin.reload();
    void refreshCapabilities();
  };

  const preflight = action(async () => {
    const found = await api.switchPreflight(buildRequest(form()));
    report.set(found);
    dispatch({ type: 'preflight-done', ok: found.ok });
  });
  const start = action(async (confirmation: string) => {
    wasDismissed.set(false);
    const next = await api.switchStart({ ...buildRequest(form()), exportPassphrase: secrets().passphrase, confirmation });
    secrets.set(NO_SECRETS);
    dispatch({ type: 'reset' });
    apply(next);
  });
  const confirm = action(async () => apply(await api.switchConfirm()));
  const activate = action(async () => apply(await api.switchActivate()));
  const finalize = action(async () => apply(await api.switchFinalize()));
  const rollback = action(async () => {
    const next = await api.switchRollback();
    dispatch({ type: 'reset' });
    apply(next);
  });
  const planAnother = () => {
    dispatch({ type: 'reset' });
    form.set(initialForm(currentBackend()));
    wasDismissed.set(true);
  };

  const steps = {
    choose: () => (
      <ChooseStep
        currentBackend={currentBackend()}
        form={form}
        onForm={form.set}
        secrets={secrets}
        onSecrets={secrets.set}
        busy={preflight.isBusy}
        error={preflight.error}
        onPreflight={() => void preflight.run()}
      />
    ),
    preflight: () => {
      const found = report();
      return (
        found && (
          <PreflightStep
            report={found}
            form={form()}
            onBack={() => dispatch({ type: 'back' })}
            onContinue={() => dispatch({ type: 'proceed' })}
          />
        )
      );
    },
    start: () => (
      <StartStep
        currentBackend={currentBackend()}
        form={form()}
        busy={start.isBusy}
        error={start.error}
        onBack={() => dispatch({ type: 'back' })}
        onStart={(confirmation) => void start.run(confirmation)}
      />
    ),
    progress: () => (
      <ProgressStep
        status={status}
        canRollback={derived(() => actions().rollback)}
        onRollback={rollback.run}
        busy={rollback.isBusy}
        error={rollback.error}
      />
    ),
    verify: () => (
      <VerifyStep
        status={status()}
        canConfirm={actions().confirm}
        onConfirm={() => void confirm.run()}
        onRollback={rollback.run}
        busy={() => confirm.isBusy() || rollback.isBusy()}
        error={() => confirm.error() ?? rollback.error()}
      />
    ),
    activate: () => (
      <ActivateStep
        status={status()}
        onActivate={() => void activate.run()}
        onRollback={rollback.run}
        busy={() => activate.isBusy() || rollback.isBusy()}
        error={() => activate.error() ?? rollback.error()}
      />
    ),
    finalize: () => (
      <FinalizeStep status={status()} onFinalize={() => void finalize.run()} busy={finalize.isBusy} error={finalize.error} />
    ),
    done: () => <DoneStep status={status()} onAgain={planAnother} />,
  };

  return (
    <>
      <PageHeader
        title="Storage switch"
        subtitle="Move between SQLite and PostgreSQL. Manual, guided and reversible until you activate. EggMail never switches by itself."
        actions={() => {
          const now = switchState();
          return (
            <Chip tone={now === 'failed' ? 'bad' : now === 'none' ? 'neutral' : 'info'} title={stateText(now)}>
              {stateLabel(now)}
            </Chip>
          );
        }}
      />
      {() => {
        const pressure = admin.data()?.pressure;
        return pressure && !isPoolPressure(pressure) && <PressureIndicators pressure={pressure} showLink={false} />;
      }}
      {() =>
        switchState() === 'rolled_back' &&
        step() === 'choose' && (
          <Notice tone="info" title="The last switch was rolled back">
            The source is active again and nothing from the target was used. You can plan a new switch below.
          </Notice>
        )
      }
      {() => <Stepper step={step()} />}
      <Card title={() => heading(step())}>
        <div aria-live="polite">{() => untracked(steps[step()])}</div>
      </Card>
    </>
  );
}

function heading(step: string): string {
  switch (step) {
    case 'choose':
      return '1. Choose the switch';
    case 'preflight':
      return '2. Preflight report';
    case 'start':
      return '3. Start the switch';
    case 'progress':
      return '4. Progress';
    case 'verify':
      return '5. Verify and confirm';
    case 'activate':
      return '6. Activate the target';
    case 'finalize':
      return '7. Finalize';
    default:
      return 'Done';
  }
}
