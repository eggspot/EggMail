import { LocationProvider, useLocation } from 'preact-iso';
import { useEffect } from 'preact/hooks';
import { DialogView } from './components/DialogView';
import { ErrorBoundary } from './components/ErrorBoundary';
import { ToastView } from './components/Toast';
import { LanguageContext, LANGUAGES } from './i18n';
import { useObserved, useVersion } from './lib/observable';
import { placeOf } from './lib/places';
import { Administrator, PasswordChange, Unreachable } from './pages/account/Notices';
import { SignIn } from './pages/account/SignIn';
import { ConsentProblem } from './pages/connect/ConnectAi';
import { Signed } from './pages/Signed';
import { Splash } from './pages/Splash';
import { AppContext, useApp } from './state/app';
import type { App } from './state/app';

export function Webmail({ app }: { app: App }) {
  const language = useObserved(app.language, (state) => state.language);
  return (
    <AppContext.Provider value={app}>
      <LanguageContext.Provider value={language}>
        <ErrorBoundary texts={LANGUAGES[language]}>
          <LocationProvider scope="/mail">
            <Gate />
            <ToastView />
          </LocationProvider>
        </ErrorBoundary>
      </LanguageContext.Provider>
    </AppContext.Provider>
  );
}

function Gate() {
  const { session } = useApp();
  const { path, query } = useLocation();
  const place = placeOf(path);
  useVersion(session);
  useEffect(() => void session.load(), [session]);

  if (place.page === 'connect-ai' && query.problem) return <ConsentProblem reason={query.problem} />;
  switch (session.status) {
    case 'loading':
      return <Splash />;
    case 'unreachable':
      return <Unreachable onRetry={() => void session.retry()} />;
    case 'signed_out':
      return <SignIn />;
    case 'signed_in':
    case 'expired':
      break;
  }
  if (session.me?.role === 'admin') return <Administrator />;
  if (session.me?.mustChangePassword) return <PasswordChange />;
  const isExpired = session.status === 'expired';
  return (
    <>
      <div class="surface" inert={isExpired}>
        <Signed place={place} />
        {!isExpired && <DialogView />}
      </div>
      {isExpired && (
        <div class="expired-layer">
          <SignIn isAgain />
        </div>
      )}
    </>
  );
}
