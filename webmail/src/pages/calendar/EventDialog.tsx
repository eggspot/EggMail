import { Each, Show, action, derived, effect, loaded, onEnd, state } from 'eggmail-ui';
import type { Live } from 'eggmail-ui';
import { personal } from '../../api/mail';
import type { CalendarEntry, CalendarEvent, EventBody, EventScope } from '../../api/types';
import { ProblemBanner } from '../../components/Banner';
import { Button } from '../../components/Button';
import { DialogHead } from '../../components/DialogView';
import { CheckField, Field, TextArea } from '../../components/Field';
import { AttendeeList, EventFacts } from '../../components/MessageExtras';
import { WhenLoaded } from '../../components/WhenLoaded';
import { useText } from '../../i18n';
import { forWholeSeries, isBackwards, ownTimeZone, timesAt, timesOf, writtenTimes } from '../../lib/eventForm';
import type { EventTimes } from '../../lib/eventForm';
import { recipientsOf } from '../../lib/people';
import { REPETITIONS, readRepetition, writeRepetition } from '../../lib/recurrence';
import type { Repetition } from '../../lib/recurrence';
import { useApp } from '../../state/app';
import { Choice } from '../settings/GeneralSettings';
import type { CalendarContext } from './CalendarDialog';

const USUAL_MINUTES = 60;
const REMINDERS = [0, 5, 10, 15, 30, 60, 120, 1440];
const USUAL_REMINDER = 10;
const NO_REMINDER = 'none';
const ASK_AFTER_MS = 500;

interface Opened {
  event: CalendarEvent | null;
  main: CalendarEvent | null;
  times: EventTimes;
}

export function openNewEvent(context: CalendarContext, start: Date, isAllDay: boolean): void {
  const { app } = context;
  const { calendar } = app.language.texts;
  const opened = { event: null, main: null, times: { ...timesAt(start, USUAL_MINUTES), isAllDay } };
  app.dialogs.show(calendar.newEvent, (close) => <EventForm context={context} opened={opened} close={close} />);
}

export function openEvent(context: CalendarContext, entry: CalendarEntry): void {
  const { app } = context;
  const { calendar } = app.language.texts;
  app.dialogs.show(entry.summary || calendar.noTitle, (close) => <LoadedEvent context={context} entry={entry} close={close} />);
}

function LoadedEvent({ context, entry, close }: { context: CalendarContext; entry: CalendarEntry; close: () => void }) {
  const known = loaded(async (): Promise<{ event: CalendarEvent; main: CalendarEvent }> => {
    const main = personal.event(entry.eventId);
    const event = entry.occurrence ? personal.event(entry.eventId, entry.occurrence) : main;
    const [shown, series] = await Promise.all([event, main]);
    return { event: shown, main: series };
  });
  return (
    <WhenLoaded of={known}>
      {(loadedEvent) => {
        const { event, main } = loadedEvent();
        if (!event.isOrganizer || !event.mayChange) return <EventView context={context} event={event} occurrence={entry.occurrence} close={close} />;
        return <EventForm context={context} opened={{ event, main, times: timesOf(event) }} occurrence={entry.occurrence} close={close} />;
      }}
    </WhenLoaded>
  );
}

function ScopeChoice({ scope }: { scope: Live<EventScope> & { set: (scope: EventScope) => void } }) {
  const { calendar } = useText();
  return (
    <Choice<EventScope>
      label={calendar.scope}
      value={scope}
      options={[
        ['one', calendar.scopes.one],
        ['following', calendar.scopes.following],
        ['all', calendar.scopes.all],
      ]}
      onChoose={scope.set}
    />
  );
}

interface EventPartProps {
  context: CalendarContext;
  event: CalendarEvent;
  occurrence: string | null;
  close: () => void;
}

function partOf(occurrence: string | null | undefined, scope: EventScope) {
  if (!occurrence) return {};
  return scope === 'all' ? { scope } : { occurrence, scope };
}

function EventView({ context, event, occurrence, close }: EventPartProps) {
  const { dialogs, language } = useApp();
  const texts = useText();
  const { calendar } = texts;
  const scope = state<EventScope>(occurrence ? 'one' : 'all');
  const remove = action(async () => {
    const question = { title: calendar.removeEvent, text: calendar.removeEventText, action: calendar.removeEvent, isDanger: true };
    if (!event.id || !(await dialogs.confirm(question))) return;
    await personal.removeEvent(event.id, partOf(occurrence, scope()), language.language);
    context.reload();
    close();
  });
  return (
    <div class="stack">
      <DialogHead title={event.summary || calendar.noTitle} onClose={close} />
      <ProblemBanner error={remove.error} />
      <EventFacts event={event} />
      <AttendeeList attendees={event.attendees} organizer={event.organizer} />
      {occurrence && event.mayChange && <ScopeChoice scope={scope} />}
      <div class="button-row button-row-end">
        {event.mayChange && (
          <Button kind="danger" isBusy={remove.isBusy} onClick={() => void remove.run()}>
            {calendar.removeEvent}
          </Button>
        )}
        <Button onClick={close}>{texts.close}</Button>
      </div>
    </div>
  );
}

