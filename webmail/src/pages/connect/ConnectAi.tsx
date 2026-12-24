import type { ComponentChildren } from 'preact';
import { useState } from 'preact/hooks';
import { useLocation } from 'preact-iso';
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
import { problemText } from '../../lib/errors';
import { grantProblem, newGrant } from '../../lib/grants';
import { useAction, useLoaded, useTitle } from '../../lib/hooks';
import { leaveTo } from '../../lib/links';
import { START_PATH } from '../../lib/places';
import { useApp } from '../../state/app';

export function ConsentProblem({ reason }: { reason: string }) {
  const { ai, settings } = useText();
  const { consent } = ai;
  useTitle(consent.problemTitle);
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
  const query = url.split('?')[1] ?? '';
  const { data, error, reload } = useLoaded(() => mail.consentQuestion(query), [query]);
  if (data) return <Consent query={query} question={data} onNewMailbox={reload} />;
  if (error instanceof ApiError && error.status === 400) return <ConsentProblem reason={error.reason ?? ''} />;
  return <AuthPage isWide>{error ? <ProblemBanner error={error} onRetry={reload} /> : <LoadingLines />}</AuthPage>;
}

function hostOf(address: string): string {
  try {
    const { host, protocol } = new URL(address);
    return host || protocol;
  } catch {
    return address;
  }
}

function Client({ question, children }: { question: ConsentQuestion; children: ComponentChildren }) {
  const { session } = useApp();
  const { consent } = useText().ai;
  const { client } = question;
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
  query: string;
  question: ConsentQuestion;
  onNewMailbox: () => void;
}) {
  const texts = useText();
  const { consent } = texts.ai;
  const { client, mailboxes } = question;
  const [grant, setGrant] = useState<Grant>(() => newGrant(client.name, mailboxes));
  const [isChecked, setIsChecked] = useState(false);
  useTitle(consent.title(client.name));
  const allow = useAction(async () => leaveTo((await mail.allowAgent(query, grant)).redirectTo));
  const deny = useAction(async () => leaveTo((await mail.denyAgent(query)).redirectTo));
  const problem = grantProblem(grant, texts);
  const error = allow.error ?? deny.error;
  return (
    <AuthPage isWide>
      <Client question={question}>{consent.title(client.name)}</Client>
      {!client.isVerified && <Banner kind="warn">{consent.unverified}</Banner>}
      {mailboxes.length ? (
        <form
          onSubmit={(event) => {
            event.preventDefault();
            setIsChecked(true);
            if (!problem) void allow.run();
          }}
        >
          <GrantFields
            grant={grant}
            mailboxes={mailboxes}
            onChange={(change) => setGrant((known) => ({ ...known, ...change }))}
          />
          <AiAddressAdvice
            title={consent.safer}
            text={consent.saferText}
            action={consent.createAddress}
            onCreated={(mailboxId) => {
              setGrant((known) => ({ ...known, mailboxIds: [mailboxId] }));
              onNewMailbox();
            }}
          />
          {isChecked && problem && <Banner kind="bad">{problem}</Banner>}
          {!!error && <Banner kind="bad">{problemText(error, texts)}</Banner>}
          <div class="button-row button-row-end">
            <Button size="lg" isBusy={deny.isBusy} onClick={() => void deny.run()}>
              {texts.cancel}
            </Button>
            <Button kind="primary" size="lg" type="submit" isBusy={allow.isBusy}>
              {consent.allow}
            </Button>
          </div>
        </form>
      ) : (
        <>
          <p>{consent.noMailbox}</p>
          <Button size="lg" isBusy={deny.isBusy} onClick={() => void deny.run()}>
            {texts.cancel}
          </Button>
        </>
      )}
      <p class="hint">
        {consent.returnsTo(hostOf(question.returnsTo))} {consent.changeLater}
      </p>
    </AuthPage>
  );
}
