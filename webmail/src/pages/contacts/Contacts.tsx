import { Each, Show, action, createRef, derived, loaded, useLocation } from 'eggmail-ui';
import type { Child, Live } from 'eggmail-ui';
import { personal } from '../../api/mail';
import type { AddressBook, Card as ContactCard, DirectoryEntry, Mailbox } from '../../api/types';
import { Avatar } from '../../components/Avatar';
import { ProblemBanner } from '../../components/Banner';
import { Icon } from '../../components/Icon';
import type { IconName } from '../../components/Icon';
import { PersonalRail } from '../../components/PersonalRail';
import { Placeholder } from '../../components/Placeholder';
import { canWrite } from '../../components/Rail';
import { openSharingDialog } from '../../components/SharingDialog';
import { WhenLoaded } from '../../components/WhenLoaded';
import { useFormats, useText } from '../../i18n';
import { byLetter } from '../../lib/contacts';
import { pageTitle } from '../../lib/hooks';
import { contactsPath } from '../../lib/places';
import type { Book } from '../../lib/places';
import { isPhone } from '../../lib/screen';
import { useApp, useShortcuts } from '../../state/app';
import { ContactForm } from './ContactForm';
import { PersonDetail } from './PersonDetail';
import type { ShownPerson } from './PersonDetail';

interface ContactsProps {
  mailbox: Live<Mailbox>;
  words: Live<string>;
  onLeave: () => void;
}

interface ListedPerson extends ShownPerson {
  key: string;
  about: string;
  isGroup?: boolean;
}

function listedCard(card: ContactCard): ListedPerson {
  const address = card.emails[0]?.value ?? null;
  const about = [card.organization, address, card.phones[0]?.value].find((text) => text && text !== card.name) ?? '';
  return { key: card.id, name: card.name, address, about, card };
}

export default function Contacts({ mailbox, words: typed, onLeave }: ContactsProps) {
  const app = useApp();
  const { dialogs, toasts, composing } = app;
  const texts = useText();
  const { contacts: words } = texts;
  const { query, route } = useLocation();
  pageTitle(words.title);
  const book = derived((): Book => query().book ?? 'own');
  const isCompany = derived(() => book() === 'company');
  const chosenKey = derived(() => query().who ?? null);
  const all = loaded(() => personal.contacts(''));
  const wanted = derived(() => typed().trim());
  const found = loaded(async (stop) => (wanted() ? { words: wanted(), cards: await personal.contacts(wanted(), stop) } : null));
  const isFinding = derived(() => wanted() !== '');
  const cards = derived(() => {
    if (!isFinding()) return all.data();
    return found.data()?.words === wanted() ? found.data()?.cards : undefined;
  });
  const company = loaded((stop) => personal.directory(wanted(), stop));
  const books = loaded(() => personal.addressBooks());
  const sharedBooks = derived(() => (books.data() ?? []).filter(({ access }) => access !== 'own'));
  const ownerShown = derived(() => sharedBooks().find(({ id }) => id === book())?.owner ?? null);

  const ofDirectory = ({ name, address, isGroup }: DirectoryEntry): ListedPerson => ({
    key: address,
    name: name || address,
    address,
    about: address,
    isGroup,
    note: isGroup ? words.group : words.tabs.company,
  });
  const isInBook = ({ owner }: ContactCard) => isFinding() || owner === ownerShown();
  const listed = derived(() => {
    if (isCompany()) return company.data()?.map(ofDirectory);
    return cards()?.filter(isInBook).map(listedCard);
  });
  const source = derived(() => (isCompany() ? company : isFinding() ? found : all));
  const chosen = derived(() => {
    const key = chosenKey();
    const known = isCompany() ? listed() : all.data()?.map(listedCard);
    return key ? known?.find((person) => person.key === key) : undefined;
  });

  const isWriter = derived(() => canWrite(mailbox()));
  const writeTo = (address: string) => void composing.startFromLink(mailbox(), `mailto:${encodeURIComponent(address)}`);
  const show = (who?: string) => route(contactsPath(book(), who), true);
  const reload = () => {
    all.reload();
    found.reload();
  };
  const edit = (contact?: ContactCard) => {
    const title = contact ? words.change(contact.name) : words.create;
    const saved = ({ id }: ContactCard) => {
      reload();
      route(contactsPath(contact ? book() : 'own', id), true);
    };
    dialogs.show(title, (close) => <ContactForm title={title} contact={contact} onSaved={saved} close={close} />);
  };
  const remove = action(async (contact: ContactCard) => {
    const question = { title: words.delete, text: words.deleteText(contact.name), action: words.delete, isDanger: true };
    if (!(await dialogs.confirm(question))) return;
    await personal.removeContact(contact.id);
    toasts.show(words.deleted(contact.name));
    show();
    reload();
  });
  useShortcuts({ compose: () => edit() });
  const title = derived(() => {
    if (isCompany()) return words.tabs.company;
    return ownerShown() ?? words.tabs.own;
  });

  return (
    <>
      <PersonalRail label={words.books} create={words.create} onCreate={() => edit()} onLeave={onLeave}>
        <Books book={book} shared={sharedBooks} ownCount={() => all.data()?.filter(({ owner }) => !owner).length} onLeave={onLeave} />
        <BookTools books={() => books.data() ?? []} onShared={books.reload} onImported={reload} />
      </PersonalRail>
      <section class="list-pane" aria-label={title}>
        <PeopleList
          title={title}
          people={listed}
          source={source}
          chosenKey={chosenKey}
          hrefOf={(who) => contactsPath(book(), who)}
          isSearching={isFinding}
        />
      </section>
      <main class="detail-pane">
        <ProblemBanner error={remove.error} />
        {() => {
          const person = chosen();
          if (!person) return <Placeholder icon="contacts" title={words.choose} text={words.intro} />;
          return (
            <PersonDetail
              person={person}
              mailboxId={mailbox().id}
              canWrite={isWriter()}
              onBack={() => show()}
              onWrite={writeTo}
              onEdit={edit}
              onDelete={(contact) => void remove.run(contact)}
            />
          );
        }}
      </main>
      {isPhone() && (
        <button type="button" class="fab" aria-label={words.create} onClick={() => edit()}>
          <Icon name="plus" />
        </button>
      )}
    </>
  );
}