function EventForm({ context, opened, occurrence, close }: {
  context: CalendarContext;
  opened: Opened;
  occurrence?: string | null;
  close: () => void;
}) {
  const { dialogs, language } = useApp();
  const texts = useText();
  const { calendar: words } = texts;
  const { event, main } = opened;
  const { calendars, mailbox, reload } = context;
  const title = event ? words.editEvent : words.newEvent;

  const summary = state(event?.summary ?? '');
  const times = state(opened.times);
  const setTimes = (change: Partial<EventTimes>) => times.update((before) => ({ ...before, ...change }));
  const [location, description] = [state(event?.location ?? ''), state(event?.description ?? '')];
  const guests = (event?.attendees ?? []).filter((attendee) => !attendee.isMe);
  const attendees = state(guests.map(({ address }) => address).join('\n'));
  const writable = calendars().filter(({ access }) => access !== 'read');
  const usual = writable.find((each) => each.isDefault) ?? writable[0];
  const calendarId = state(event?.calendarId ?? usual?.id ?? '');
  const known = readRepetition(main?.recurrence ?? null, new Date(main?.startsAt ?? Date.now()));
  const repetition = state<Repetition>(known.repetition);
  const until = state(known.until);
  const reminders = event ? event.reminders : [USUAL_REMINDER];
  const reminder = state(reminders.length ? String(reminders[0]) : NO_REMINDER);
  const [isFree, isPrivate] = [state(event?.isFree ?? false), state(event?.isPrivate ?? false)];
  const scope = state<EventScope>(occurrence ? 'one' : 'all');
  const canRepeat = derived(() => scope() !== 'one');
  const isAllDay = derived(() => times().isAllDay);
  const isWrong = derived(() => isBackwards(times()));
  const people = derived(() => recipientsOf(attendees()));
  const hasPeople = derived(() => people().length > 0);
  const wrongPerson = derived(() => people().find((person) => !person.isValid));

  const setStartDay = (startDay: string) =>
    setTimes({ startDay, ...(startDay > times().endDay ? { endDay: startDay } : {}) });

  const save = action(async () => {
    const isSeries = scope() === 'all' && occurrence && main;
    const wanted = isSeries ? forWholeSeries(times(), opened.times, timesOf(main)) : times();
    const chosen = reminder() === NO_REMINDER ? [] : [Number(reminder())];
    const body: EventBody = {
      ...writtenTimes(wanted),
      calendarId: calendarId() || undefined,
      mailboxId: mailbox().id,
      summary: summary().trim(),
      location: location().trim() || undefined,
      description: description().trim() || undefined,
      url: event?.url ?? undefined,
      isFree: isFree(),
      isPrivate: isPrivate(),
      recurrence: canRepeat()
        ? writeRepetition({ repetition: repetition(), until: until(), isAllDay: isAllDay(), known: main?.recurrence ?? null })
        : undefined,
      reminders: chosen,
      attendees: people().map(({ address, name }) => ({ address, name })),
      language: language.language,
    };
    if (event?.id) await personal.changeEvent(event.id, body, partOf(occurrence, scope()));
    else await personal.createEvent(body);
    reload();
    close();
  });
  const remove = action(async () => {
    const question = {
      title: words.deleteEvent,
      text: hasPeople() ? words.deleteEventTells : words.deleteEventText,
      action: words.deleteEvent,
      isDanger: true,
    };
    if (!event?.id || !(await dialogs.confirm(question))) return;
    await personal.removeEvent(event.id, partOf(occurrence, scope()), language.language);
    reload();
    close();
  });

  const reminderChoices = (): [string, string][] => {
    const minutes = [...new Set([...REMINDERS, ...reminders])].sort((a, b) => a - b);
    return [[NO_REMINDER, words.noReminder], ...minutes.map((each): [string, string] => [String(each), words.before(each)])];
  };
  const repetitionChoices = (): [Repetition, string][] => {
    const all: Repetition[] = known.repetition === 'custom' ? [...REPETITIONS, 'custom'] : REPETITIONS;
    return all.map((each) => [each, words.repetitions[each]]);
  };

  return (
    <form
      onSubmit={(submitted) => {
        submitted.preventDefault();
        if (!isWrong() && !wrongPerson()) void save.run();
      }}
    >
      <DialogHead title={title} onClose={close} />
      <ProblemBanner error={() => save.error() ?? remove.error()} />
      <Field label={words.summary} maxLength={500} autofocus={!event} value={summary} onChangeText={summary.set} />
      <CheckField label={words.isAllDay} isOn={isAllDay} onChange={(isOn) => setTimes({ isAllDay: isOn })} />
      <div class="field-pair">
        <Field label={words.startDay} type="date" required value={() => times().startDay} onChangeText={setStartDay} />
        <Show when={() => !isAllDay()}>
          {() => <Field label={words.startTime} type="time" required value={() => times().startClock} onChangeText={(startClock) => setTimes({ startClock })} />}
        </Show>
      </div>
      <div class="field-pair">
        <Field
          label={words.endDay}
          type="date"
          required
          value={() => times().endDay}
          problem={() => (isWrong() ? words.backwards : undefined)}
          onChangeText={(endDay) => setTimes({ endDay })}
        />
        <Show when={() => !isAllDay()}>
          {() => <Field label={words.endTime} type="time" required value={() => times().endClock} onChangeText={(endClock) => setTimes({ endClock })} />}
        </Show>
      </div>
      {opened.times.timeZone !== ownTimeZone() && <p class="hint">{words.timeZone(opened.times.timeZone)}</p>}
      {occurrence && <ScopeChoice scope={scope} />}
      <Show when={canRepeat}>
        {() => (
          <div class="field-pair">
            <Choice<Repetition> label={words.repeat} value={repetition} options={repetitionChoices()} onChoose={repetition.set} />
            <Show when={() => !['never', 'custom'].includes(repetition())}>
              {() => <Field label={words.repeatsUntil} hint={words.repeatsUntilHint} type="date" value={until} onChangeText={until.set} />}
            </Show>
          </div>
        )}
      </Show>
      <Field label={words.location} maxLength={500} value={location} onChangeText={location.set} />
      <TextArea
        label={words.people}
        hint={words.peopleHint}
        rows={2}
        value={attendees}
        problem={() => {
          const wrong = wrongPerson();
          return wrong ? texts.composer.invalid(wrong.address) : undefined;
        }}
        onChangeText={attendees.set}
      />
      <Show when={hasPeople}>{() => <BusyPeople addresses={() => people().filter(({ isValid }) => isValid).map(({ address }) => address)} times={times} />}</Show>
      <TextArea label={words.description} rows={3} value={description} onChangeText={description.set} />
      <div class="field-pair">
        <Choice label={words.reminders} value={reminder} options={reminderChoices()} onChoose={reminder.set} />
        <Choice label={words.calendar} value={calendarId} options={writable.map(({ id, name, owner }) => [id, owner ? `${name || words.title} (${owner})` : name || words.title])} onChoose={calendarId.set} />
      </div>
      <CheckField label={words.isFree} isOn={isFree} onChange={isFree.set} />
      <CheckField label={words.isPrivate} hint={words.isPrivateHint} isOn={isPrivate} onChange={isPrivate.set} />
      <div class="button-row button-row-end">
        {event && (
          <Button kind="danger" isBusy={remove.isBusy} onClick={() => void remove.run()}>
            {words.deleteEvent}
          </Button>
        )}
        <Button onClick={close}>{texts.cancel}</Button>
        <Button kind="primary" type="submit" isBusy={save.isBusy}>
          {() => (hasPeople() ? words.saveAndInvite : texts.save)}
        </Button>
      </div>
    </form>
  );
}

