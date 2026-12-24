import { Each, Show, derived } from 'eggmail-ui';
import { Icon } from '../../../web-shared/components/Icon';
import type { CapabilityWarning } from '../api/types';
import { useApp } from '../state/app';

const SYNC_OFF_EXPLANATION =
  'SQLite runs with synchronous=OFF. A restart is safe, but when the machine loses power or its system crashes, the database can be damaged and mail that was accepted can be lost. Set Sqlite:SyncMode to Normal or Full, or use PostgreSQL.';

const KNOWN_TITLES: Record<string, string> = {
  sqlite_sync_off: 'Mail can be lost in a power cut',
  acme_pending: 'Certificate pending',
  acme_failing: 'Certificate request failing',
};

export function WarningItem({ warning }: { warning: CapabilityWarning }) {
  const isSerious = warning.code === 'sqlite_sync_off';
  return (
    <div class={`banner ${isSerious ? 'banner-bad' : 'banner-warn'}`} role={isSerious ? 'alert' : 'status'} data-warning={warning.code}>
      <Icon name="alert" />
      <div class="banner-text">
        <strong class="banner-title">{KNOWN_TITLES[warning.code] ?? warning.code.replace(/_/g, ' ')}</strong>
        <p>{isSerious ? SYNC_OFF_EXPLANATION : warning.message}</p>
      </div>
    </div>
  );
}

export function ServerWarnings() {
  const { capabilities, isAdmin } = useApp();
  const warnings = derived(() => (isAdmin() ? (capabilities()?.warnings ?? []) : []));
  const hasSome = derived(() => warnings().length > 0);
  return (
    <Show when={hasSome}>
      {() => (
        <section class="stack" aria-label="Server warnings">
          <Each of={warnings} by={(warning) => warning.code}>
            {(warning) => () => <WarningItem warning={warning()} />}
          </Each>
        </section>
      )}
    </Show>
  );
}
