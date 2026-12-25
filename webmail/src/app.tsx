import { Show, derived, provideInnerLocation, provideLocation, useLocation } from 'eggmail-ui';
import type { Child, InnerPages, Live } from 'eggmail-ui';
import { surroundings } from '../../web-shared/surroundings';
import { DialogView } from './components/DialogView';
import { ErrorBoundary } from './components/ErrorBoundary';
import { ToastView } from './components/Toast';
import { LanguageContext, LANGUAGES } from './i18n';
import { observed } from './lib/observable';
import { placeOf } from './lib/places';
import type { Place } from './lib/places';
import { Administrator, PasswordChange, SecondStepSetup, Unreachable } from './pages/account/Notices';
import { SignIn } from './pages/account/SignIn';
import { ConsentProblem } from './pages/connect/ConsentProblem';
import { Signed } from './pages/Signed';
import { Splash } from './pages/Splash';
import { AppContext, useApp } from './state/app';
import type { App } from './state/app';

const isOurs = (path: string) => path === '/mail' || path.startsWith('/mail/');

export function Webmail({ app, pages }: { app: App; pages?: InnerPages }): Child {
  const language = observed(app.language, (state) => state.language);
  AppContext.provide(app);
  if (pages) provideInnerLocation(isOurs, pages);
  else provideLocation(isOurs);
  void app.session.load();
  return () => {
    const chosen = language();
    LanguageContext.provide(chosen);
    return (
      <ErrorBoundary texts={LANGUAGES[chosen]}>
        {() => (
          <>
            <Gate />
            <ToastView />
          </>
        )}
      </ErrorBoundary>
    );
  };
}

function Gate(): Child {
  const { session } = useApp();
  const { path, query } = useLocation();
  const place = derived(() => placeOf(path()));
  const refusal = derived(() => (place().page === 'connect-ai' ? query().problem : undefined));
  const shown = observed(session, ({ status, me }) => {
    if (status !== 'signed_in' && status !== 'expired') return status;
    if (me?.role === 'admin') return 'administrator';
    if (me?.mustChangePassword) return 'password';
    return me?.mustSetUpSecondFactor ? 'second-step' : 'mail';
  });
  const isExpired = observed(session, ({ status }) => status === 'expired');
  return () => {
    const reason = refusal();
    if (reason) return <ConsentProblem reason={reason} />;
    switch (shown()) {
      case 'loading':
        return <Splash />;
      case 'unreachable':
        return <Unreachable onRetry={() => void session.retry()} />;
      case 'signed_out':
        return <SignIn />;
      case 'administrator':
        return <Administrator />;
      case 'password':
        return <PasswordChange />;
      case 'second-step':
        return <SecondStepSetup />;
      case 'mail':
        return <Surface place={place} isExpired={isExpired} />;
    }
  };
}

function SignInAgain() {
  const { session } = useApp();
  return surroundings().isEmbedded ? <Unreachable onRetry={() => void session.retry()} /> : <SignIn isAgain />;
}

function Surface({ place, isExpired }: { place: Live<Place>; isExpired: Live<boolean> }) {
  return (
    <>
      <div class="surface" inert={isExpired}>
        <Signed place={place} />
        {() => !isExpired() && <DialogView />}
      </div>
      <Show when={isExpired}>
        {() => (
          <div class="expired-layer">
            <SignInAgain />
          </div>
        )}
      </Show>
    </>
  );
}
