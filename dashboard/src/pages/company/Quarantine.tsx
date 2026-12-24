import { Each, action, state } from 'eggmail-ui';
import { company } from '../../api/company';
import type { HeldMail, HeldReason } from '../../api/companyTypes';
import type { Tone } from '../../components/ui';
import { ACTIONS, Button, Card, Chip, Confirmation, DoneNote, EmptyState, PageHeader, PagedList, Problem, Table, numeric } from '../../components/ui';
import { saveBlob } from '../../lib/download';
import { formatBytes, formatDateTime } from '../../lib/format';
import { loadedPages, pageTitle } from '../../lib/hooks';

const REASONS: Record<HeldReason, { label: string; tone: Tone }> = {
  virus: { label: 'Virus', tone: 'bad' },
  dangerous_file: { label: 'Dangerous file', tone: 'bad' },
  company_rule: { label: 'Company rule', tone: 'warn' },
  moderation: { label: 'Waits for a decision', tone: 'info' },
};

export default function Quarantine() {
  pageTitle('Quarantine');
  const list = loadedPages((cursor) => company.quarantine(cursor));
  const releasing = state<HeldMail | null>(null);
  const discarding = state<HeldMail | null>(null);
  const message = state('');
  const save = action(async (mail: HeldMail) => saveBlob(await company.downloadHeld(mail.id), `${mail.subject ?? 'message'}.eml`));
  const done = (text: string) => {
    message.set(text);
    list.reload();
  };
  const titleOf = (mail: HeldMail) => mail.subject || '(no subject)';
  const row = (mail: HeldMail) => {
    const reason = REASONS[mail.reason];
    return (
      <tr>
        <th scope="row">
          {titleOf(mail)}
          <div class="muted small">from {mail.from || '(no sender)'}</div>
        </th>
        <td>{mail.to}</td>
        <td>
          <Chip tone={reason.tone}>{reason.label}</Chip>
          {mail.detail && <div class="muted small">{mail.detail}</div>}
        </td>
        <td>{formatDateTime(mail.receivedAt)}</td>
        <td class="num">{formatBytes(mail.size)}</td>
        <td>
          <div class="row">
            <Button class="btn-small" onClick={() => releasing.set(mail)} aria-label={`Deliver ${titleOf(mail)}`}>
              Deliver
            </Button>
            <Button class="btn-small" onClick={() => void save.run(mail)} aria-label={`Download ${titleOf(mail)}`} disabled={save.isBusy}>
              Download
            </Button>
            <Button class="btn-small" variant="danger" onClick={() => discarding.set(mail)} aria-label={`Delete ${titleOf(mail)}`}>
              Delete
            </Button>
          </div>
        </td>
      </tr>
    );
  };
  return (
    <>
      <PageHeader title="Quarantine" subtitle="Mail that was held back and is in no mailbox. It is deleted by itself after the time received mail is kept." />
      <DoneNote of={message} />
      <Problem of={save.error} />
      <Card title="Held mail">
        <PagedList of={list} empty={() => <EmptyState title="Nothing is held">Mail with a virus, a dangerous file, or caught by a rule appears here.</EmptyState>}>
          {(items) => (
            <Table caption="Held mail" columns={['Message', 'To', 'Why', 'Arrived', numeric('Size'), ACTIONS]}>
              <Each of={items} by={(mail) => mail.id}>
                {(mail) => () => row(mail())}
              </Each>
            </Table>
          )}
        </PagedList>
      </Card>
      <Confirmation
        about={releasing}
        title={(mail) => `Deliver "${titleOf(mail)}"?`}
        confirmLabel="Deliver"
        danger={(mail) => mail.reason === 'virus' || mail.reason === 'dangerous_file'}
        requirePhrase={(mail) => (mail.reason === 'virus' ? 'deliver' : undefined)}
        act={(mail) => company.releaseHeld(mail.id)}
        onDone={(mail) => done(`"${titleOf(mail)}" was delivered to ${mail.to}.`)}
      >
        {(mail) => (
          <p>
            {mail.reason === 'virus' || mail.reason === 'dangerous_file'
              ? 'This message was found to be dangerous. Deliver it only when you are certain that it is not.'
              : `It goes to ${mail.to} as if it had arrived now.`}
          </p>
        )}
      </Confirmation>
      <Confirmation
        about={discarding}
        title={(mail) => `Delete "${titleOf(mail)}"?`}
        confirmLabel="Delete"
        act={(mail) => company.discardHeld(mail.id)}
        onDone={(mail) => done(`"${titleOf(mail)}" was deleted.`)}
      >
        {() => <p>The message is gone for good. The sender is not told.</p>}
      </Confirmation>
    </>
  );
}
