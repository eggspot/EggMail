import { Each, Show, derived, loaded } from 'eggmail-ui';
import type { Child, Live, May } from 'eggmail-ui';
import { mail } from '../../api/mail';
import { Button } from '../../components/Button';
import { Card } from '../../components/Card';
import { DialogHead } from '../../components/DialogView';
import { Icon } from '../../components/Icon';
import { MailboxSelect } from '../../components/MailboxSelect';
import { PasswordForm } from '../../components/PasswordForm';
import { WhenLoaded } from '../../components/WhenLoaded';
import { LANGUAGES, useFormats, useText } from '../../i18n';
import type { Language } from '../../i18n';
import { observed } from '../../lib/observable';
import { useApp } from '../../state/app';
import type { ThemeChoice } from '../../state/theme';
import { PageHead } from './Settings';
import type { SettingsProps } from './Settings';

const THEMES: ThemeChoice[] = ['system', 'light', 'dark'];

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
  const { store, language, theme, preferences, session, dialogs, toasts } = useApp();
  const texts = useText();
  const { general, settings, password, signIn } = texts;
  const mailboxId = derived(() => mailbox().id);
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
      <Section title={general.privacy}>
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
