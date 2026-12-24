import { invalid, listing, missing, newId, refuseFor } from '../http.mjs';
import { plain } from '../mailbox.mjs';

const DAY_MS = 86_400_000;
const MOST_DAYS = 800;
const STEPS = { DAILY: 1, WEEKLY: 7 };

const isCard = (text) => text.includes('BEGIN:VCARD');
const lineOf = (card, name) => new RegExp(`^${name}[^:\\r\\n]*:(.+)$`, 'mi').exec(card)?.[1].trim();

function daysOf(event) {
  if (!event.recurrence) return [0];
  const [, kind] = /FREQ=(\w+)/.exec(event.recurrence) ?? [];
  const [, every = '1'] = /INTERVAL=(\d+)/.exec(event.recurrence) ?? [];
  const step = (STEPS[kind] ?? 30) * Number(every);
  return Array.from({ length: Math.ceil(MOST_DAYS / step) }, (_, index) => index * step);
}

function instancesOf(event, from, until) {
  return daysOf(event).flatMap((days) => {
    const [startsAt, endsAt] = [event.startsAt, event.endsAt].map((time) => new Date(new Date(time).getTime() + days * DAY_MS).toISOString());
    const occurrence = event.recurrence ? startsAt.replace(/[-:]|\.\d+/g, '') : null;
    if (startsAt >= until || endsAt <= from || event.leftOut?.includes(occurrence)) return [];
    const { id, calendarId, summary, location, isAllDay, isFree, reminders, attendees, isOrganizer, myAnswer } = event;
    const shown = isAllDay ? { start: startsAt.slice(0, 10), end: endsAt.slice(0, 10) } : { start: startsAt, end: endsAt };
    return [
      {
        eventId: id, calendarId, occurrence, summary, location, startsAt, endsAt, ...shown, isAllDay, isFree, isCancelled: false,
        isRepeating: event.recurrence !== null, reminders, hasAttendees: attendees.length > 0, isOrganizer, myAnswer,
      },
    ];
  });
}

function eventOf(body, organizer) {
  const isAllDay = !body.start.includes('T');
  const instant = (text) => new Date(isAllDay ? `${text}T00:00:00Z` : text).toISOString();
  if (instant(body.end) < instant(body.start)) invalid('end', 'Must be after the start.');
  const attendees = (body.attendees ?? []).map(({ address, name = null }) => ({ address, name, answer: 'waiting', isOptional: false, isMe: false }));
  return {
    calendarId: body.calendarId,
    occurrence: null,
    summary: body.summary || null,
    description: body.description ?? null,
    location: body.location ?? null,
    url: body.url ?? null,
    start: isAllDay ? body.start : `${body.start}:00`,
    end: isAllDay ? body.end : `${body.end}:00`,
    timeZone: isAllDay ? null : body.timeZone,
    isAllDay,
    startsAt: instant(body.start),
    endsAt: instant(body.end),
    isFree: body.isFree ?? false,
    isPrivate: body.isPrivate ?? false,
    isCancelled: false,
    recurrence: body.recurrence ?? null,
    isRepeating: Boolean(body.recurrence),
    reminders: body.reminders ?? [],
    organizer: attendees.length ? { ...organizer, answer: 'accepted', isOptional: false, isMe: true } : null,
    attendees,
    isOrganizer: true,
    myAnswer: null,
  };
}

