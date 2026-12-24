import { Each, Show, action, createRef, derived, loaded, state } from 'eggmail-ui';
import type { Live } from 'eggmail-ui';
import { ApiError, personal } from '../../api/mail';
import type { Card as ContactCard, CardBody, ContactEntry, DirectoryEntry, Mailbox } from '../../api/types';
import { Avatar } from '../../components/Avatar';
import { ProblemBanner } from '../../components/Banner';
import { Button, IconButton } from '../../components/Button';
import { Card } from '../../components/Card';
import { DialogHead } from '../../components/DialogView';
import { Field, TextArea } from '../../components/Field';
import { Icon } from '../../components/Icon';
import { Placeholder } from '../../components/Placeholder';
import { canWrite } from '../../components/Rail';
import { openSharingDialog } from '../../components/SharingDialog';
import { WhenLoaded } from '../../components/WhenLoaded';
import { useText } from '../../i18n';
import { NO_CARD } from '../../lib/contacts';
import { pageTitle } from '../../lib/hooks';
import { useApp } from '../../state/app';

type Tab = 'own' | 'company';

export default function Contacts({ mailbox }: { mailbox: Live<Mailbox> }) {
  const app = useApp();
  const { dialogs, toasts, composing } = app;
  const texts = useText();
  const { contacts: words } = texts;
  pageTitle(words.title);
  const tab = state<Tab>('own');
  const typed = state('');
  const own = loaded((stop) => personal.contacts(typed().trim(), stop));
  const company = loaded((stop) => personal.directory(typed().trim(), stop));
  const picker = createRef<HTMLInputElement>();
  const bring = action(async (file: File) => {
    const { imported, skipped } = await personal.importContacts(file);
    toasts.show(words.imported(imported, skipped));
    own.reload();
  });
  const books = loaded(() => personal.addressBooks());
  const shareBook = () => {
    const book = books.data()?.find(({ access }) => access === 'own');
    if (book) openSharingDialog(app, { id: book.id, name: words.title }, books.reload);
  };
  const isShared = derived(() => (books.data() ?? []).some(({ sharedWith }) => sharedWith > 0));
  const isWriter = derived(() => canWrite(mailbox()));
  const writeTo = (address: string) => void composing.startFromLink(mailbox(), `mailto:${encodeURIComponent(address)}`);
  const open = (contact?: ContactCard) => {
    const title = contact ? contact.name : words.create;
    dialogs.show(title, (close) => <ContactForm title={title} contact={contact} onChanged={own.reload} close={close} />);
  };
  return (
    <main class="settings-main">
      <div class="settings-page">
        <header class="page-head">
          <h1>{words.title}</h1>
          <p>{words.intro}</p>
        </header>
        <ProblemBanner error={bring.error} />
        <Card
          title={
            <span class="tabs" role="tablist" aria-label={words.title}>
              {(['own', 'company'] as const).map((each) => (
                <button
                  type="button"
                  role="tab"
                  class={() => `tab${tab() === each ? ' is-active' : ''}`}
                  aria-selected={() => tab() === each}
                  onClick={() => tab.set(each)}
                >
                  {words.tabs[each]}
                </button>
              ))}
            </span>
          }
          end={
            <Button kind="primary" icon="plus" onClick={() => open()}>
              {words.create}
            </Button>
          }
          foot={
            <>
              <Button size="sm" icon="users" disabled={() => !books.data()} onClick={shareBook}>
                {() => (isShared() ? texts.sharing.shared : texts.sharing.share)}
              </Button>
              <Button size="sm" icon="upload" isBusy={bring.isBusy} onClick={() => picker.current?.click()}>
                {words.import}
              </Button>
              <a class="btn btn-secondary btn-sm" href={personal.contactsFileAddress()} download>
                <Icon name="download" size="sm" />
                {words.export}
              </a>
              <input
                ref={picker}
                type="file"
                accept=".vcf,text/vcard"
                hidden
                onChange={(event) => {
                  const file = event.currentTarget.files?.[0];
                  event.currentTarget.value = '';
                  if (file) void bring.run(file);
                }}
              />
            </>
          }
        >
          <div class="card-body">
            <input
              class="input"
              type="search"
              aria-label={words.find}
              placeholder={words.find}
              value={typed}
              onInput={(event) => typed.set(event.currentTarget.value)}
            />
          </div>
          {() =>
            tab() === 'own' ? (
              <WhenLoaded of={own} class="card-body">
                {(known) => <OwnContacts contacts={known} canWrite={isWriter} onOpen={open} onWrite={writeTo} />}
              </WhenLoaded>
            ) : (
              <WhenLoaded of={company} class="card-body">
                {(known) => <Directory entries={known} canWrite={isWriter} onWrite={writeTo} />}
              </WhenLoaded>
            )
          }
        </Card>
      </div>
    </main>
  );
}

