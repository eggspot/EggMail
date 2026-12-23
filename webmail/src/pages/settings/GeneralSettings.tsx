import type { ComponentChildren } from 'preact';
import { mail } from '../../api/mail';
import type { Mailbox } from '../../api/types';
import { ProblemBanner } from '../../components/Banner';
import { Button } from '../../components/Button';
import { Card } from '../../components/Card';
import { DialogHead } from '../../components/DialogView';
import { Icon } from '../../components/Icon';
import { MailboxSelect } from '../../components/MailboxSelect';
import { PasswordForm } from '../../components/PasswordForm';
import { LoadingLines } from '../../components/Placeholder';
import { LANGUAGES, useFormats, useText } from '../../i18n';
import type { Language } from '../../i18n';
import { useLoaded } from '../../lib/hooks';
import { useVersion } from '../../lib/observable';
import { useApp } from '../../state/app';
import type { ThemeChoice } from '../../state/theme';
import { PageHead } from './Settings';
import type { SettingsProps } from './Settings';

const THEMES: ThemeChoice[] = ['system', 'light', 'dark'];

export function SettingSwitch({ label, hint, isOn, isDisabled, onChange }: {
  label: string;
  hint?: string;
  isOn: boolean;
  isDisabled?: boolean;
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
  value: T;
  options: [T, string][];
  onChoose: (value: T) => void;
}) {
  return (
    <label class="field">
      <span class="label">{label}</span>
      <select class="select" value={value} onChange={(event) => onChoose(event.currentTarget.value as T)}>
        {options.map(([option, text]) => (
          <option key={option} value={option}>
            {text}
          </option>
        ))}
      </select>
    </label>
  );
}

function Section({ title, children }: { title: string; children: ComponentChildren }) {
  return (
    <Card title={title}>
      <div class="card-body">{children}</div>
    </Card>
  );
}

function People({ mailbox }: { mailbox: Mailbox }) {
  const { general } = useText();
  const { day } = useFormats();
  const { data, error, reload } = useLoaded(() => mail.members(mailbox.id), [mailbox.id]);
  if (!data) {
    return <div class="card-body">{error ? <ProblemBanner error={error} onRetry={reload} /> : <LoadingLines />}</div>;
  }
  return (
    <ul class="item-list">
      {data.map(({ userName, permission, addedAt, isMe }) => (
        <li class="item" key={userName}>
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
      ))}
    </ul>
  );
}

export function GeneralSettings({ mailbox, onChooseMailbox }: SettingsProps) {
  const { store, language, theme, preferences, session, dialogs, toasts } = useApp();
  const texts = useText();
  const { general, settings, password, signIn } = texts;
  useVersion(store);
  useVersion(theme);
  useVersion(preferences);
  const { trustedDomains } = preferences;
  const changePassword = () =>
    dialogs.show(password.change, (close) => (
      <>
        <DialogHead title={password.change} onClose={close} />
        <PasswordForm
          onCancel={close}
          onDone={() => {
            close();
            toasts.show(password.changed);
          }}
        />
      </>
    ));
  return (
    <>
      <PageHead title={settings.tabs.general}>{general.intro}</PageHead>
      <Section title={general.display}>
        <div class="settings-controls">
          <Choice<Language>
            label={general.language}
            value={language.language}
            options={(Object.keys(LANGUAGES) as Language[]).map((each) => [each, LANGUAGES[each].languageName])}
            onChoose={(chosen) => language.choose(chosen)}
          />
          <Choice<ThemeChoice>
            label={general.theme}
            value={theme.choice}
            options={THEMES.map((each) => [each, general.themes[each]])}
            onChoose={(chosen) => theme.choose(chosen)}
          />
        </div>
      </Section>
      <Section title={general.privacy}>
        <SettingSwitch
          label={general.images}
          hint={general.imagesHint}
          isOn={preferences.images === 'always'}
          onChange={(isOn) => (preferences.images = isOn ? 'always' : 'ask')}
        />
        {preferences.images === 'ask' && trustedDomains.length > 0 && (
          <div>
            <p class="label">{general.trusted}</p>
            <div class="domain-chips">
              {trustedDomains.map((domain) => (
                <button
                  key={domain}
                  type="button"
                  class="chip"
                  aria-label={general.stopTrusting(domain)}
                  title={general.stopTrusting(domain)}
                  onClick={() => preferences.stopTrusting(domain)}
                >
                  {domain}
                  <Icon name="close" size="sm" />
                </button>
              ))}
            </div>
          </div>
        )}
      </Section>
      <Card
        title={general.access}
        text={general.accessText}
        end={
          <MailboxSelect label={settings.mailbox} mailboxes={store.mailboxes} value={mailbox.id} onChoose={onChooseMailbox} />
        }
      >
        <People key={mailbox.id} mailbox={mailbox} />
      </Card>
      <Section title={general.account}>
        <p>{general.signedInAs(session.me?.user ?? '')}</p>
        <div class="button-row">
          <Button icon="key" onClick={changePassword}>
            {password.change}
          </Button>
          <Button icon="sign-out" onClick={() => void session.signOut()}>
            {signIn.signOut}
          </Button>
        </div>
      </Section>
    </>
  );
}
