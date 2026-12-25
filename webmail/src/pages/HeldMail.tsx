import { Each, Show, action, derived, effect, untracked } from 'eggmail-ui';
import type { Live } from 'eggmail-ui';
import { mail } from '../api/mail';
import type { HeldMail as Held, Mailbox } from '../api/types';
import { ProblemBanner } from '../components/Banner';
import { Button } from '../components/Button';
import { Card } from '../components/Card';
import { Icon } from '../components/Icon';
import { Placeholder } from '../components/Placeholder';
import { canWrite } from '../components/Rail';
import { useFormats, useText } from '../i18n';
import { pageTitle } from '../lib/hooks';
import { observed } from '../lib/observable';
import { useApp } from '../state/app';

export function HeldMail({ mailbox }: { mailbox: Live<Mailbox> }) {
  const { held, personal, store, toasts } = useApp();
  const { held: words } = useText();
  const id = derived(() => mailbox().id);
  const refresh = () => {
    void held.refresh(id());
    void personal.refreshWaiting();
  };
  effect(() => {
    id();
    untracked(refresh);
  });
  pageTitle(words.title);
  const own = observed(held, () => held.of(id()));
  const forGroups = observed(personal, (state) => state.waitingForGroups);
  const isEmpty = derived(() => own().length + forGroups().length === 0);
  const mayRelease = observed(personal, ({ company }) => company.peopleReleaseMail);
  const canDecide = (item: Held) => canWrite(mailbox()) && mayRelease() && item.reason === 'company_rule';
  const decide = action(async (work: () => Promise<void>, done: string) => {
    await work();
    toasts.show(done);
    refresh();
    void store.sync(id());
  });
  return (
    <main class="settings-main wide-main">
      <div class="settings-page">
        <header class="page-head">
          <h1>{words.title}</h1>
          <p>{words.intro}</p>
        </header>
        <ProblemBanner error={decide.error} />
        <Show when={isEmpty}>{() => <Placeholder icon="shield" title={words.none} text={words.noneText} />}</Show>
        <HeldList
          title={words.forGroups}
          items={forGroups}
          isBusy={decide.isBusy}
          canDecide={() => true}
          onRelease={(item) => void decide.run(() => mail.passToGroup(item.id), words.passed)}
          onDiscard={(item) => void decide.run(() => mail.keepFromGroup(item.id), words.refused)}
        />
        <HeldList
          title={words.forYou}
          items={own}
          isBusy={decide.isBusy}
          canDecide={canDecide}
          onRelease={(item) => void decide.run(() => mail.releaseHeld(id(), item.id), words.released)}
          onDiscard={(item) => void decide.run(() => mail.discardHeld(id(), item.id), words.deleted)}
        />
      </div>
    </main>
  );
}

interface HeldListProps {
  title: string;
  items: Live<Held[]>;
  isBusy: Live<boolean>;
  canDecide: (item: Held) => boolean;
  onRelease: (item: Held) => void;
  onDiscard: (item: Held) => void;
}

function HeldList({ title, items, isBusy, canDecide, onRelease, onDiscard }: HeldListProps) {
  const { held: words, list } = useText();
  const { moment } = useFormats();
  const hasSome = derived(() => items().length > 0);
  return (
    <Show when={hasSome}>
      {() => (
        <Card title={title}>
          <ul class="item-list">
            <Each of={items} by={(item) => item.id}>
              {(item) => {
                const { subject, from, to, receivedAt, reason } = item();
                const name = subject || list.noSubject;
                return (
                  <li class="item">
                    <span class="item-icon">
                      <Icon name="shield" />
                    </span>
                    <span class="item-text">
                      <span class="item-title">
                        {name} <span class="tag tag-warn">{words.reasons[reason]}</span>
                      </span>
                      <span class="item-sub">{words.about(from || list.unknownSender, to, moment(receivedAt))}</span>
                    </span>
                    {() =>
                      canDecide(item()) ? (
                        <span class="button-row">
                          <Button size="sm" kind="primary" disabled={isBusy} aria-label={`${words.release}: ${name}`} onClick={() => onRelease(item())}>
                            {words.release}
                          </Button>
                          <Button size="sm" disabled={isBusy} aria-label={`${words.discard}: ${name}`} onClick={() => onDiscard(item())}>
                            {words.discard}
                          </Button>
                        </span>
                      ) : (
                        <span class="muted small">{words.askAdministrator}</span>
                      )
                    }
                  </li>
                );
              }}
            </Each>
          </ul>
        </Card>
      )}
    </Show>
  );
}
