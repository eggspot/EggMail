import { Each, Show, action, derived, onEnd, state } from 'eggmail-ui';
import { company } from '../../api/company';
import type { CompanyPerson } from '../../api/companyTypes';
import { ApiError } from '../../api/client';
import { friendlyMessage } from '../../api/errorMessages';
import { AreaField } from '../../components/AreaField';
import { Button, CheckField, Chip, Field, Notice, Problem, Table } from '../../components/ui';
import { saveBlob } from '../../lib/download';
import { MOST_PEOPLE, passwordFile, peopleIn } from '../../lib/peopleList';
import type { ListedPerson } from '../../lib/peopleList';

interface Added {
  id: string;
  name: string;
  userName: string;
  password: string;
}

const EXAMPLE = 'Anna Nguyen, anna@example.com\nBao Tran, bao@example.com';
const LARGEST_FILE_BYTES = 1024 ** 2;

const isAboutThePerson = (error: unknown) => error instanceof ApiError && [400, 409].includes(error.status);

function reasonOf(error: unknown): string {
  const problems = error instanceof ApiError ? error.fieldErrors.map(({ message }) => message) : [];
  return problems.join(' ') || (error instanceof ApiError && error.detail) || friendlyMessage(error);
}

export function AddSeveralPeople({ canAddMailbox, onAdded }: { canAddMailbox: boolean; onAdded: (count: number) => void }) {
  const text = state('');
  const hasMailbox = state(canAddMailbox);
  const fileProblem = state('');
  const isChecked = state(false);
  const refused = state<Record<string, string>>({});
  const added = state<Added[]>([]);
  const progress = state<{ done: number; all: number } | null>(null);
  let isShown = true;
  onEnd(() => {
    isShown = false;
  });
  const listed = derived(() => peopleIn(text()));
  const problems = derived(() => listed().filter(({ problem }) => problem));
  const hasAdded = derived(() => added().length > 0);

  const listProblem = () => {
    if (!isChecked()) return undefined;
    if (!listed().length) return 'Enter at least one person.';
    if (listed().length > MOST_PEOPLE) return `At most ${MOST_PEOPLE} people at a time.`;
    return problems().length ? problems().map(({ line, problem }) => `Line ${line}: ${problem}`).join(' ') : undefined;
  };
  const change = (value: string) => {
    text.set(value);
    isChecked.set(false);
    refused.set({});
  };
  const readFile = async (input: HTMLInputElement) => {
    const file = input.files?.[0];
    input.value = '';
    if (!file) return;
    const isTooLarge = file.size > LARGEST_FILE_BYTES;
    fileProblem.set(isTooLarge ? 'The file is larger than 1 MB. Choose a list with one person in each line.' : '');
    if (!isTooLarge) change(await file.text());
  };
  const keep = (person: CompanyPerson) =>
    added.update((all) => [...all, { id: person.id, name: person.name ?? '', userName: person.userName, password: person.password ?? '' }]);

  const add = action(async () => {
    const people = listed();
    const left = new Map<number, ListedPerson>(people.map((person) => [person.line, person]));
    let count = 0;
    refused.set({});
    try {
      for (const [done, { line, name, address }] of people.entries()) {
        if (!isShown) return;
        progress.set({ done, all: people.length });
        try {
          keep(await company.createPerson({ ...(name ? { name } : {}), userName: address, role: 'member', ...(hasMailbox() ? { mailbox: { address } } : {}) }));
          left.delete(line);
          count += 1;
        } catch (error) {
          if (!isAboutThePerson(error)) throw error;
          refused.update((all) => ({ ...all, [address]: reasonOf(error) }));
        }
      }
    } finally {
      progress.set(null);
      text.set([...left.values()].map((person) => person.text).join('\n'));
      isChecked.set(false);
      if (count) onAdded(count);
    }
  });
  const submit = (e: Event) => {
    e.preventDefault();
    isChecked.set(true);
    if (!listProblem()) void add.run();
  };
  const label = () => {
    const now = progress();
    if (now) return `Adding ${now.done + 1} of ${now.all}`;
    const count = listed().length;
    return count > 1 ? `Add ${count} people` : 'Add people';
  };

  return (
    <div class="stack">
      <form class="stack" onSubmit={submit} noValidate>
        <AreaField
          label="One person in each line"
          rows={6}
          value={text}
          onInput={change}
          placeholder={EXAMPLE}
          error={listProblem}
          hint="A name and a mail address, copied from a spreadsheet or separated by a comma. Everybody signs in with the address."
        />
        <Field label="Or read a file" error={() => fileProblem() || undefined} hint="CSV or text. Nothing is added before you press the button.">
          {({ id, describedBy, invalid }) => (
            <input
              id={id}
              type="file"
              accept=".csv,.tsv,.txt,text/csv,text/plain"
              aria-describedby={describedBy}
              aria-invalid={invalid}
              onChange={(e) => void readFile(e.currentTarget)}
            />
          )}
        </Field>
        {canAddMailbox && <CheckField label="Create a mailbox for each person" checked={hasMailbox} onChange={hasMailbox.set} />}
        <Problem of={add.error} title="Not everybody was added. The people who are left stay in the list." />
        {() => {
          const reasons = Object.entries(refused());
          return reasons.length > 0 && !add.isBusy() && (
            <Notice tone="bad" title={`${reasons.length} could not be added and ${reasons.length === 1 ? 'stays' : 'stay'} in the list`}>
              <ul>
                {reasons.map(([address, reason]) => (
                  <li>
                    {address}: {reason}
                  </li>
                ))}
              </ul>
            </Notice>
          );
        }}
        <div class="row end">
          <Button type="submit" variant="primary" busy={add.isBusy}>
            {label}
          </Button>
        </div>
      </form>
      <Show when={hasAdded}>
        {() => (
          <div class="stack">
            <Notice tone="warn" title="Save the passwords now">
              They are shown only once. Give each person theirs over a safe channel; they choose their own at the first sign-in.
            </Notice>
            <Table caption="First passwords" columns={['Person', 'Sign-in name', 'First password']}>
              <Each of={added} by={({ id }) => id}>
                {(person) => (
                  <tr>
                    <th scope="row">{() => person().name || <Chip>no name</Chip>}</th>
                    <td>{() => person().userName}</td>
                    <td>
                      <code>{() => person().password}</code>
                    </td>
                  </tr>
                )}
              </Each>
            </Table>
            <div class="row">
              <Button onClick={() => saveBlob(new Blob([passwordFile(added())], { type: 'text/csv' }), 'first-passwords.csv')} disabled={add.isBusy}>
                Download as CSV
              </Button>
              <Button onClick={() => added.set([])} disabled={add.isBusy}>
                I have saved them
              </Button>
            </div>
          </div>
        )}
      </Show>
    </div>
  );
}
