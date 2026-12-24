import { useText } from '../i18n';
import type { Texts } from '../i18n';
import { MODIFIER_KEY } from '../lib/shortcuts';
import type { App } from '../state/app';
import { DialogHead } from './DialogView';

const KEYS: [keyof Texts['shortcuts']['names'], string[]][] = [
  ['next', ['J', 'K']],
  ['open', ['Enter']],
  ['back', ['U']],
  ['select', ['X']],
  ['archive', ['E']],
  ['delete', ['#']],
  ['reply', ['R']],
  ['replyAll', ['A']],
  ['forward', ['F']],
  ['flag', ['S']],
  ['unread', ['Shift', 'U']],
  ['move', ['V']],
  ['label', ['L']],
  ['snooze', ['B']],
  ['undo', ['Z']],
  ['compose', ['C']],
  ['search', ['/']],
  ['inbox', ['G', 'I']],
  ['drafts', ['G', 'D']],
  ['sent', ['G', 'S']],
  ['send', [MODIFIER_KEY, 'Enter']],
  ['close', ['Esc']],
  ['help', ['?']],
];

export function openShortcuts({ dialogs, language }: App): void {
  dialogs.show(language.texts.shortcuts.title, (close) => <ShortcutsSheet close={close} />);
}

function ShortcutsSheet({ close }: { close: () => void }) {
  const { shortcuts } = useText();
  return (
    <>
      <DialogHead title={shortcuts.title} onClose={close} />
      <dl class="shortcut-list">
        {KEYS.map(([name, keys]) => (
          <div>
            <dt>{shortcuts.names[name]}</dt>
            <dd>
              {keys.map((key, index) => (
                <span>
                  {index > 0 && keys[0] === 'G' && ` ${shortcuts.then} `}
                  <kbd>{key}</kbd>{' '}
                </span>
              ))}
            </dd>
          </div>
        ))}
      </dl>
    </>
  );
}
