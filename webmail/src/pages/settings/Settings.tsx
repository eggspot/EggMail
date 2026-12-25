import { Each, classes, createRef, effect, onShown } from 'eggmail-ui';
import type { Child, Live } from 'eggmail-ui';
import type { Mailbox } from '../../api/types';
import { Icon } from '../../components/Icon';
import type { IconName } from '../../components/Icon';
import { useText } from '../../i18n';
import { pageTitle } from '../../lib/hooks';
import { observed } from '../../lib/observable';
import { surroundings } from '../../../../web-shared/surroundings';
import { NEED_OUR_OWN_SIGN_IN, SETTINGS_TABS, settingsPath } from '../../lib/places';
import type { SettingsTab } from '../../lib/places';
import { useApp } from '../../state/app';
import { AiSettings } from './AiSettings';
import { AwaySettings } from './AwaySettings';
import { GeneralSettings } from './GeneralSettings';
import { ImportSettings } from './ImportSettings';
import { LabelSettings } from './LabelSettings';
import { MailAppSettings } from './MailAppSettings';
import { RuleSettings } from './RuleSettings';
import { SecuritySettings } from './SecuritySettings';
import { SenderSettings } from './SenderSettings';
import { ServerSettings } from './ServerSettings';
import { SignatureSettings } from './SignatureSettings';
import { TemplateSettings } from './TemplateSettings';

const ICONS: Record<SettingsTab, IconName> = {
  general: 'settings',
  security: 'shield',
  signature: 'signature',
  templates: 'file',
  labels: 'label',
  rules: 'filter',
  away: 'reply',
  senders: 'block',
  apps: 'device',
  import: 'download',
  ai: 'spark',
  servers: 'globe',
};

export interface SettingsProps {
  mailbox: Live<Mailbox>;
  onChooseMailbox: (mailbox: Mailbox) => void;
}

function shownTabs(): Live<SettingsTab[]> {
  const { session } = useApp();
  const isPossible = (tab: SettingsTab) => !surroundings().isEmbedded || !NEED_OUR_OWN_SIGN_IN.includes(tab);
  const possible = SETTINGS_TABS.filter(isPossible);
  return observed(session, ({ capabilities }) => possible.filter((tab) => tab !== 'servers' || capabilities?.linkedServers === true));
}

export function SettingsRail({ tab, mailAddress }: { tab: Live<SettingsTab>; mailAddress: Live<string> }) {
  const { settings } = useText();
  return (
    <nav class="rail" aria-label={settings.title}>
      <div class="rail-group">
        <a class="nav-item" href={mailAddress} title={settings.back}>
          <Icon name="back" />
          <span class="nav-label">{settings.back}</span>
        </a>
      </div>
      <div class="rail-group">
        <div class="rail-title">{settings.title}</div>
        <Each of={shownTabs()} by={(each) => each}>
          {(shown) => {
            const each = shown();
            return (
              <a
                class={classes('nav-item', () => each === tab() && 'is-active')}
                href={settingsPath(each)}
                title={settings.tabs[each]}
                aria-current={() => (each === tab() ? 'page' : undefined)}
              >
                <Icon name={ICONS[each]} />
                <span class="nav-label">{settings.tabs[each]}</span>
              </a>
            );
          }}
        </Each>
      </div>
    </nav>
  );
}

export function Settings({ tab, mailbox, onChooseMailbox }: { tab: Live<SettingsTab> } & SettingsProps) {
  const { settings } = useText();
  const chips = createRef<HTMLElement>();
  pageTitle(() => settings.tabs[tab()]);
  effect(() => {
    tab();
    onShown(() => chips.current?.querySelector('[aria-current]')?.scrollIntoView?.({ block: 'nearest', inline: 'center' }));
  });
  return (
    <main class="settings-main">
      <nav class="settings-tabs only-phone" aria-label={settings.title} ref={chips}>
        <Each of={shownTabs()} by={(each) => each}>
          {(shown) => {
            const each = shown();
            return (
              <a
                class={classes('chip', () => each === tab() && 'is-on')}
                href={settingsPath(each)}
                aria-current={() => (each === tab() ? 'page' : undefined)}
              >
                {settings.tabs[each]}
              </a>
            );
          }}
        </Each>
      </nav>
      {() => (
        <div class="settings-page">
          <Tab tab={tab()} mailbox={mailbox} onChooseMailbox={onChooseMailbox} />
        </div>
      )}
    </main>
  );
}

function Tab({ tab, mailbox, onChooseMailbox }: { tab: SettingsTab } & SettingsProps) {
  switch (tab) {
    case 'general':
      return <GeneralSettings mailbox={mailbox} onChooseMailbox={onChooseMailbox} />;
    case 'security':
      return <SecuritySettings />;
    case 'signature':
      return <SignatureSettings mailbox={mailbox} onChooseMailbox={onChooseMailbox} />;
    case 'templates':
      return <TemplateSettings mailbox={mailbox} onChooseMailbox={onChooseMailbox} />;
    case 'labels':
      return <LabelSettings mailbox={mailbox} onChooseMailbox={onChooseMailbox} />;
    case 'rules':
      return <RuleSettings mailbox={mailbox} onChooseMailbox={onChooseMailbox} />;
    case 'away':
      return <AwaySettings mailbox={mailbox} onChooseMailbox={onChooseMailbox} />;
    case 'senders':
      return <SenderSettings mailbox={mailbox} onChooseMailbox={onChooseMailbox} />;
    case 'apps':
      return <MailAppSettings mailbox={mailbox} onChooseMailbox={onChooseMailbox} />;
    case 'import':
      return <ImportSettings mailbox={mailbox} onChooseMailbox={onChooseMailbox} />;
    case 'ai':
      return <AiSettings />;
    case 'servers':
      return <ServerSettings />;
  }
}

export function PageHead({ title, children }: { title: string; children: Child }) {
  return (
    <header class="page-head">
      <h1>{title}</h1>
      <p>{children}</p>
    </header>
  );
}