function BusyPeople({ addresses, times }: { addresses: Live<string[]>; times: Live<EventTimes> }) {
  const { calendar: words } = useText();
  const wanted = derived(() => {
    const { isAllDay, startDay, startClock, endDay, endClock } = times();
    const [from, until] = isAllDay
      ? [new Date(`${startDay}T00:00`), new Date(`${endDay}T23:59`)]
      : [new Date(`${startDay}T${startClock}`), new Date(`${endDay}T${endClock}`)];
    const isPossible = until > from && addresses().length > 0;
    return isPossible ? JSON.stringify([addresses(), from.toISOString(), until.toISOString()]) : '';
  });
  const asked = state('');
  effect(() => {
    const next = wanted();
    const timer = setTimeout(() => asked.set(next), ASK_AFTER_MS);
    onEnd(() => clearTimeout(timer));
  });
  const found = loaded(async () => {
    if (!asked()) return [];
    const [who, from, until] = JSON.parse(asked()) as [string[], string, string];
    return personal.busyTimes(who, from, until);
  });
  return (
    <ul class="attendees">
      <Each of={() => (found.data() ?? []).filter(({ isKnown }) => isKnown)} by={(person) => person.address}>
        {(person) => (
          <li>
            <span>{person().address}</span>
            {() =>
              person().busy.length ? <span class="tag tag-warn">{words.isBusy}</span> : <span class="tag tag-ok">{words.isAvailable}</span>
            }
          </li>
        )}
      </Each>
    </ul>
  );
}
