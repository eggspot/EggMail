import type { ComponentChildren } from 'preact';
import { useLayoutEffect, useRef } from 'preact/hooks';
import type { Mailbox } from '../../api/types';
import { Icon } from '../../components/Icon';
import type { IconName } from '../../components/Icon';
import { useText } from '../../i18n';
import { useTitle } from '../../lib/hooks';
import { useObserved } from '../../lib/observable';
import { SETTINGS_TABS, settingsPath } from '../../lib/places';
import type { SettingsTab } from '../../lib/places';
import { useApp } from '../../state/app';
import { AiSettings } from './AiSettings';
import { GeneralSettings } from './GeneralSettings';
import { ImportSettings } from './ImportSettings';
import { MailAppSettings } from './MailAppSettings';
import { ServerSettings } from './ServerSettings';
import { SignatureSettings } from './SignatureSettings';

const ICONS: Record<SettingsTab, IconName> = {
  general: 'settings',
  signature: 'signature',
  apps: 'device',
  import: 'download',
  ai: 'spark',
  servers: 'globe',
};

export interface SettingsProps {
  mailbox: Mailbox;
  onChooseMailbox: (mailbox: Mailbox) => void;
}

function useTabs(): SettingsTab[] {
  const { session } = useApp();
  const hasServers = useObserved(session, (state) => state.capabilities?.linkedServers === true);
  return SETTINGS_TABS.filter((tab) => tab !== 'servers' || hasServers);
}

export function SettingsRail({ tab, mailAddress }: { tab: SettingsTab; mailAddress: string }) {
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
        {useTabs().map((each) => (
          <a
            key={each}
            class={`nav-item${each === tab ? ' is-active' : ''}`}
            href={settingsPath(each)}
            title={settings.tabs[each]}
            aria-current={each === tab ? 'page' : undefined}
          >
            <Icon name={ICONS[each]} />
            <span class="nav-label">{settings.tabs[each]}</span>
          </a>
        ))}
      </div>
    </nav>
  );
}

export function Settings({ tab, ...props }: { tab: SettingsTab } & SettingsProps) {
  const { settings } = useText();
  useTitle(settings.tabs[tab]);
  const active = useRef<HTMLAnchorElement>(null);
  useLayoutEffect(() => active.current?.scrollIntoView({ block: 'nearest', inline: 'center' }), [tab]);
  return (
    <main class="settings-main">
      <nav class="settings-tabs only-phone" aria-label={settings.title}>
        {useTabs().map((each) => (
          <a
            key={each}
            ref={each === tab ? active : undefined}
            class={`chip${each === tab ? ' is-on' : ''}`}
            href={settingsPath(each)}
            aria-current={each === tab ? 'page' : undefined}
          >
            {settings.tabs[each]}
          </a>
        ))}
      </nav>
      <div class="settings-page" key={tab}>
        <Tab tab={tab} {...props} />
      </div>
    </main>
  );
}

function Tab({ tab, mailbox, onChooseMailbox }: { tab: SettingsTab } & SettingsProps) {
  switch (tab) {
    case 'general':
      return <GeneralSettings mailbox={mailbox} onChooseMailbox={onChooseMailbox} />;
    case 'signature':
      return <SignatureSettings mailbox={mailbox} onChooseMailbox={onChooseMailbox} />;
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

export function PageHead({ title, children }: { title: string; children: ComponentChildren }) {
  return (
    <header class="page-head">
      <h1>{title}</h1>
      <p>{children}</p>
    </header>
  );
}
