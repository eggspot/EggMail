import { useState } from 'preact/hooks';
import { useLocation } from 'preact-iso';
import { mail } from '../../api/mail';
import type { LinkRequest } from '../../api/types';
import { AuthPage } from '../../components/AuthPage';
import { Banner, ProblemBanner } from '../../components/Banner';
import { Button } from '../../components/Button';
import { LoadingLines, Placeholder } from '../../components/Placeholder';
import { useFormats, useText } from '../../i18n';
import { hasStatus, problemText } from '../../lib/errors';
import { useAction, useLoaded, useTitle } from '../../lib/hooks';
import { CONNECT_SERVER_PATH, START_PATH } from '../../lib/places';

export function LinkCodeForm({ problem }: { problem?: string }) {
  const { servers } = useText();
  const { route } = useLocation();
  const [code, setCode] = useState('');
  return (
    <form
      onSubmit={(event) => {
        event.preventDefault();
        if (code.trim()) route(`${CONNECT_SERVER_PATH}?${new URLSearchParams({ code: code.trim() })}`);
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
            onInput={(event) => setCode(event.currentTarget.value)}
          />
          <Button type="submit" disabled={!code.trim()}>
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
  useTitle(servers.enterCode);
  const { code } = query;
  if (code) return <Request key={code} code={code} />;
  return (
    <AuthPage>
      <h1>{servers.enterCode}</h1>
      <LinkCodeForm />
    </AuthPage>
  );
}

function Request({ code }: { code: string }) {
  const { servers } = useText();
  const { data, error, reload } = useLoaded(() => mail.linkRequest(code), [code]);
  const [linkedAddress, setLinkedAddress] = useState<string | null>(null);
  const [isRefused, setIsRefused] = useState(false);
  if (linkedAddress) return <Done title={servers.done(linkedAddress)} text={servers.doneText} />;
  if (isRefused) return <Done title={servers.refused} />;
  if (data) return <Approval request={data} onLinked={setLinkedAddress} onRefused={() => setIsRefused(true)} />;
  if (hasStatus(error, 404)) {
    return (
      <AuthPage>
        <h1>{servers.enterCode}</h1>
        <LinkCodeForm problem={servers.unknownCode} />
      </AuthPage>
    );
  }
  return <AuthPage>{error ? <ProblemBanner error={error} onRetry={reload} /> : <LoadingLines />}</AuthPage>;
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
  const texts = useText();
  const { servers } = texts;
  const { clock } = useFormats();
  const { sharedDomain, ownDomains, name, code } = request;
  const domains = [...(sharedDomain ? [sharedDomain] : []), ...ownDomains];
  const [domain, setDomain] = useState(domains[0] ?? '');
  const [localPart, setLocalPart] = useState('');
  const [isChecked, setIsChecked] = useState(false);
  const typed = localPart.trim().toLowerCase();
  const link = useAction(async () => {
    const address = `${typed}@${domain}`;
    await mail.linkServer(code, address);
    onLinked(address);
  });
  const refuse = useAction(async () => {
    await mail.refuseLink(code);
    onRefused();
  });
  const isOwnDomain = domain !== sharedDomain;
  const error = link.error ?? refuse.error;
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
          setIsChecked(true);
          if (typed && domain) void link.run();
        }}
      >
        {domains.length > 1 && (
          <fieldset class="fieldset">
            <legend>{servers.chooseAddress}</legend>
            {domains.map((each) => (
              <label class="check" key={each}>
                <input type="radio" name="domain" value={each} checked={each === domain} onChange={() => setDomain(each)} />
                <span>{each === sharedDomain ? servers.onShared(each) : servers.onOwn(each)}</span>
              </label>
            ))}
          </fieldset>
        )}
        {domain && (
          <label class={`field${isChecked && !typed ? ' is-invalid' : ''}`}>
            <span class="label">{servers.chooseAddress}</span>
            <span class="address-row">
              <input
                class="input"
                aria-label={servers.chooseAddress}
                autocomplete="off"
                autocapitalize="none"
                spellcheck={false}
                maxLength={64}
                autofocus
                value={localPart}
                onInput={(event) => setLocalPart(event.currentTarget.value.replace(/@.*$/, ''))}
              />
              <span>@{domain}</span>
            </span>
            {isOwnDomain && <span class="hint">{servers.ownHint}</span>}
            {isChecked && !typed && (
              <span class="error-text" role="alert">
                {servers.needsAddress}
              </span>
            )}
          </label>
        )}
        {!!error && <Banner kind="bad">{problemText(error, texts)}</Banner>}
        <div class="button-row button-row-end">
          <Button size="lg" isBusy={refuse.isBusy} onClick={() => void refuse.run()}>
            {servers.refuse}
          </Button>
          <Button kind="primary" size="lg" type="submit" disabled={!domain} isBusy={link.isBusy}>
            {servers.link}
          </Button>
        </div>
      </form>
    </AuthPage>
  );
}