interface OwnContactsProps {
  contacts: Live<ContactCard[]>;
  canWrite: Live<boolean>;
  onOpen: (contact: ContactCard) => void;
  onWrite: (address: string) => void;
}

function OwnContacts({ contacts, canWrite: isWriter, onOpen, onWrite }: OwnContactsProps) {
  const { contacts: words } = useText();
  const isEmpty = derived(() => contacts().length === 0);
  return (
    <>
      <Show when={isEmpty}>{() => <Placeholder icon="users" title={words.none} text={words.noneText} />}</Show>
      <ul class="item-list">
        <Each of={contacts} by={(contact) => contact.id}>
          {(contact) => () => {
            const { name, organization, emails, phones, owner } = contact();
            const [email] = emails;
            return (
              <li class="item">
                <Avatar person={{ name, address: email?.value ?? name }} />
                <button type="button" class="item-text item-open" onClick={() => onOpen(contact())}>
                  <span class="item-title">{name}</span>
                  <span class="item-sub">
                    {[organization, email?.value, phones[0]?.value, owner && words.ofSomebody(owner)].filter((text) => text && text !== name).join(' · ')}
                  </span>
                </button>
                {email && isWriter() && (
                  <IconButton icon="mail" label={words.write(name)} onClick={() => onWrite(email.value)} />
                )}
              </li>
            );
          }}
        </Each>
      </ul>
    </>
  );
}

interface DirectoryProps {
  entries: Live<DirectoryEntry[]>;
  canWrite: Live<boolean>;
  onWrite: (address: string) => void;
}

function Directory({ entries, canWrite: isWriter, onWrite }: DirectoryProps) {
  const { contacts: words } = useText();
  return (
    <ul class="item-list">
      <Each of={entries} by={(entry) => entry.address}>
        {(entry) => {
          const { name, address, isGroup } = entry();
          return (
            <li class="item">
              <Avatar person={{ name, address }} />
              <span class="item-text">
                <span class="item-title">
                  {name || address} {isGroup && <span class="tag">{words.group}</span>}
                </span>
                <span class="item-sub">{address}</span>
              </span>
              {() => isWriter() && <IconButton icon="mail" label={words.write(name || address)} onClick={() => onWrite(address)} />}
            </li>
          );
        }}
      </Each>
    </ul>
  );
}

const linesOf = (entries: ContactEntry[]) => entries.map(({ value }) => value).join('\n');

function entriesOf(text: string, before: ContactEntry[]): ContactEntry[] {
  const values = text.split('\n').map((line) => line.trim()).filter(Boolean);
  return values.map((value) => before.find((entry) => entry.value === value) ?? { value, kind: null });
}

interface ContactFormProps {
  title: string;
  contact?: ContactCard;
  onChanged: () => void;
  close: () => void;
}

function ContactForm({ title, contact, onChanged, close }: ContactFormProps) {
  const { dialogs, toasts } = useApp();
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
    if (contact) await personal.replaceContact(contact.id, body);
    else await personal.createContact(body);
    onChanged();
    close();
  });
  const remove = action(async () => {
    if (!contact) return;
    const question = { title: words.delete, text: words.deleteText(contact.name), action: words.delete, isDanger: true };
    if (!(await dialogs.confirm(question))) return;
    await personal.removeContact(contact.id);
    toasts.show(words.deleted(contact.name));
    onChanged();
    close();
  });
  const problemOf = (field: string) => () => {
    const error = save.error();
    if (!(error instanceof ApiError)) return undefined;
    return error.fieldErrors.find((each) => each.field.split(/[.[]/)[0] === field)?.message;
  };
  const otherProblem = derived(() => {
    const error = save.error() ?? remove.error();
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
        {contact && mayChange && (
          <Button kind="danger" isBusy={remove.isBusy} onClick={() => void remove.run()}>
            {words.delete}
          </Button>
        )}
        <Button onClick={close}>{texts.cancel}</Button>
        <Button kind="primary" type="submit" isBusy={save.isBusy} disabled={() => !mayChange || (!name().trim() && !emails().trim())}>
          {texts.save}
        </Button>
      </div>
    </form>
  );
}
