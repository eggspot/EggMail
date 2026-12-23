import { useState } from 'preact/hooks';
import type { Mailbox } from '../../api/types';
import { AuthPage } from '../../components/AuthPage';
import { MailboxAvatar } from '../../components/Avatar';
import { Button } from '../../components/Button';
import { CheckField } from '../../components/Field';
import { Icon } from '../../components/Icon';
import { useFormats, useText } from '../../i18n';
import { useTitle } from '../../lib/hooks';
import { useVersion } from '../../lib/observable';
import { useApp } from '../../state/app';

export function MailboxChooser({ onChoose }: { onChoose: (mailbox: Mailbox) => void }) {
  const { store, session, preferences } = useApp();
  const texts = useText();
  const { choose } = texts;
  const { number } = useFormats();
  const [isRemembered, setIsRemembered] = useState(true);
  useVersion(store);
  useTitle(choose.title);
  const noteOf = (mailbox: Mailbox) => {
    const kinds = [mailbox.isShared ? choose.shared : choose.personal, mailbox.permission === 'read' && choose.readOnly];
    return `${mailbox.address} · ${kinds.filter(Boolean).join(', ')}`;
  };
  return (
    <AuthPage>
      <div>
        <h1>{choose.title}</h1>
        <p class="muted">{choose.intro(session.me?.user ?? '')}</p>
      </div>
      <ul class="choice-list">
        {store.mailboxes.map((mailbox) => (
          <li key={mailbox.id}>
            <button
              type="button"
              class="choice"
              onClick={() => {
                preferences.firstMailbox = isRemembered ? mailbox.id : null;
                onChoose(mailbox);
              }}
            >
              <MailboxAvatar mailbox={mailbox} size="lg" />
              <span class="mailbox-text">
                <span class="mailbox-name">{mailbox.displayName || mailbox.address}</span>
                <span class="mailbox-address">{noteOf(mailbox)}</span>
              </span>
              {mailbox.unseenCount > 0 && (
                <span class="count" aria-label={choose.unread(mailbox.unseenCount)}>
                  {number(mailbox.unseenCount)}
                </span>
              )}
              <Icon name="chevron-right" />
            </button>
          </li>
        ))}
      </ul>
      <CheckField label={choose.remember} isOn={isRemembered} onChange={setIsRemembered} />
      <Button kind="ghost" class="btn-block" icon="sign-out" onClick={() => void session.signOut()}>
        {texts.signIn.signOut}
      </Button>
    </AuthPage>
  );
}
