import { Each, Show, action, derived, loaded } from 'eggmail-ui';
import type { Child, Live, May } from 'eggmail-ui';
import { mail } from '../../api/mail';
import type { FirstWeekday, PersonPreferences } from '../../api/types';
import { ProblemBanner } from '../../components/Banner';
import { Button } from '../../components/Button';
import { Card } from '../../components/Card';
import { Icon } from '../../components/Icon';
import { MailboxSelect } from '../../components/MailboxSelect';
import { WhenLoaded } from '../../components/WhenLoaded';
import { LANGUAGES, useFormats, useText } from '../../i18n';
import type { Language } from '../../i18n';
import { observed } from '../../lib/observable';
import { settingsPath } from '../../lib/places';
import { useApp } from '../../state/app';
import type { ThemeChoice } from '../../state/theme';
import { NotificationSwitch } from './NotificationSwitch';
import { PageHead } from './Settings';
import type { SettingsProps } from './Settings';

const THEMES: ThemeChoice[] = ['system', 'light', 'dark'];
const UNDO_SECONDS = ['0', '5', '10', '20', '30'];
const WEEK_STARTS: FirstWeekday[] = ['monday', 'sunday', 'saturday'];

export function SettingSwitch({ label, hint, isOn, isDisabled, onChange }: {
  label: string;
  hint?: string;
  isOn: Live<boolean>;
  isDisabled?: May<boolean>;
  onChange: (isOn: boolean) => void;
}) {
  return (
    <label class="setting-row">
      <span class="grow">
        <span class="label">{label}</span>
        {hint && (
          <>
            <br />
            <span class="hint">{hint}</span>
          </>
        )}
      </span>
      <input
        class="switch"
        type="checkbox"
        role="switch"
        checked={isOn}
        disabled={isDisabled}
        onChange={(event) => onChange(event.currentTarget.checked)}
      />
    </label>
  );
}

export function Choice<T extends string>({ label, value, options, onChoose }: {
  label: string;
  value: Live<T>;
  options: [T, string][];
  onChoose: (value: T) => void;
}) {
  return (
    <label class="field">
      <span class="label">{label}</span>
      <select class="select" value={value} onChange={(event) => onChoose(event.currentTarget.value as T)}>
        {options.map(([option, text]) => (
          <option value={option}>{text}</option>
        ))}
      </select>
    </label>
  );
}

function Section({ title, children }: { title: string; children: Child }) {
  return (
    <Card title={title}>
      <div class="card-body">{children}</div>
    </Card>
  );
}

function People({ mailboxId }: { mailboxId: string }) {
  const { general } = useText();
  const { day } = useFormats();
  const members = loaded(() => mail.members(mailboxId));
  return (
    <WhenLoaded of={members} class="card-body">
      {(people) => (
        <ul class="item-list">
          {() =>
            people().map(({ userName, permission, addedAt, isMe }) => (
              <li class="item">
                <span class="item-icon">
                  <Icon name="users" />
                </span>
                <span class="item-text">
                  <span class="item-title">{isMe ? general.you(userName) : userName}</span>
                  <span class="item-sub">
                    {general.may[permission]} · {general.since(day(addedAt))}
                  </span>
                </span>
              </li>
            ))
          }
        </ul>
      )}
    </WhenLoaded>
  );
}

function TrustedDomains() {
  const { preferences } = useApp();
  const { general } = useText();
  const domains = observed(preferences, ({ images, trustedDomains }) => (images === 'ask' ? trustedDomains : []));
  const hasSome = derived(() => domains().length > 0);
  return (
    <Show when={hasSome}>
      {() => (
        <div>
          <p class="label">{general.trusted}</p>
          <div class="domain-chips">
            <Each of={domains} by={(domain) => domain}>
              {(domain) => (
                <button
                  type="button"
                  class="chip"
                  aria-label={general.stopTrusting(domain())}
                  title={general.stopTrusting(domain())}
                  onClick={() => preferences.stopTrusting(domain())}
                >
                  {domain()}
                  <Icon name="close" size="sm" />
                </button>
              )}
            </Each>
          </div>
        </div>
      )}
    </Show>
  );
}

