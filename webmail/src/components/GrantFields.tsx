import { Each, Show, derived, state, uniqueId } from 'eggmail-ui';
import type { Child, Live } from 'eggmail-ui';
import type { Grant, RecipientRule, SendingMode } from '../api/types';
import { useText } from '../i18n';
import { listedRecipients, MOST_A_DAY } from '../lib/grants';
import type { GrantableMailbox } from '../lib/grants';
import { CheckField } from './Field';

interface GrantFieldsProps {
  grant: Live<Grant>;
  mailboxes: Live<GrantableMailbox[]>;
  onChange: (change: Partial<Grant>) => void;
}

function RadioField<T extends string>({ name, value, chosen, label, hint, onChoose }: {
  name: string;
  value: T;
  chosen: Live<T>;
  label: Child;
  hint?: string;
  onChoose: (value: T) => void;
}) {
  return (
    <label class="check">
      <input type="radio" name={name} value={value} checked={() => value === chosen()} onChange={() => onChoose(value)} />
      <span class="check-text">
        <span>{label}</span>
        {hint && <span class="hint">{hint}</span>}
      </span>
    </label>
  );
}

export function GrantFields({ grant, mailboxes, onChange }: GrantFieldsProps) {
  const { ai } = useText();
  const words = ai.grant;
  const id = uniqueId();
  const sending = derived(() => grant().sending);
  const maySend = derived(() => sending() !== 'never');
  const toggleMailbox = (mailboxId: string, isOn: boolean) => {
    const { mailboxIds } = grant();
    onChange({ mailboxIds: isOn ? [...mailboxIds, mailboxId] : mailboxIds.filter((each) => each !== mailboxId) });
  };
  const chooseSending = (chosen: SendingMode) => onChange({ sending: chosen });
  return (
    <>
      <fieldset class="fieldset">
        <legend>{words.mailboxes}</legend>
        <Each of={mailboxes} by={(mailbox) => mailbox.id}>
          {(mailbox) => {
            const { id: mailboxId, address, displayName, permission } = mailbox();
            return (
              <CheckField
                label={displayName || address}
                hint={[address, permission === 'read' && words.readOnlyMailbox].filter(Boolean).join(' · ')}
                isOn={() => grant().mailboxIds.includes(mailboxId)}
                onChange={(isOn) => toggleMailbox(mailboxId, isOn)}
              />
            );
          }}
        </Each>
      </fieldset>
      <fieldset class="fieldset">
        <legend>{words.may}</legend>
        <CheckField label={words.read} hint={words.readHint} isOn isDisabled onChange={() => undefined} />
        <CheckField
          label={words.drafts}
          hint={words.draftsHint}
          isOn={() => grant().canDraft}
          onChange={(canDraft) => onChange({ canDraft })}
        />
        <CheckField
          label={words.organize}
          hint={words.organizeHint}
          isOn={() => grant().canOrganize}
          onChange={(canOrganize) => onChange({ canOrganize })}
        />
      </fieldset>
      <fieldset class="fieldset">
        <legend>{words.sending}</legend>
        <RadioField
          name={`${id}-sending`}
          value="never"
          chosen={sending}
          label={words.never}
          hint={words.neverHint}
          onChoose={chooseSending}
        />
        <RadioField
          name={`${id}-sending`}
          value="with_approval"
          chosen={sending}
          label={
            <>
              {words.withApproval} <span class="tag tag-ok">{words.recommended}</span>
            </>
          }
          hint={words.withApprovalHint}
          onChoose={chooseSending}
        />
        <RadioField
          name={`${id}-sending`}
          value="direct"
          chosen={sending}
          label={words.direct}
          hint={words.directHint}
          onChoose={chooseSending}
        />
        <Show when={maySend}>{() => <SendingLimits id={id} grant={grant} onChange={onChange} />}</Show>
      </fieldset>
    </>
  );
}

function SendingLimits({ id, grant, onChange }: { id: string; grant: Live<Grant>; onChange: (change: Partial<Grant>) => void }) {
  const { ai } = useText();
  const words = ai.grant;
  const typedList = state(grant().allowedRecipients.join('\n'));
  const recipients = derived(() => grant().recipients);
  const isListed = derived(() => recipients() === 'list');
  const rules: [RecipientRule, string][] = [
    ['known_contacts', words.knownOnly],
    ['list', words.listOnly],
    ['anyone', words.anyone],
  ];
  return (
    <div class="choice-indent" role="group" aria-label={words.toWhom}>
      <div role="radiogroup" aria-label={words.toWhom}>
        {rules.map(([rule, label]) => (
          <RadioField
            name={`${id}-recipients`}
            value={rule}
            chosen={recipients}
            label={label}
            onChoose={(chosen) => onChange({ recipients: chosen })}
          />
        ))}
      </div>
      <Show when={isListed}>
        {() => (
        <div class="field">
          <textarea
            class="textarea"
            rows={3}
            aria-label={words.listOnly}
            aria-describedby={`${id}-list-hint`}
            spellcheck={false}
            value={typedList}
            onInput={(event) => {
              typedList.set(event.currentTarget.value);
              onChange({ allowedRecipients: listedRecipients(event.currentTarget.value) });
            }}
          />
          <span class="hint" id={`${id}-list-hint`}>
            {words.listHint}
          </span>
        </div>
        )}
      </Show>
      <label class="row row-wrap" for={`${id}-limit`}>
        <span>{words.atMost}</span>
        <input
          class="input input-sm"
          id={`${id}-limit`}
          type="number"
          min={1}
          max={MOST_A_DAY}
          value={() => grant().dailySendLimit}
          onChange={(event) => {
            const typed = Math.round(event.currentTarget.valueAsNumber) || 1;
            onChange({ dailySendLimit: Math.min(MOST_A_DAY, Math.max(1, typed)) });
          }}
        />
        <span>{words.aDay}</span>
      </label>
    </div>
  );
}