export function addPersonalRoutes(router, state) {
  const company = { name: 'Gốm Mộc', forwarding: 'anywhere', allowsAppPasswords: true, peopleReleaseMail: true };
  const preferences = () => ({ ...state.preferences, company });
  router.add('GET', 'mail/preferences', preferences);
  router.add('PATCH', 'mail/preferences', ({ body }) => {
    Object.assign(state.preferences, body);
    return preferences();
  });
  router.add('GET', 'mail/notifications/key', () => ({ publicKey: Buffer.alloc(65, 4).toString('base64url') }));
  router.add('POST', 'mail/notifications/subscribe', () => undefined);
  router.add('POST', 'mail/notifications/unsubscribe', () => undefined);

  const matches = (texts, q = '') => plain(texts.filter(Boolean).join(' ')).includes(plain(q));
  const contactOf = ({ params }) => state.contacts.find(({ id }) => id === params.contactId) ?? missing('contact');
  const checked = (body) => {
    body.emails.forEach(({ value }, index) => /^\S+@\S+\.\S+$/.test(value) || invalid(`emails[${index}].value`, 'Not a valid email address.'));
    return { ...body, name: body.name || body.emails[0]?.value };
  };
  router.add('GET', 'mail/contacts', ({ query }) => {
    const found = state.contacts.filter(({ name, organization, emails }) => matches([name, organization, ...emails.map(({ value }) => value)], query.q));
    return listing(found.sort((a, b) => a.name.localeCompare(b.name)));
  });
  router.add('POST', 'mail/contacts', ({ body }) => {
    const contact = { id: newId(), ...checked(body) };
    state.contacts.push(contact);
    return { status: 201, body: contact };
  });
  router.add('PUT', 'mail/contacts/{contactId}', (context) => Object.assign(contactOf(context), checked(context.body)));
  router.add('DELETE', 'mail/contacts/{contactId}', (context) => {
    const gone = contactOf(context);
    state.contacts = state.contacts.filter((contact) => contact !== gone);
  });
  router.add(
    'POST',
    'mail/contacts/import',
    ({ raw }) => {
      const cards = raw.toString('utf8').split('END:VCARD').filter(isCard);
      if (!cards.length) invalid('$', 'The file holds no contact cards.');
      for (const card of cards) {
        const email = lineOf(card, 'EMAIL');
        const emails = email ? [{ value: email, kind: null }] : [];
        state.contacts.push({ ...state.contacts[0], id: newId(), name: lineOf(card, 'FN') ?? email, organization: null, phones: [], emails });
      }
      return { imported: cards.length, skipped: 0 };
    },
    { isRaw: true },
  );
  router.add('GET', 'mail/contacts/export', () => ({ file: Buffer.from('BEGIN:VCARD\r\nEND:VCARD\r\n'), fileName: 'contacts.vcf', type: 'text/vcard' }));
  router.add('GET', 'mail/directory', ({ query }) =>
    listing(state.mailboxes.map(({ address, displayName }) => ({ name: displayName, address, isGroup: false })).filter(({ name, address }) => matches([name, address], query.q))),
  );

  const people = [{ userId: newId(), name: 'Vũ Quỳnh Mai', address: 'mai@gommoc.example' }];
  const ownCollection = ({ params }) =>
    [...state.calendars, state.addressBook].find(({ id }) => id === params.collectionId) ?? missing('calendar or address book');
  router.add('GET', 'mail/address-books', () => listing([state.addressBook]));
  router.add('GET', 'mail/sharing/{collectionId}', (context) => ({ people: state.shares.get(ownCollection(context).id) ?? [] }));
  router.add('PUT', 'mail/sharing/{collectionId}', (context) => {
    const collection = ownCollection(context);
    const shared = context.body.people.map(({ userId, address, canWrite }, index) => {
      const person = people.find((each) => each.userId === userId || each.address === address);
      if (!person) invalid(`people[${index}]`, 'Name somebody of the company by the address of their mailbox.');
      return { userId: person.userId, name: person.name, canWrite };
    });
    state.shares.set(collection.id, shared);
    collection.sharedWith = shared.length;
    return { people: shared };
  });
  router.add('DELETE', 'mail/sharing/{collectionId}', ({ params }) => {
    state.sharedCalendars = state.sharedCalendars.filter(({ id }) => id !== params.collectionId);
  });
  const isShared = (event) => state.sharedCalendars.some(({ id }) => id === event.calendarId);
  const seen = (event) => {
    if (!isShared(event)) return { isOwn: true, mayOpen: true, isPrivate: event.isPrivate };
    if (!event.isPrivate) return { isOwn: false, mayOpen: true, isPrivate: false, reminders: [] };
    return { isOwn: false, mayOpen: false, isPrivate: true, summary: null, location: null, reminders: [] };
  };
  const calendarOf = ({ params }) => state.calendars.find(({ id }) => id === params.calendarId) ?? missing('calendar');
  router.add('GET', 'mail/calendars', () => listing([...state.calendars, ...state.sharedCalendars]));
  router.add('POST', 'mail/calendars', ({ body }) => {
    const calendar = { id: newId(), ...body, isDefault: false };
    state.calendars.push(calendar);
    return { status: 201, body: calendar };
  });
  router.add('PATCH', 'mail/calendars/{calendarId}', (context) => Object.assign(calendarOf(context), context.body));
  router.add('DELETE', 'mail/calendars/{calendarId}', (context) => {
    const gone = calendarOf(context);
    state.calendars = state.calendars.filter((calendar) => calendar !== gone);
    state.events = state.events.filter(({ calendarId }) => calendarId !== gone.id);
  });
  router.add('POST', 'mail/calendars/{calendarId}/import', () => ({ imported: 1, skipped: 0 }), { isRaw: true });
  router.add('GET', 'mail/calendars/{calendarId}/export', () => ({ file: Buffer.from('BEGIN:VCALENDAR\r\nEND:VCALENDAR\r\n'), fileName: 'calendar.ics', type: 'text/calendar' }));

  const eventFor = ({ params }) => state.events.find(({ id }) => id === params.eventId) ?? missing('event');
  const organizer = () => ({ name: state.mailboxes[0].displayName, address: state.mailboxes[0].address });
  const nearest = (event, now = new Date().toISOString()) =>
    instancesOf(event, now, '9999')[0] ?? instancesOf(event, '0000', now).at(-1);
  const foundEvents = (q) => {
    const open = state.events.filter((event) => seen(event).mayOpen && matches([event.summary, event.location], q));
    return open.map((event) => ({ ...nearest(event), ...seen(event) }));
  };
  router.add('GET', 'mail/calendar-events', ({ query: { q, from, to } }) =>
    listing((q ? foundEvents(q) : state.events.flatMap((event) => instancesOf(event, from, to).map((entry) => ({ ...entry, ...seen(event) })))).sort((a, b) => a.startsAt.localeCompare(b.startsAt))),
  );
  router.add('GET', 'mail/calendar-events/{eventId}', (context) => {
    const event = eventFor(context);
    const { occurrence } = context.query;
    if (!occurrence) return { ...event, mayChange: !isShared(event) };
    const [day] = instancesOf(event, '1970', '9999').filter((instance) => instance.occurrence === occurrence);
    if (!day) invalid('occurrence', 'The event does not take place on this day.');
    const dated = (text, instant) => (event.isAllDay ? instant.slice(0, 10) : `${instant.slice(0, 10)}${text.slice(10)}`);
    const { startsAt, endsAt } = day;
    return { ...event, occurrence, startsAt, endsAt, start: dated(event.start, startsAt), end: dated(event.end, endsAt), recurrence: null, mayChange: true };
  });
  router.add('POST', 'mail/calendar-events', ({ body }) => ({ status: 201, body: state.addEvent(eventOf(body, organizer())) }));
  router.add('PUT', 'mail/calendar-events/{eventId}', (context) => {
    const event = eventFor(context);
    const { occurrence, scope } = context.query;
    const written = eventOf(context.body, organizer());
    if (scope !== 'one') return Object.assign(event, written);
    event.leftOut = [...(event.leftOut ?? []), occurrence];
    return state.addEvent({ ...written, recurrence: null, isRepeating: false });
  });
  router.add('DELETE', 'mail/calendar-events/{eventId}', (context) => {
    const event = eventFor(context);
    const { occurrence, scope } = context.query;
    if (scope === 'one') event.leftOut = [...(event.leftOut ?? []), occurrence];
    else state.events = state.events.filter((other) => other !== event);
  });
  router.add('GET', 'mail/free-busy', ({ query: { addresses = '', from, to } }) => {
    const own = organizer().address;
    const busy = state.events.flatMap((event) => instancesOf(event, from, to)).map(({ startsAt, endsAt }) => ({ startsAt, endsAt }));
    return listing(
      addresses.split(',').filter(Boolean).map((address) => ({
        address,
        isKnown: state.mailboxes.some((mailbox) => mailbox.address === address),
        busy: address === own ? busy : [],
      })),
    );
  });
}

