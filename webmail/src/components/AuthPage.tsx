import type { Child } from 'eggmail-ui';
import { LANGUAGES, useText } from '../i18n';
import type { Language } from '../i18n';
import { START_PATH } from '../lib/places';
import { useApp } from '../state/app';
import { Icon } from './Icon';
import { Menu, MenuItem } from './Menu';
import { Brand } from './Topbar';

export function AuthPage({ isWide, children }: { isWide?: boolean; children: Child }) {
  return (
    <div class="auth">
      <a class="brand auth-brand" href={START_PATH}>
        <Brand />
      </a>
      <main class={`auth-card${isWide ? ' auth-card-wide' : ''}`}>{children}</main>
      <div class="auth-foot">
        <LanguageSwitch />
      </div>
    </div>
  );
}

function LanguageSwitch() {
  const { language } = useApp();
  const { general, languageName } = useText();
  return (
    <Menu
      label={general.language}
      trigger={(props) => (
        <button class="lang-switch" type="button" title={general.language} {...props}>
          <Icon name="globe" size="sm" />
          {languageName}
          <Icon name="chevron-down" size="sm" />
        </button>
      )}
    >
      {(close) =>
        (Object.keys(LANGUAGES) as Language[]).map((each) => (
          <MenuItem
            label={LANGUAGES[each].languageName}
            isChosen={each === language.language}
            onChoose={() => {
              close();
              language.choose(each);
            }}
          />
        ))
      }
    </Menu>
  );
}
