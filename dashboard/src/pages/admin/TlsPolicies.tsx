import { Each, Show, action, derived, loaded, state } from 'eggmail-ui';
import { api } from '../../api/endpoints';
import { fieldErrors } from '../../api/errorMessages';
import type { TlsPolicy, TlsPolicyLevel } from '../../api/types';
import { SelectField } from '../../components/SelectField';
import {
  Button,
  Card,
  Chip,
  Confirmation,
  Dialog,
  DoneNote,
  EmptyState,
  Listed,
  Notice,
  PageHeader,
  Problem,
  Table,
  TextField,
  WhenLoaded,
} from '../../components/ui';
import { pageTitle } from '../../lib/hooks';

export const TLS_LEVELS: { value: TlsPolicyLevel; label: string; hint: string }[] = [
  { value: 'may', label: 'may: TLS when offered, any certificate (the default)', hint: 'STARTTLS when the server offers it, plaintext otherwise. An MTA-STS or DANE policy of the destination can only make this stricter.' },
  { value: 'encrypt', label: 'encrypt: TLS required, certificate not checked', hint: 'Mail is deferred (and finally bounces) when the server cannot do TLS. MTA-STS and DANE still apply on top.' },
  { value: 'verify', label: 'verify: TLS required, certificate checked', hint: 'The certificate must be valid for the mail server host name. MTA-STS and DANE still apply on top.' },
  { value: 'none', label: 'none: never use TLS', hint: 'Mail goes in plaintext and MTA-STS and DANE are not consulted, even where the destination publishes an enforcing policy.' },
];

const levelTone = (l: TlsPolicyLevel) => (l === 'none' ? 'bad' : l === 'may' ? 'neutral' : 'ok');

interface PolicyFormProps {
  policy?: TlsPolicy;
  onSaved: (p: TlsPolicy) => void;
  onCancel?: () => void;
  submitLabel: string;
}

function PolicyForm({ policy, onSaved, onCancel, submitLabel }: PolicyFormProps) {
  const pattern = state(policy?.domainPattern ?? '');
  const level = state<TlsPolicyLevel>(policy?.level ?? 'verify');
  const isAcknowledged = state(false);
  const isForAll = derived(() => pattern().trim() === '*');
  const isAllOff = derived(() => isForAll() && level() === 'none');
  const isStrictForAll = derived(() => isForAll() && (level() === 'verify' || level() === 'encrypt'));
  const save = action(async () => {
    const body = { domainPattern: pattern().trim(), level: level(), ...(isAllOff() ? { acknowledgeInsecure: true } : {}) };
    onSaved(policy ? await api.updateTlsPolicy(policy.id, body) : await api.createTlsPolicy(body));
    if (!policy) pattern.set('');
  });
  const errors = derived(() => fieldErrors(save.error()));
  const isExplained = derived(() => !!(errors().domainPattern || errors().level || errors().acknowledgeInsecure));
  const boxId = `ack-${policy?.id ?? 'new'}`;
  return (
    <form
      class="stack"
      noValidate
      onSubmit={(e) => {
        e.preventDefault();
        void save.run();
      }}
    >
      <div class="form-grid">
        <TextField
          label="Recipient domain"
          value={pattern}
          onInput={pattern.set}
          error={() => errors().domainPattern}
          placeholder="example.com, *.example.com or *"
          hint="A domain name, *.suffix for every subdomain at any depth (add the domain itself separately to cover it), or * for every destination. The most specific pattern wins."
          autocomplete="off"
          spellcheck={false}
        />
        <SelectField
          label="TLS level"
          value={level}
          choices={TLS_LEVELS}
          onChange={level.set}
          error={() => errors().level}
          hint={() => TLS_LEVELS.find((each) => each.value === level())?.hint}
        />
      </div>
      {() =>
        level() === 'none' && (
          <Notice tone="warn">Level none turns TLS off for these destinations. MTA-STS and DANE are not consulted for them.</Notice>
        )
      }
      <Show when={isAllOff}>
        {() => (
          <div class="stack">
            <Notice tone="bad" title="This turns TLS off for every destination">
              <p>Mail would go in plaintext everywhere, including to servers that publish an enforcing MTA-STS or DANE policy.</p>
            </Notice>
            <div class="check">
              <input id={boxId} type="checkbox" checked={isAcknowledged} onChange={(e) => isAcknowledged.set(e.currentTarget.checked)} />
              <label for={boxId}>I understand that all mail will be sent without TLS and without MTA-STS or DANE</label>
            </div>
            {() => errors().acknowledgeInsecure && <div class="error-text">{errors().acknowledgeInsecure}</div>}
          </div>
        )}
      </Show>
      {() =>
        isStrictForAll() && (
          <Notice tone="warn">This applies to every destination: mail to servers without {level() === 'verify' ? 'a valid certificate or ' : ''}STARTTLS is deferred and finally bounces.</Notice>
        )
      }
      <Problem of={() => (isExplained() ? undefined : save.error())} />
      <div class="row end">
        {onCancel && <Button onClick={onCancel}>Cancel</Button>}
        <Button
          type="submit"
          variant="primary"
          busy={save.isBusy}
          disabled={() => !pattern().trim() || (isAllOff() && !isAcknowledged())}
        >
          {submitLabel}
        </Button>
      </div>
    </form>
  );
}

