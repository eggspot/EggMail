import { derived } from 'eggmail-ui';
import type { Child, Live } from 'eggmail-ui';
import type { Mailbox } from '../../api/types';
import { Banner } from '../../components/Banner';
import { Card } from '../../components/Card';
import { MailboxSelect } from '../../components/MailboxSelect';
import { useText } from '../../i18n';
import { observed } from '../../lib/observable';
import { useApp } from '../../state/app';

interface MailboxCardProps {
  title: string;
  mailbox: Live<Mailbox>;
  onChooseMailbox: (mailbox: Mailbox) => void;
  end?: Child;
  needsManage?: boolean;
  children: (mailboxId: string) => Child;
}

export function isManaged({ permission, status }: Mailbox): boolean {
  return permission === 'manage' && status === 'active';
}

export function MailboxCard({ title, mailbox, onChooseMailbox, end, needsManage, children }: MailboxCardProps) {
  const { store } = useApp();
  const { settings } = useText();
  const mailboxId = derived(() => mailbox().id);
  const isFixed = derived(() => needsManage === true && !isManaged(mailbox()));
  const mailboxes = observed(store, (state) => state.mailboxes);
  return (
    <Card
      title={title}
      text={() => mailbox().address}
      end={
        <>
          <MailboxSelect label={settings.mailbox} mailboxes={mailboxes} value={mailboxId} onChoose={onChooseMailbox} />
          {end}
        </>
      }
    >
      {() =>
        isFixed() && (
          <div class="card-body">
            <Banner kind="info">{settings.needsManage}</Banner>
          </div>
        )
      }
      {() => children(mailboxId())}
    </Card>
  );
}
