import { Show, action, derived } from 'eggmail-ui';
import type { Live } from 'eggmail-ui';
import { mail } from '../api/mail';
import type { Approval, Mailbox, MessageSummary } from '../api/types';
import { useFormats, useText } from '../i18n';
import { hasReason } from '../lib/errors';
import { useApp } from '../state/app';
import { AiAvatar } from './Avatar';
import { ProblemBanner } from './Banner';
import { Button, IconButton } from './Button';
import { MessageBody } from './MessageBody';
import { openedMessage } from './MessageCard';
import { LoadingLines } from './Placeholder';

interface ApprovalCardProps {
  mailbox: Mailbox;
  approval: Approval;
  summary: Live<MessageSummary>;
  canDecide: Live<boolean>;
  onDecided: () => void;
  compose: (link: string) => void;
}

export function ApprovalCard({ mailbox, approval, summary, canDecide, onDecided, compose }: ApprovalCardProps) {
  const { store, toasts, composing } = useApp();
  const texts = useText();
  const { ago } = useFormats();
  const { message, problem, retry } = openedMessage(() => mailbox.id, summary);
  const words = texts.approval;
  const draftId = summary().id;

  const decide = (act: () => Promise<unknown>, done: string) => async () => {
    try {
      await act();
      store.forgetApproval(mailbox.id, approval.id);
      toasts.show(done);
      onDecided();
    } catch (refusal) {
      if (hasReason(refusal, 'draft_changed') || hasReason(refusal, 'already_decided')) void store.refreshApprovals(mailbox.id);
      throw refusal;
    } finally {
      void store.sync(mailbox.id);
    }
  };
  const send = action(decide(() => mail.approve(mailbox.id, approval.id, draftId), words.sent));
  const discard = action(decide(() => mail.discardApproval(mailbox.id, approval.id), words.discarded));
  const isBusy = derived(() => send.isBusy() || discard.isBusy());
  const isLoading = derived(() => !message() && problem() === undefined);

  const rows = derived((): [string, string][] => {
    const opened = message();
    const from = opened?.from ?? { name: mailbox.displayName, address: mailbox.address };
    const { to = [], cc = [], bcc = [] } = opened?.draft ?? {};
    const all: [string, string][] = [
      [texts.composer.from, from.name ? `${from.name} <${from.address}>` : from.address],
      [texts.composer.to, to.join(', ')],
      [texts.composer.cc, cc.join(', ')],
      [texts.composer.bcc, bcc.join(', ')],
      [texts.composer.subject, summary().subject ?? texts.list.noSubject],
    ];
    return all.filter(([, value]) => value);
  });

  return (
    <section class="ai-draft" aria-label={words.label}>
      <div class="ai-draft-head">
        <AiAvatar />
        <div class="grow">
          <strong>{words.by(approval.connection?.name ?? words.unknown)}</strong>
          <span>{words.written(ago(approval.requestedAt))}</span>
        </div>
      </div>
      <dl class="ai-draft-fields">{() => rows().flatMap(([name, value]) => [<dt>{name}</dt>, <dd>{value}</dd>])}</dl>
      <Show when={message}>
        {(opened) => <MessageBody mailboxId={() => mailbox.id} message={opened} origin="ai" onCompose={compose} />}
      </Show>
      {() =>
        isLoading() && (
          <div class="mail-body">
            <LoadingLines />
          </div>
        )
      }
      <ProblemBanner class="msg-notice" error={problem} onRetry={retry} />
      <ProblemBanner class="msg-notice" error={() => send.error() ?? discard.error()} />
      <Show when={canDecide}>
        {() => (
          <div class="ai-draft-foot">
            <Button
              kind="primary"
              icon="send"
              disabled={() => !message() || isBusy()}
              isBusy={send.isBusy}
              onClick={() => void send.run()}
            >
              {words.send}
            </Button>
            <Button icon="pencil" disabled={isBusy} onClick={() => void composing.openDraft(mailbox, draftId)}>
              {texts.edit}
            </Button>
            <Button
              kind="ghost"
              class="only-desktop"
              isBusy={discard.isBusy}
              disabled={isBusy}
              onClick={() => void discard.run()}
            >
              {words.discard}
            </Button>
            <IconButton class="only-phone" icon="trash" label={words.discard} disabled={isBusy} onClick={() => void discard.run()} />
            <span class="hint">{words.hint}</span>
          </div>
        )}
      </Show>
    </section>
  );
}
