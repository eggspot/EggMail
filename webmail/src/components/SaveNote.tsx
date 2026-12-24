import { Show } from 'eggmail-ui';
import type { Live } from 'eggmail-ui';
import { useText } from '../i18n';
import { Icon } from './Icon';

export function SaveNote({ isShown }: { isShown: Live<boolean> }) {
  const { saved } = useText();
  return (
    <Show when={isShown}>
      {() => (
        <span class="save-state" role="status">
          <Icon name="check" size="sm" />
          {saved}
        </span>
      )}
    </Show>
  );
}