export function GeneralSettings({ mailbox, onChooseMailbox }: SettingsProps) {
  const { store, language, theme, preferences, personal, session } = useApp();
  const { general, settings, signIn, notifications } = useText();
  const mailboxId = derived(() => mailbox().id);
  const change = action((wanted: Partial<PersonPreferences>) => personal.change(wanted));
  const chosen = <T,>(look: (preferences: PersonPreferences) => T) => observed(personal, (state) => look(state.preferences));
  return (
    <>
      <PageHead title={settings.tabs.general}>{general.intro}</PageHead>
      <Section title={general.display}>
        <div class="settings-controls">
          <Choice<Language>
            label={general.language}
            value={observed(language, (state) => state.language)}
            options={(Object.keys(LANGUAGES) as Language[]).map((each) => [each, LANGUAGES[each].languageName])}
            onChoose={(chosen) => language.choose(chosen)}
          />
          <Choice<ThemeChoice>
            label={general.theme}
            value={observed(theme, (state) => state.choice)}
            options={THEMES.map((each) => [each, general.themes[each]])}
            onChoose={(chosen) => theme.choose(chosen)}
          />
        </div>
      </Section>
      <Section title={general.mail}>
        <ProblemBanner error={change.error} />
        <div class="settings-controls">
          <Choice
            label={general.undoTime}
            value={chosen(({ undoSeconds }) => String(undoSeconds))}
            options={UNDO_SECONDS.map((seconds) => [seconds, general.undoSeconds(Number(seconds))])}
            onChoose={(seconds) => void change.run({ undoSeconds: Number(seconds) })}
          />
          <Choice<FirstWeekday>
            label={general.weekStartsOn}
            value={chosen(({ weekStartsOn }) => weekStartsOn)}
            options={WEEK_STARTS.map((day) => [day, general.weekdays[day]])}
            onChoose={(weekStartsOn) => void change.run({ weekStartsOn })}
          />
        </div>
      </Section>
      <Section title={notifications.title}>
        <SettingSwitch
          label={notifications.newMail}
          hint={notifications.newMailHint}
          isOn={chosen(({ notifies }) => notifies === 'inbox')}
          onChange={(isOn) => void change.run({ notifies: isOn ? 'inbox' : 'nothing' })}
        />
        <NotificationSwitch />
      </Section>
      <Section title={general.privacy}>
        <SettingSwitch
          label={general.askReceipts}
          hint={general.askReceiptsHint}
          isOn={chosen(({ readReceipts }) => readReceipts === 'ask')}
          onChange={(isOn) => void change.run({ readReceipts: isOn ? 'ask' : 'never' })}
        />
        <SettingSwitch
          label={general.images}
          hint={general.imagesHint}
          isOn={observed(preferences, (state) => state.images === 'always')}
          onChange={(isOn) => (preferences.images = isOn ? 'always' : 'ask')}
        />
        <TrustedDomains />
      </Section>
      <Card
        title={general.access}
        text={general.accessText}
        end={
          <MailboxSelect
            label={settings.mailbox}
            mailboxes={observed(store, (state) => state.mailboxes)}
            value={mailboxId}
            onChoose={onChooseMailbox}
          />
        }
      >
        {() => <People mailboxId={mailboxId()} />}
      </Card>
      <Section title={general.account}>
        <p>{general.signedInAs(session.me?.user ?? '')}</p>
        <div class="button-row">
          <a class="btn btn-secondary" href={settingsPath('security')}>
            <Icon name="shield" />
            {settings.tabs.security}
          </a>
          <Button icon="sign-out" onClick={() => void session.signOut()}>
            {signIn.signOut}
          </Button>
        </div>
      </Section>
    </>
  );
}
