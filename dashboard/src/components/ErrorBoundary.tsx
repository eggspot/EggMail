import { Guard } from 'eggmail-ui';
import type { Child } from 'eggmail-ui';

export function ErrorBoundary({ children }: { children: () => Child }) {
  const failed = (error: unknown, retry: () => void) => {
    console.error('Dashboard error', error);
    return (
      <div class="notice notice-bad" role="alert">
        <h1>This page crashed</h1>
        <p>An unexpected error stopped this page from rendering. Your data is not affected.</p>
        <p class="muted small">{error instanceof Error ? error.message : String(error)}</p>
        <div class="row">
          <button type="button" class="btn" onClick={retry}>
            Try again
          </button>
          <button type="button" class="btn" onClick={() => location.reload()}>
            Reload the dashboard
          </button>
        </div>
      </div>
    );
  };
  return <Guard failed={failed}>{children}</Guard>;
}
