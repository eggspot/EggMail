import type { Child } from 'eggmail-ui';
import { surroundings } from '../../../web-shared/surroundings';
import { useText } from '../i18n';
import { settingsPath } from '../lib/places';
import { useApp } from '../state/app';
import { Button } from './Button';
import { Icon } from './Icon';

interface PersonalRailProps {
  label: string;
  create: string;
  onCreate: () => void;
  onLeave: () => void;
  children: Child;
}

export function PersonalRail({ label, create, onCreate, onLeave, children }: PersonalRailProps) {
  const texts = useText();
  const { session } = useApp();
  return (
    <nav class="rail" aria-label={label}>
      <Button
        kind="primary"
        icon="plus"
        class="compose-btn"
        title={create}
        aria-keyshortcuts="C"
        onClick={() => {
          onLeave();
          onCreate();
        }}
      >
        <span>{create}</span>
        <kbd aria-hidden="true">C</kbd>
      </Button>
      {children}
      <div class="rail-group only-phone">
        <a class="nav-item" href={settingsPath('general')} onClick={onLeave}>
          <Icon name="settings" />
          <span class="nav-label">{texts.menu.settings}</span>
        </a>
        {!surroundings().isEmbedded && (
          <button type="button" class="nav-item" onClick={() => void session.signOut()}>
            <Icon name="sign-out" />
            <span class="nav-label">{texts.signIn.signOut}</span>
          </button>
        )}
      </div>
    </nav>
  );
}
