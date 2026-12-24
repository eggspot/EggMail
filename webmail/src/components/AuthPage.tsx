import type { ComponentChildren } from 'preact';
import { LANGUAGES, useText } from '../i18n';
import type { Language } from '../i18n';
import { useObserved } from '../lib/observable';
import { START_PATH } from '../lib/places';
import { useApp } from '../state/app';
import { Icon } from './Icon';
import { Menu, MenuItem } from './Menu';
import { Brand } from './Topbar';

export function AuthPage({ isWide, children }: { isWide?: boolean; children: ComponentChildren }) {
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
  const chosen = useObserved(language, (state) => state.language);
  return (
    <Menu
      label={general.language}
      trigger={({ buttonRef, ...rest }) => (
        <button class="lang-switch" type="button" title={general.language} ref={buttonRef} {...rest}>
          <Icon name="globe" size="sm" />
          {languageName}
          <Icon name="chevron-down" size="sm" />
        </button>
      )}
    >
      {(close) =>
        (Object.keys(LANGUAGES) as Language[]).map((each) => (
          <MenuItem
            key={each}
            label={LANGUAGES[each].languageName}
            isChosen={each === chosen}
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
