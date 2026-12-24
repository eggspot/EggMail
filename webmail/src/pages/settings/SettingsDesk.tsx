import { useLocation } from 'eggmail-ui';
import type { Live } from 'eggmail-ui';
import type { Mailbox } from '../../api/types';
import { AppSwitch } from '../../components/AppSwitch';
import { SearchBox } from '../../components/SearchBox';
import { Topbar } from '../../components/Topbar';
import { useText } from '../../i18n';
import { mailPath, SEARCH } from '../../lib/places';
import type { SettingsTab } from '../../lib/places';
import { Settings, SettingsRail } from './Settings';

interface SettingsDeskProps {
  mailbox: Live<Mailbox>;
  tab: Live<SettingsTab>;
  mailAddress: Live<string>;
  onChooseMailbox: (mailbox: Mailbox) => void;
}

export default function SettingsDesk({ mailbox, tab, mailAddress, onChooseMailbox }: SettingsDeskProps) {
  const texts = useText();
  const { route } = useLocation();
  const search = (words: string) => {
    if (words) route(mailPath(mailbox().id, SEARCH, null, new URLSearchParams({ q: words }).toString()));
  };
  const toMail = () => route(mailAddress());
  return (
    <div class="app app-two">
      <Topbar
        title={() => texts.settings.title}
        mailbox={mailbox}
        search={<SearchBox words={() => ''} isOpen={() => false} onSearch={search} onClear={() => undefined} />}
        onBack={() => toMail}
        onOpenDrawer={toMail}
        onChooseMailbox={onChooseMailbox}
      />
      <AppSwitch mailAddress={mailAddress()} />
      <SettingsRail tab={tab} mailAddress={mailAddress} />
      <Settings tab={tab} mailbox={mailbox} onChooseMailbox={onChooseMailbox} />
    </div>
  );
}
