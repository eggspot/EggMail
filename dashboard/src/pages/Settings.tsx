import { Each, Show, action, derived, effect, loaded, state } from 'eggmail-ui';
import { api } from '../api/endpoints';
import { fieldErrors } from '../api/errorMessages';
import type { SettingItem, SettingsResponse } from '../api/types';
import { SettingsForm } from '../components/settings';
import { SettingField, validateSetting } from '../components/SettingField';
import type { DraftValue } from '../components/SettingField';
import { EmptyState, PageHeader, WhenLoaded } from '../components/ui';
import { pageTitle } from '../lib/hooks';
import { useApp } from '../state/app';

type Values = Record<string, string | number | boolean | null>;

function toDraft(items: SettingItem[]): Record<string, DraftValue> {
  return Object.fromEntries(items.map((i) => [i.key, i.value]));
}

const plural = (count: number, word: string) => `${count} ${word}${count === 1 ? '' : 's'}`;

interface SettingsListProps {
  title: string;
  description: string;
  load: () => Promise<SettingsResponse>;
  save: (values: Values) => Promise<SettingsResponse>;
}

function SettingsList({ title, description, load, save }: SettingsListProps) {
  const known = loaded(load);
  const items = derived(() => known.data()?.items ?? []);
  const hasItems = derived(() => items().length > 0);
  const hasLocked = derived(() => items().some((item) => item.locked));
  const draft = state<Record<string, DraftValue>>({});
  const clientErrors = state<Record<string, string>>({});
  const saved = state<string | null>(null);
  effect(() => draft.set(toDraft(items())));

  const submit = action(async () => {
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
    known.setData(await save(values));
    saved.set(`Saved ${plural(wanted.length, 'setting')}.`);
  });
  const serverErrors = derived(() => fieldErrors(submit.error()));
  const changed = derived(() => items().filter((item) => !item.locked && String(draft()[item.key] ?? '') !== String(item.value ?? '')));
  const discard = () => {
    clientErrors.set({});
    draft.set(toDraft(items()));
  };
  const change = (key: string, value: DraftValue) => {
    saved.set(null);
    clientErrors.update((errors) => ({ ...errors, [key]: '' }));
    draft.update((values) => ({ ...values, [key]: value }));
  };

  return (
    <WhenLoaded of={known}>
      {() => (
        <Show when={hasItems} otherwise={() => <EmptyState icon="settings" title="No settings">There are no settings to show.</EmptyState>}>
          {() => (
            <SettingsForm
              title={title}
              about={() => (hasLocked() ? `${description} Locked ones come from how the server was started and cannot be changed here.` : description)}
              save={submit}
              changeCount={() => changed().length}
              onDiscard={discard}
              isExplained={() => Object.keys(serverErrors()).length > 0}
              note={saved}
            >
              <Each of={items} by={(item) => item.key}>
                {(item) => {
                  const { key } = item();
                  return (
                    <SettingField
                      item={item()}
                      value={() => draft()[key] ?? ''}
                      error={() => clientErrors()[key] || serverErrors()[key]}
                      onChange={(value) => change(key, value)}
                    />
                  );
                }}
              </Each>
            </SettingsForm>
          )}
        </Show>
      )}
    </WhenLoaded>
  );
}

export default function Settings() {
  pageTitle('Settings');
  const { isAdmin } = useApp();
  return (
    <>
      <PageHeader title="Settings" subtitle="The same settings apply on every storage backend." />
      <SettingsList
        title="Tenant settings"
        description="For this company only."
        load={() => api.settings()}
        save={(v) => api.updateSettings(v)}
      />
      {isAdmin() && (
        <SettingsList
          title="Global settings"
          description="For the whole server. Only its administrators see them."
          load={() => api.adminSettings()}
          save={(v) => api.updateAdminSettings(v)}
        />
      )}
    </>
  );
}
