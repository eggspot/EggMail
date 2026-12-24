import { Show, action, derived, loaded, state, useLocation } from 'eggmail-ui';
import type { Child, Live } from 'eggmail-ui';
import { ApiError, mail } from '../../api/mail';
import type { ConsentQuestion, Grant } from '../../api/types';
import { AiAddressAdvice } from '../../components/AiAddressDialog';
import { AuthPage } from '../../components/AuthPage';
import { AiAvatar } from '../../components/Avatar';
import { Banner, ProblemBanner } from '../../components/Banner';
import { Button } from '../../components/Button';
import { GrantFields } from '../../components/GrantFields';
import { LoadingLines, Placeholder } from '../../components/Placeholder';
import { useText } from '../../i18n';
import { grantProblem, newGrant } from '../../lib/grants';
import { pageTitle } from '../../lib/hooks';
import { leaveTo } from '../../lib/links';
import { START_PATH } from '../../lib/places';
import { useApp } from '../../state/app';

export function ConsentProblem({ reason }: { reason: string }) {
  const { ai, settings } = useText();
  const { consent } = ai;
  pageTitle(consent.problemTitle);
  return (
    <AuthPage>
      <Placeholder icon="alert" title={consent.problemTitle} text={consent.problems[reason] ?? consent.problems.invalid_request}>
        <a class="btn btn-secondary" href={START_PATH}>
          {settings.back}
        </a>
      </Placeholder>
    </AuthPage>
  );
}

export function ConnectAi() {
  const { url } = useLocation();
  const query = derived(() => url().split('?')[1] ?? '');
  const question = loaded(() => mail.consentQuestion(query()));
  const refusal = derived(() => {
    const error = question.error();
    return error instanceof ApiError && error.status === 400 ? (error.reason ?? '') : null;
  });
  const waiting = () => () => {
    const reason = refusal();
    if (reason !== null) return <ConsentProblem reason={reason} />;
    return (
      <AuthPage isWide>
        {question.error() === undefined ? <LoadingLines /> : <ProblemBanner error={question.error} onRetry={question.reload} />}
      </AuthPage>
    );
  };
  return (
    <Show when={question.data} otherwise={waiting}>
      {(asked) => <Consent query={query} question={asked} onNewMailbox={question.reload} />}
    </Show>
  );
}

function hostOf(address: string): string {
  try {
    const { host, protocol } = new URL(address);
    return host || protocol;
  } catch {
    return address;
  }
}

function Client({ client, children }: { client: ConsentQuestion['client']; children: Child }) {
  const { session } = useApp();
  const { consent } = useText().ai;
  const user = session.me?.user ?? '';
  return (
    <div class="client">
      <AiAvatar />
      <div class="grow">
        <h1>{children}</h1>
        <p class="muted small">{[client.isVerified && client.host, consent.signedInAs(user)].filter(Boolean).join(' · ')}</p>
      </div>
    </div>
  );
}

function Consent({ query, question, onNewMailbox }: {
  query: Live<string>;
  question: Live<ConsentQuestion>;
  onNewMailbox: () => void;
}) {
  const texts = useText();
  const { consent } = texts.ai;
  const { client, returnsTo } = question();
  const mailboxes = derived(() => question().mailboxes);
  const hasMailbox = derived(() => mailboxes().length > 0);
  const grant = state<Grant>(newGrant(client.name, mailboxes()));
  const isChecked = state(false);
  pageTitle(consent.title(client.name));
  const allow = action(async () => leaveTo((await mail.allowAgent(query(), grant())).redirectTo));
  const deny = action(async () => leaveTo((await mail.denyAgent(query())).redirectTo));
  const problem = derived(() => grantProblem(grant(), texts));
  const change = (part: Partial<Grant>) => grant.update((known) => ({ ...known, ...part }));
  const denyButton = () => (
    <Button size="lg" isBusy={deny.isBusy} onClick={() => void deny.run()}>
      {texts.cancel}
    </Button>
  );
  const form = () => (
    <form
      onSubmit={(event) => {
        event.preventDefault();
        isChecked.set(true);
        if (!problem()) void allow.run();
      }}
    >
      <GrantFields grant={grant} mailboxes={mailboxes} onChange={change} />
      <AiAddressAdvice
        title={consent.safer}
        text={consent.saferText}
        label={consent.createAddress}
        onCreated={(mailboxId) => {
          change({ mailboxIds: [mailboxId] });
          onNewMailbox();
        }}
      />
      {() => isChecked() && problem() && <Banner kind="bad">{problem()}</Banner>}
      <ProblemBanner error={() => allow.error() ?? deny.error()} />
      <div class="button-row button-row-end">
        {denyButton()}
        <Button kind="primary" size="lg" type="submit" isBusy={allow.isBusy}>
          {consent.allow}
        </Button>
      </div>
    </form>
  );
  const nothingToAllow = () => [<p>{consent.noMailbox}</p>, denyButton()];
  return (
    <AuthPage isWide>
      <Client client={client}>{consent.title(client.name)}</Client>
      {!client.isVerified && <Banner kind="warn">{consent.unverified}</Banner>}
      <Show when={hasMailbox} otherwise={nothingToAllow}>
        {form}
      </Show>
      <p class="hint">
        {consent.returnsTo(hostOf(returnsTo))} {consent.changeLater}
      </p>
    </AuthPage>
  );
}
