import { action, createRef, state } from 'eggmail-ui';
import type { Live } from 'eggmail-ui';
import { personal } from '../../api/mail';
import type { Calendar, LabelColor, Mailbox } from '../../api/types';
import { ProblemBanner } from '../../components/Banner';
import { Button } from '../../components/Button';
import { DialogHead } from '../../components/DialogView';
import { Field } from '../../components/Field';
import { Icon } from '../../components/Icon';
import { openSharingDialog } from '../../components/SharingDialog';
import { useText } from '../../i18n';
import { useApp } from '../../state/app';
import type { App } from '../../state/app';
import { ColorChoice } from '../settings/LabelSettings';

export interface CalendarContext {
  app: App;
  mailbox: Live<Mailbox>;
  calendars: Live<Calendar[]>;
  reload: () => void;
}

export function openCalendarDialog({ app, reload }: CalendarContext, calendar?: Calendar): void {
  const { calendar: words } = app.language.texts;
  if (calendar && calendar.access !== 'own') {
    app.dialogs.show(calendar.name, (close) => <SharedCalendar calendar={calendar} onLeft={reload} close={close} />);
    return;
  }
  const title = calendar ? words.editCalendar(calendar.name) : words.newCalendar;
  app.dialogs.show(title, (close) => <CalendarForm title={title} calendar={calendar} onChanged={reload} close={close} />);
}

function SharedCalendar({ calendar, onLeft, close }: { calendar: Calendar; onLeft: () => void; close: () => void }) {
  const texts = useText();
  const { calendar: words } = texts;
  const leave = action(async () => {
    await personal.leave(calendar.id);
    onLeft();
    close();
  });
  const owner = calendar.owner ?? '';
  return (
    <div class="stack">
      <DialogHead title={calendar.name || words.title} onClose={close} />
      <ProblemBanner error={leave.error} />
      <p>{calendar.access === 'write' ? words.sharedToWrite(owner) : words.sharedToRead(owner)}</p>
      <div class="button-row button-row-end">
        <Button kind="danger" isBusy={leave.isBusy} onClick={() => void leave.run()}>
          {words.leave}
        </Button>
        <Button onClick={close}>{texts.close}</Button>
      </div>
    </div>
  );
}

interface CalendarFormProps {
  title: string;
  calendar?: Calendar;
  onChanged: () => void;
  close: () => void;
}

function CalendarForm({ title, calendar, onChanged, close }: CalendarFormProps) {
  const app = useApp();
  const { dialogs, toasts } = app;
  const texts = useText();
  const { calendar: words } = texts;
  const share = () => {
    close();
    if (calendar) openSharingDialog(app, { id: calendar.id, name: calendar.name || words.title }, onChanged);
  };
  const name = state(calendar?.name ?? '');
  const color = state<LabelColor>(calendar?.color ?? 'green');
  const picker = createRef<HTMLInputElement>();
  const finish = () => {
    onChanged();
    close();
  };
  const save = action(async () => {
    const wanted = name().trim();
    if (calendar) await personal.changeCalendar(calendar.id, { name: wanted, color: color() });
    else await personal.createCalendar(wanted, color());
    finish();
  });
  const remove = action(async () => {
    if (!calendar) return;
    const question = { title: words.deleteCalendar, text: words.deleteCalendarText(calendar.name), action: words.deleteCalendar, isDanger: true };
    if (!(await dialogs.confirm(question))) return;
    await personal.removeCalendar(calendar.id);
    finish();
  });
  const bring = action(async (file: File) => {
    if (!calendar) return;
    const { imported, skipped } = await personal.importCalendar(calendar.id, file);
    toasts.show(words.imported(imported, skipped));
    onChanged();
  });
  return (
    <form
      onSubmit={(event) => {
        event.preventDefault();
        if (name().trim()) void save.run();
      }}
    >
      <DialogHead title={title} onClose={close} />
      <ProblemBanner error={() => save.error() ?? remove.error() ?? bring.error()} />
      <Field label={words.calendarName} maxLength={100} autofocus value={name} onChangeText={name.set} />
      <ColorChoice value={color} onChoose={color.set} />
      {calendar && (
        <div class="button-row">
          <Button size="sm" icon="users" onClick={share}>
            {calendar.sharedWith ? texts.sharing.shared : texts.sharing.share}
          </Button>
          <Button size="sm" icon="upload" isBusy={bring.isBusy} onClick={() => picker.current?.click()}>
            {words.import}
          </Button>
          <a class="btn btn-secondary btn-sm" href={personal.calendarFileAddress(calendar.id)} download>
            <Icon name="download" size="sm" />
            {words.export}
          </a>
          <input
            ref={picker}
            type="file"
            accept=".ics,text/calendar"
            hidden
            onChange={(event) => {
              const file = event.currentTarget.files?.[0];
              event.currentTarget.value = '';
              if (file) void bring.run(file);
            }}
          />
        </div>
      )}
      <div class="button-row button-row-end">
        {calendar && !calendar.isDefault && (
          <Button kind="danger" isBusy={remove.isBusy} onClick={() => void remove.run()}>
            {words.deleteCalendar}
          </Button>
        )}
        <Button onClick={close}>{texts.cancel}</Button>
        <Button kind="primary" type="submit" disabled={() => !name().trim()} isBusy={save.isBusy}>
          {texts.save}
        </Button>
      </div>
    </form>
  );
}
