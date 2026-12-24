import { Each, Show, action, derived, effect, loaded, state } from 'eggmail-ui';
import { api } from '../api/endpoints';
import { fieldErrors } from '../api/errorMessages';
import type { SettingItem, SettingsResponse } from '../api/types';
import { SettingField, validateSetting } from '../components/SettingField';
import type { DraftValue } from '../components/SettingField';
import { Button, Card, EmptyState, Notice, PageHeader, Problem, WhenLoaded } from '../components/ui';
import { pageTitle } from '../lib/hooks';
import { useApp } from '../state/app';

type Values = Record<string, string | number | boolean | null>;

function toDraft(items: SettingItem[]): Record<string, DraftValue> {
  return Object.fromEntries(items.map((i) => [i.key, i.value]));
}

const plural = (count: number, word: string) => `${count} ${word}${count === 1 ? '' : 's'}`;

interface SettingsSectionProps {
  title: string;
  description: string;
  load: () => Promise<SettingsResponse>;
  save: (values: Values) => Promise<SettingsResponse>;
}

function SettingsSection({ title, description, load, save }: SettingsSectionProps) {
  const known = loaded(load);
  const items = derived(() => known.data()?.items ?? []);
  const hasItems = derived(() => items().length > 0);
  const hasLocked = derived(() => items().some((item) => item.locked));
  const draft = state<Record<string, DraftValue>>({});
  const clientErrors = state<Record<string, string>>({});
  const saved = state<string | null>(null);
  effect(() => draft.set(toDraft(items())));

  const submit = action(save);
  const serverErrors = derived(() => fieldErrors(submit.error()));
  const hasFieldErrors = derived(() => Object.keys(serverErrors()).length > 0);
  const changed = derived(() => items().filter((item) => !item.locked && String(draft()[item.key] ?? '') !== String(item.value ?? '')));

  const onSubmit = async (e: Event) => {
    e.preventDefault();
    saved.set(null);
    const errors: Record<string, string> = {};
    const values: Values = {};
    const wanted = changed();
    for (const item of wanted) {
      const value = draft()[item.key] as Values[string];
      const problem = validateSetting(item, value);
      if (problem) errors[item.key] = problem;
      else values[item.key] = item.type === 'number' ? Number(value) : value;
    }
    clientErrors.set(errors);
    if (Object.keys(errors).length || !wanted.length) return;
    const answer = await submit.run(values);
    if (!answer) return;
    known.setData(answer);
    saved.set(`Saved ${plural(wanted.length, 'setting')}.`);
  };
  const change = (key: string, value: DraftValue) => {
    saved.set(null);
    clientErrors.update((errors) => ({ ...errors, [key]: '' }));
    draft.update((values) => ({ ...values, [key]: value }));
  };

  return (
    <Card title={title}>
      <p class="muted">{description}</p>
      <WhenLoaded of={known}>
        {() => (
          <Show when={hasItems} otherwise={() => <EmptyState title="No settings">There are no settings to show.</EmptyState>}>
            {() => (
              <form class="stack" onSubmit={onSubmit} noValidate aria-label={title}>
                {() =>
                  hasLocked() && (
                    <Notice tone="info">Settings marked as locked come from deployment configuration (command line, environment or mounted files) and cannot be edited here.</Notice>
                  )
                }
                <Each of={items} by={(item) => item.key}>
                  {(item) => {
                    const { key } = item();
                    return (
                      <SettingField
                        item={item()}
                        value={() => draft()[key] ?? ''}
                        error={() => clientErrors()[key] ?? serverErrors()[key]}
                        onChange={(value) => change(key, value)}
                      />
                    );
                  }}
                </Each>
                <Problem of={() => (hasFieldErrors() ? undefined : submit.error())} />
                {() =>
                  saved() && (
                    <div class="notice notice-ok" role="status">
                      {saved()}
                    </div>
                  )
                }
                <div class="row">
                  <Button type="submit" variant="primary" busy={submit.isBusy} disabled={() => changed().length === 0}>
                    Save settings
                  </Button>
                  {() => changed().length > 0 && <span class="muted small">{plural(changed().length, 'unsaved change')}</span>}
                </div>
              </form>
            )}
          </Show>
        )}
      </WhenLoaded>
    </Card>
  );
}

export default function Settings() {
  pageTitle('Settings');
  const { isAdmin } = useApp();
  return (
    <>
      <PageHeader title="Settings" subtitle="The same settings apply on every storage backend." />
      <SettingsSection
        title="Tenant settings"
        description="Settings for the tenant you are acting on."
        load={() => api.settings()}
        save={(v) => api.updateSettings(v)}
      />
      {isAdmin() && (
        <SettingsSection
          title="Global settings"
          description="Server-wide settings, visible to administrators only. A locked value is fixed by deployment configuration."
          load={() => api.adminSettings()}
          save={(v) => api.updateAdminSettings(v)}
        />
      )}
    </>
  );
}