function PolicyRow({ p, onEdit, onDelete }: { p: TlsPolicy; onEdit: () => void; onDelete: () => void }) {
  return (
    <tr>
      <th scope="row">
        <code>{p.domainPattern}</code>
      </th>
      <td>
        <Chip tone={levelTone(p.level)}>{p.level}</Chip>
        {p.warnings.map((warning) => (
          <div class="muted small">{warning}</div>
        ))}
      </td>
      <td>
        <div class="row">
          <Button class="btn-small" onClick={onEdit} aria-label={`Edit ${p.domainPattern}`}>
            Edit
          </Button>
          <Button class="btn-small" variant="danger" onClick={onDelete} aria-label={`Delete ${p.domainPattern}`}>
            Delete
          </Button>
        </div>
      </td>
    </tr>
  );
}

export default function TlsPolicies() {
  pageTitle('TLS policies');
  const list = loaded(() => api.tlsPolicies());
  const editing = state<TlsPolicy | null>(null);
  const deleting = state<TlsPolicy | null>(null);
  const message = state('');
  const done = (text: string) => {
    message.set(text);
    list.reload();
  };
  const close = () => editing.set(null);

  return (
    <>
      <PageHeader
        title="TLS policies"
        subtitle="How outgoing mail uses TLS, per recipient domain. Without a policy a destination gets the default: TLS when offered, plaintext otherwise, with MTA-STS and DANE applied where the destination publishes them."
      />
      <DoneNote of={message} />
      <WhenLoaded of={list}>
        {(policies) => (
          <Card title="Policies">
            <Listed items={policies} empty={() => <EmptyState title="No policies">Every destination uses the default.</EmptyState>}>
              {() => (
                <Table caption="TLS policies" columns={['Recipient domain', 'Level', 'Actions']}>
                  <Each of={policies} by={(p) => p.id}>
                    {(p) => () => <PolicyRow p={p()} onEdit={() => editing.set(p())} onDelete={() => deleting.set(p())} />}
                  </Each>
                </Table>
              )}
            </Listed>
          </Card>
        )}
      </WhenLoaded>

      <Card title="Add a policy">
        <PolicyForm submitLabel="Add policy" onSaved={(p) => done(`Policy for ${p.domainPattern} added.`)} />
      </Card>

      <Card title="How a policy combines with MTA-STS and DANE">
        <ul class="stack">
          <li>A destination with usable DANE (TLSA records, DNSSEC validated by your resolver) always gets DANE, whatever its level. MTA-STS is ignored for it, and a broken DANE setup is never overridden.</li>
          <li>Otherwise a destination with an MTA-STS policy in enforce mode needs TLS and a valid certificate, whatever its level; in testing mode the level is the floor.</li>
          <li>The level decides everything else. Only <code>none</code> can make a destination weaker than what it publishes, because it switches the lookups off.</li>
          <li>The most specific pattern wins: an exact domain, then the longest <code>*.suffix</code>, then <code>*</code>. <code>*.example.com</code> covers every subdomain at any depth but not <code>example.com</code> itself; add a policy for it too.</li>
          <li>A policy applies to direct delivery. Mail that goes through a relay route is only as protected as the connection to the relay and the relay's own onward delivery.</li>
        </ul>
        <p class="muted small">Changes reach the delivery engine of this server at once and other servers within 30 seconds. They apply to the next delivery attempt, including retries of mail already queued.</p>
      </Card>

      {() => {
        const policy = editing();
        if (!policy) return null;
        const saved = (p: TlsPolicy) => {
          close();
          done(`Policy for ${p.domainPattern} saved.`);
        };
        return (
          <Dialog title={`Edit ${policy.domainPattern}`} onClose={close}>
            <PolicyForm policy={policy} submitLabel="Save" onCancel={close} onSaved={saved} />
          </Dialog>
        );
      }}
      <Confirmation
        about={deleting}
        title={(p) => `Delete the policy for ${p.domainPattern}?`}
        confirmLabel="Delete policy"
        act={(p) => api.deleteTlsPolicy(p.id)}
        onDone={(p) => done(`Policy for ${p.domainPattern} deleted.`)}
      >
        {() => <p>Matching destinations fall back to the next less specific pattern, or to the default.</p>}
      </Confirmation>
    </>
  );
}