interface BooksProps {
  book: Live<Book>;
  shared: Live<AddressBook[]>;
  ownCount: Live<number | undefined>;
  onLeave: () => void;
}

function Books({ book, shared, ownCount, onLeave }: BooksProps) {
  const { contacts: words } = useText();
  const { number } = useFormats();
  const hasShared = derived(() => shared().length > 0);
  const item = (id: Book, icon: IconName, label: string, count?: Child) => (
    <a
      class={() => `nav-item${book() === id ? ' is-active' : ''}`}
      href={contactsPath(id)}
      title={label}
      aria-current={() => (book() === id ? 'page' : undefined)}
      onClick={onLeave}
    >
      <Icon name={icon} />
      <span class="nav-label">{label}</span>
      {count}
    </a>
  );
  const own = () => {
    const count = ownCount();
    return count ? <span class="nav-count">{number(count)}</span> : null;
  };
  return (
    <>
      <div class="rail-group">
        <h2 class="rail-title">{words.books}</h2>
        {item('own', 'contacts', words.tabs.own, own)}
        {item('company', 'group', words.tabs.company)}
      </div>
      <Show when={hasShared}>
        {() => (
          <div class="rail-group">
            <h2 class="rail-title">{words.shared}</h2>
            <Each of={shared} by={({ id }) => id}>
              {(each) => item(each().id, 'users', each().owner ?? each().name)}
            </Each>
          </div>
        )}
      </Show>
    </>
  );
}

function BookTools({ books, onShared, onImported }: { books: Live<AddressBook[]>; onShared: () => void; onImported: () => void }) {
  const app = useApp();
  const texts = useText();
  const { contacts: words } = texts;
  const picker = createRef<HTMLInputElement>();
  const own = derived(() => books().find(({ access }) => access === 'own'));
  const isShared = derived(() => (own()?.sharedWith ?? 0) > 0);
  const bring = action(async (file: File) => {
    const { imported, skipped } = await personal.importContacts(file);
    app.toasts.show(words.imported(imported, skipped));
    onImported();
  });
  const share = () => {
    const shared = own();
    if (shared) openSharingDialog(app, { id: shared.id, name: words.title }, onShared);
  };
  return (
    <div class="rail-group">
      <h2 class="rail-title">{words.tabs.own}</h2>
      <button type="button" class="nav-item" disabled={() => !own()} onClick={share}>
        <Icon name="users" />
        <span class="nav-label">{() => (isShared() ? texts.sharing.shared : texts.sharing.share)}</span>
      </button>
      <button type="button" class="nav-item" disabled={bring.isBusy} onClick={() => picker.current?.click()}>
        <Icon name="upload" />
        <span class="nav-label">{words.import}</span>
      </button>
      <a class="nav-item" href={personal.contactsFileAddress()} download>
        <Icon name="download" />
        <span class="nav-label">{words.export}</span>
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
      <ProblemBanner error={bring.error} />
    </div>
  );
}

interface PeopleListProps {
  title: Live<string>;
  people: Live<ListedPerson[] | undefined>;
  source: Live<{ data: Live<unknown>; error: Live<unknown>; reload: () => void }>;
  chosenKey: Live<string | null>;
  hrefOf: (key: string) => string;
  isSearching: Live<boolean>;
}

function PeopleList({ title, people, source, chosenKey, hrefOf, isSearching }: PeopleListProps) {
  const texts = useText();
  const { contacts: words } = texts;
  const count = derived(() => people()?.length ?? 0);
  const loadedPeople = {
    data: people,
    error: () => source().error(),
    reload: () => source().reload(),
  };
  const row = (person: Live<ListedPerson>) => (
    <a class="contact-row" href={() => hrefOf(person().key)} aria-current={() => (chosenKey() === person().key ? 'true' : undefined)}>
      {() => <Avatar person={{ name: person().name, address: person().address ?? person().name }} />}
      <span class="item-text">
        <span class="item-title">
          {() => person().name} {() => person().isGroup && <span class="tag">{words.group}</span>}
        </span>
        <span class="item-sub">{() => person().about}</span>
      </span>
    </a>
  );
  return (
    <>
      <header class="list-head">
        <div class="list-title">
          <h1>{title}</h1>
          <span class="muted">{() => people() && words.count(count())}</span>
        </div>
      </header>
      <div class="list-scroll">
        <WhenLoaded of={loadedPeople} class="card-body">
          {(known) => (
            <>
              <Show when={() => known().length === 0}>
                {() => <Placeholder icon="contacts" title={isSearching() ? texts.search.none : words.none} text={isSearching() ? '' : words.noneText} />}
              </Show>
              <Each of={() => byLetter(known(), ({ name }) => name)} by={({ letter }) => letter}>
                {(group) => (
                  <>
                    <h2 class="list-letter">{() => group().letter}</h2>
                    <Each of={() => group().people} by={({ key }) => key}>
                      {row}
                    </Each>
                  </>
                )}
              </Each>
            </>
          )}
        </WhenLoaded>
      </div>
    </>
  );
}
