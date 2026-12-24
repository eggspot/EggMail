import { Each, action, derived, loaded, state } from 'eggmail-ui';
import type { Live } from 'eggmail-ui';
import { personal } from '../api/mail';
import type { SharedPerson, SharingChange } from '../api/types';
import { useText } from '../i18n';
import type { App } from '../state/app';
import { ProblemBanner } from './Banner';
import { Button, IconButton } from './Button';
import { DialogHead } from './DialogView';
import { WhenLoaded } from './WhenLoaded';

interface Shared {
  id: string;
  name: string;
}

export function openSharingDialog({ dialogs, language }: App, shared: Shared, onChanged: () => void): void {
  const title = language.texts.sharing.title(shared.name);
  dialogs.show(title, (close) => <SharingForm title={title} id={shared.id} onChanged={onChanged} close={close} />);
}

function SharingForm({ title, id, onChanged, close }: { title: string; id: string; onChanged: () => void; close: () => void }) {
  const texts = useText();
  const { sharing: words } = texts;
  const known = loaded(() => personal.sharing(id));
  const directory = loaded((stop) => personal.directory('', stop));
  const typed = state('');
  const save = action(async (people: SharingChange[]) => {
    known.setData(await personal.share(id, people));
    onChanged();
  });
  const people = derived(() => known.data()?.people ?? []);
  const kept = ({ userId, canWrite }: SharedPerson): SharingChange => ({ userId, canWrite });
  const add = async () => {
    const address = typed().trim();
    if (!address) return;
    await save.run([...people().map(kept), { address, canWrite: false }]);
    if (!save.error()) typed.set('');
  };
  const allow = (person: SharedPerson, canWrite: boolean) =>
    save.run(people().map((each) => (each.userId === person.userId ? { userId: each.userId, canWrite } : kept(each))));
  const remove = (person: SharedPerson) => save.run(people().filter(({ userId }) => userId !== person.userId).map(kept));
  return (
    <div class="stack">
      <DialogHead title={title} onClose={close} />
      <p class="muted">{words.text}</p>
      <ProblemBanner error={save.error} />
      <WhenLoaded of={known}>
        {() => (
          <ul class="item-list" aria-label={words.people}>
            <Each of={people} by={(person) => person.userId}>
              {(person) => <PersonRow person={person} isBusy={save.isBusy} onAllow={allow} onRemove={remove} />}
            </Each>
          </ul>
        )}
      </WhenLoaded>
      <form
        class="button-row"
        onSubmit={(event) => {
          event.preventDefault();
          void add();
        }}
      >
        <input
          class="input grow"
          type="email"
          list="colleagues"
          aria-label={words.colleague}
          placeholder={words.colleague}
          value={typed}
          onInput={(event) => typed.set(event.currentTarget.value)}
        />
        <datalist id="colleagues">
          {() => (directory.data() ?? []).filter(({ isGroup }) => !isGroup).map(({ name, address }) => <option value={address}>{name}</option>)}
        </datalist>
        <Button kind="primary" type="submit" disabled={() => !typed().trim()} isBusy={save.isBusy}>
          {words.add}
        </Button>
      </form>
      <div class="button-row button-row-end">
        <Button onClick={close}>{texts.close}</Button>
      </div>
    </div>
  );
}

interface PersonRowProps {
  person: Live<SharedPerson>;
  isBusy: Live<boolean>;
  onAllow: (person: SharedPerson, canWrite: boolean) => Promise<unknown>;
  onRemove: (person: SharedPerson) => Promise<unknown>;
}

function PersonRow({ person, isBusy, onAllow, onRemove }: PersonRowProps) {
  const { sharing: words } = useText();
  return (
    <li class="item">
      <span class="item-text">
        <span class="item-title">{() => person().name}</span>
      </span>
      <select
        class="select"
        aria-label={() => words.rightOf(person().name)}
        value={() => (person().canWrite ? 'write' : 'read')}
        disabled={isBusy}
        onChange={(event) => void onAllow(person(), event.currentTarget.value === 'write')}
      >
        <option value="read">{words.read}</option>
        <option value="write">{words.write}</option>
      </select>
      <IconButton icon="close" label={() => words.remove(person().name)} disabled={isBusy} onClick={() => void onRemove(person())} />
    </li>
  );
}
