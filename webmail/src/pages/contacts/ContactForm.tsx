import { action, derived, state } from 'eggmail-ui';
import { ApiError, personal } from '../../api/mail';
import type { Card as ContactCard, CardBody, ContactEntry } from '../../api/types';
import { ProblemBanner } from '../../components/Banner';
import { Button } from '../../components/Button';
import { DialogHead } from '../../components/DialogView';
import { Field, TextArea } from '../../components/Field';
import { useText } from '../../i18n';
import { NO_CARD } from '../../lib/contacts';

const linesOf = (entries: ContactEntry[]) => entries.map(({ value }) => value).join('\n');

function entriesOf(text: string, before: ContactEntry[]): ContactEntry[] {
  const values = text.split('\n').map((line) => line.trim()).filter(Boolean);
  return values.map((value) => before.find((entry) => entry.value === value) ?? { value, kind: null });
}

interface ContactFormProps {
  title: string;
  contact?: ContactCard;
  onSaved: (contact: ContactCard) => void;
  close: () => void;
}

export function ContactForm({ title, contact, onSaved, close }: ContactFormProps) {
  const texts = useText();
  const { contacts: words } = texts;
  const { id: _id, owner, mayChange, ...known } = contact ?? { id: '', owner: null, mayChange: true, ...NO_CARD };
  const [name, organization, role] = [state(known.name), state(known.organization ?? ''), state(known.title ?? '')];
  const [emails, phones, addresses] = [state(linesOf(known.emails)), state(linesOf(known.phones)), state(linesOf(known.addresses))];
  const [birthday, note] = [state(known.birthday ?? ''), state(known.note ?? '')];
  const save = action(async () => {
    const isRenamed = name().trim() !== known.name;
    const body: CardBody = {
      ...known,
      ...(isRenamed ? { givenName: null, familyName: null } : {}),
      name: name().trim(),
      organization: organization().trim() || null,
      title: role().trim() || null,
      emails: entriesOf(emails(), known.emails),
      phones: entriesOf(phones(), known.phones),
      addresses: entriesOf(addresses(), known.addresses),
      birthday: birthday().trim() || null,
      note: note().trim() || null,
    };
    const saved = contact ? await personal.replaceContact(contact.id, body) : await personal.createContact(body);
    close();
    onSaved(saved);
  });
  const problemOf = (field: string) => () => {
    const error = save.error();
    if (!(error instanceof ApiError)) return undefined;
    return error.fieldErrors.find((each) => each.field.split(/[.[]/)[0] === field)?.message;
  };
  const otherProblem = derived(() => {
    const error = save.error();
    const isShown = error instanceof ApiError && error.fieldErrors.some(({ field }) => field !== '$');
    return isShown ? undefined : error;
  });
  return (
    <form
      onSubmit={(event) => {
        event.preventDefault();
        void save.run();
      }}
    >
      <DialogHead title={title} onClose={close} />
      <ProblemBanner error={otherProblem} />
      {owner && <p class="muted">{mayChange ? words.ofSomebody(owner) : words.onlyRead(owner)}</p>}
      <Field label={words.name} maxLength={200} autofocus={!contact} value={name} problem={problemOf('name')} onChangeText={name.set} />
      <TextArea label={words.emails} hint={words.onePerLine} rows={2} value={emails} problem={problemOf('emails')} onChangeText={emails.set} />
      <TextArea label={words.phones} rows={2} value={phones} problem={problemOf('phones')} onChangeText={phones.set} />
      <div class="field-pair">
        <Field label={words.organization} maxLength={500} value={organization} problem={problemOf('organization')} onChangeText={organization.set} />
        <Field label={words.role} maxLength={500} value={role} problem={problemOf('title')} onChangeText={role.set} />
      </div>
      <TextArea label={words.addresses} rows={2} value={addresses} problem={problemOf('addresses')} onChangeText={addresses.set} />
      <Field label={words.birthday} type="date" value={birthday} problem={problemOf('birthday')} onChangeText={birthday.set} />
      <TextArea label={words.note} rows={3} value={note} problem={problemOf('note')} onChangeText={note.set} />
      <div class="button-row button-row-end">
        <Button onClick={close}>{texts.cancel}</Button>
        <Button kind="primary" type="submit" isBusy={save.isBusy} disabled={() => !mayChange || (!name().trim() && !emails().trim())}>
          {texts.save}
        </Button>
      </div>
    </form>
  );
}
