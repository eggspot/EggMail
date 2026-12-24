import { Show, action, classes, derived, loaded, state, useLocation } from 'eggmail-ui';
import { mail } from '../../api/mail';
import type { LinkRequest } from '../../api/types';
import { AuthPage } from '../../components/AuthPage';
import { Banner, ProblemBanner } from '../../components/Banner';
import { Button } from '../../components/Button';
import { LoadingLines, Placeholder } from '../../components/Placeholder';
import { useFormats, useText } from '../../i18n';
import { hasStatus } from '../../lib/errors';
import { pageTitle } from '../../lib/hooks';
import { CONNECT_SERVER_PATH, START_PATH } from '../../lib/places';

export function LinkCodeForm({ problem }: { problem?: string }) {
  const { servers } = useText();
  const { route } = useLocation();
  const code = state('');
  return (
    <form
      onSubmit={(event) => {
        event.preventDefault();
        const typed = code().trim();
        if (typed) route(`${CONNECT_SERVER_PATH}?${new URLSearchParams({ code: typed })}`);
      }}
    >
      <label class={`field${problem ? ' is-invalid' : ''}`}>
        <span class="label">{servers.codeText}</span>
        <span class="address-row">
          <input
            class="input link-code"
            aria-label={servers.code}
            placeholder="BCDF-GHJK"
            autocomplete="off"
            spellcheck={false}
            maxLength={12}
            value={code}
            onInput={(event) => code.set(event.currentTarget.value)}
          />
          <Button type="submit" disabled={() => !code().trim()}>
            {servers.look}
          </Button>
        </span>
        {problem && (
          <span class="error-text" role="alert">
            {problem}
          </span>
        )}
      </label>
    </form>
  );
}

export function ConnectServer() {
  const { servers } = useText();
  const { query } = useLocation();
  pageTitle(servers.enterCode);
  const code = derived(() => query().code);
  return () => {
    const given = code();
    return given ? <Request code={given} /> : <CodePage />;
  };
}

function CodePage({ problem }: { problem?: string }) {
  const { servers } = useText();
  return (
    <AuthPage>
      <h1>{servers.enterCode}</h1>
      <LinkCodeForm problem={problem} />
    </AuthPage>
  );
}

function Request({ code }: { code: string }) {
  const { servers } = useText();
  const request = loaded(() => mail.linkRequest(code));
  const outcome = state<{ title: string; text?: string } | null>(null);
  const isUnknown = derived(() => hasStatus(request.error(), 404));
  return () => {
    const done = outcome();
    if (done) return <Done {...done} />;
    const asked = request.data();
    if (asked) {
      return (
        <Approval
          request={asked}
          onLinked={(address) => outcome.set({ title: servers.done(address), text: servers.doneText })}
          onRefused={() => outcome.set({ title: servers.refused })}
        />
      );
    }
    if (isUnknown()) return <CodePage problem={servers.unknownCode} />;
    const hasFailed = request.error() !== undefined;
    return <AuthPage>{hasFailed ? <ProblemBanner error={request.error} onRetry={request.reload} /> : <LoadingLines />}</AuthPage>;
  };
}

function Done({ title, text }: { title: string; text?: string }) {
  const { settings } = useText();
  return (
    <AuthPage>
      <Placeholder icon="check" title={title} text={text}>
        <a class="btn btn-secondary" href={START_PATH}>
          {settings.back}
        </a>
      </Placeholder>
    </AuthPage>
  );
}

interface ApprovalProps {
  request: LinkRequest;
  onLinked: (address: string) => void;
  onRefused: () => void;
}

function Approval({ request, onLinked, onRefused }: ApprovalProps) {
  const { servers } = useText();
  const { clock } = useFormats();
  const { sharedDomain, ownDomains, name, code } = request;
  const domains = [...(sharedDomain ? [sharedDomain] : []), ...ownDomains];
  const domain = state(domains[0] ?? '');
  const localPart = state('');
  const isChecked = state(false);
  const typed = () => localPart().trim().toLowerCase();
  const isMissing = derived(() => isChecked() && !typed());
  const hasDomain = derived(() => domain() !== '');
  const link = action(async () => {
    const address = `${typed()}@${domain()}`;
    await mail.linkServer(code, address);
    onLinked(address);
  });
  const refuse = action(async () => {
    await mail.refuseLink(code);
    onRefused();
  });
  return (
    <AuthPage>
      <div>
        <h1>{servers.asks(name)}</h1>
        <p class="muted">{servers.asksText(request.askedFrom, clock(new Date(request.createdAt)))}</p>
      </div>
      {!domains.length && <Banner kind="warn">{servers.noDomain}</Banner>}
      <form
        onSubmit={(event) => {
          event.preventDefault();
          isChecked.set(true);
          if (typed() && hasDomain()) void link.run();
        }}
      >
        {domains.length > 1 && (
          <fieldset class="fieldset">
            <legend>{servers.chooseDomain}</legend>
            {domains.map((each) => (
              <label class="check">
                <input type="radio" name="domain" value={each} checked={() => each === domain()} onChange={() => domain.set(each)} />
                <span>{each === sharedDomain ? servers.onShared(each) : servers.onOwn(each)}</span>
              </label>
            ))}
          </fieldset>
        )}
        <Show when={hasDomain}>
          {() => (
            <label class={classes('field', () => isMissing() && 'is-invalid')}>
              <span class="label">{servers.address}</span>
              <span class="address-row">
                <input
                  class="input"
                  aria-label={servers.address}
                  autocomplete="off"
                  autocapitalize="none"
                  spellcheck={false}
                  maxLength={64}
                  autofocus
                  value={localPart}
                  onInput={(event) => localPart.set(event.currentTarget.value.replace(/@.*$/, ''))}
                />
                <span>@{domain}</span>
              </span>
              {() => domain() !== sharedDomain && <span class="hint">{servers.ownHint}</span>}
              {() =>
                isMissing() && (
                  <span class="error-text" role="alert">
                    {servers.needsAddress}
                  </span>
                )
              }
            </label>
          )}
        </Show>
        <ProblemBanner error={() => link.error() ?? refuse.error()} />
        <div class="button-row button-row-end">
          <Button size="lg" isBusy={refuse.isBusy} onClick={() => void refuse.run()}>
            {servers.refuse}
          </Button>
          <Button kind="primary" size="lg" type="submit" disabled={() => !hasDomain()} isBusy={link.isBusy}>
            {servers.link}
          </Button>
        </div>
      </form>
    </AuthPage>
  );
}
