import { useText } from '../i18n';
import { CALENDAR_PATH, CONTACTS_PATH, START_PATH } from '../lib/places';
import { Icon } from './Icon';
import type { IconName } from './Icon';

type Part = 'mail' | 'calendar' | 'contacts';

const PARTS: [Part, IconName, string][] = [
  ['mail', 'mail', START_PATH],
  ['calendar', 'calendar', CALENDAR_PATH],
  ['contacts', 'contacts', CONTACTS_PATH],
];

export function AppSwitch({ current, mailAddress = START_PATH }: { current?: Part; mailAddress?: string }) {
  const { parts } = useText();
  return (
    <nav class="app-switch" aria-label={parts.label}>
      {PARTS.map(([part, icon, address]) => (
        <a class="app-switch-item" href={part === 'mail' ? mailAddress : address} title={parts[part]} aria-current={part === current ? 'page' : undefined}>
          <Icon name={icon} />
          <span>{parts[part]}</span>
        </a>
      ))}
    </nav>
  );
}