const CODE = '123456';
const recoveryCodes = () => Array.from({ length: 10 }, () => newId().slice(-10).replace(/(.{5})/, '$1-'));

export function addAccountRoutes(router) {
  const checkPassword = (user, password) => password === user.password || invalid('password', 'The password is not correct.');
  router.add('GET', 'me/second-factors', ({ session: { user } }) => ({
    items: user.secondFactors,
    recoveryCodesLeft: user.secondFactors.length ? 10 : 0,
    hasPasskeys: true,
    needsPassword: true,
  }));
  router.add('POST', 'me/second-factors/authenticator-app/start', ({ session: { user } }) => ({
    secret: 'JBSWY3DPEHPK3PXP',
    address: `otpauth://totp/EggMail:${user.name}?secret=JBSWY3DPEHPK3PXP&issuer=EggMail`,
  }));
  router.add('POST', 'me/second-factors/authenticator-app', ({ session: { user }, body }) => {
    if (body.code !== CODE) invalid('code', 'The code is not correct.');
    checkPassword(user, body.password);
    const isFirst = !user.secondFactors.length;
    const factor = { id: newId(), kind: 'authenticator_app', name: body.name || 'Authenticator app', createdAt: new Date().toISOString(), lastUsedAt: null };
    user.secondFactors.push(factor);
    user.mustSetUpSecondFactor = false;
    return { status: 201, body: { factor, recoveryCodes: isFirst ? recoveryCodes() : null } };
  });
  router.add('DELETE', 'me/second-factors/{factorId}', ({ session: { user }, params, body }) => {
    checkPassword(user, body?.password);
    user.secondFactors = user.secondFactors.filter(({ id }) => id !== params.factorId);
  });
  router.add('POST', 'me/recovery-codes', ({ session: { user }, body }) => {
    checkPassword(user, body?.password);
    if (!user.secondFactors.length) refuseFor('no_second_factor');
    return { recoveryCodes: recoveryCodes() };
  });
  router.add('GET', 'me/sessions', ({ session: { user }, request }) => {
    const seen = { address: '192.0.2.10', signedInBy: 'password', createdAt: '2026-12-01T02:00:00Z', lastSeenAt: new Date().toISOString(), expiresAt: '2027-01-30T02:00:00Z' };
    const phone = 'Mozilla/5.0 (iPhone; CPU iPhone OS 19_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.0 Mobile/15E148 Safari/604.1';
    const others = user.hasEndedOthers ? [] : [{ ...seen, id: 'phone', isThisOne: false, program: phone }];
    return { items: [{ ...seen, id: 'this', isThisOne: true, program: request.headers['user-agent'] ?? null }, ...others] };
  });
  const endOthers = ({ session: { user } }) => {
    user.hasEndedOthers = true;
  };
  router.add('DELETE', 'me/sessions', endOthers);
  router.add('DELETE', 'me/sessions/{sessionId}', endOthers);
}
