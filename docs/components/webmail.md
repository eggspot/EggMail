# Webmail (`webmail/`)

A TypeScript single-page app, built with Vite, where people read and write the mail of their mailboxes. The server serves it under `/mail/`; it talks only to the HTTP API of [api.md](../api.md) on the same origin, with the session cookie of the sign-in. It is for people with a mailbox; tenants, domains and the server itself are managed in the [dashboard](dashboard.md).

## Direct dependencies (exact versions, `package-lock.json` committed)

| Package | Version | Kind | Why |
|---|---|---|---|
| `squire-rte` | 2.4.11 | runtime | the editor of the composer, loaded when the composer opens |
| `dompurify` | 3.5.1 | runtime | cleans the HTML of received messages and of pasted text |
| `vite`, `typescript`, `vitest`, `@testing-library/dom`, `jsdom`, `@playwright/test` | as in the dashboard | dev | build, types, tests |

The pages are drawn by our own [building blocks](browser-ui.md). There is no component kit, no icon package, no web font and no state library.

## Layout

```
webmail/
  index.html, vite.config.mjs     base path /mail/
  public/                         icons, manifest, frames/ (the two empty documents a message is shown in),
                                  notifications.js (the service worker that shows notifications, nothing else)
  src/
    main.tsx, app.tsx             entry; what to show for the session: sign-in, notices, mail, settings
    api/                          typed calls and wire types
    state/                        stores: session, mail, composing, outbox, organizing, labels, reminders,
                                  live updates, theme
    lib/                          rules without a user interface: addresses, quoting, sanitizing, shortcuts, search,
                                  repetitions, the days of the calendar
    i18n/                         en.ts, vi.ts (the same keys, checked by a test), dates and numbers
    components/, pages/
    styles/                       webmail.css, app.css
  mock/                           a mail server for development and tests, without dependencies
  tests/                          Vitest
  e2e/                            Playwright against the real server
web-shared/                       used by both web apps
  client.ts, problem.ts           the API client (CSRF, tenant header, problem+json)
  ui/                             the building blocks of the pages
  styles/tokens.css, icons.svg    the colors, sizes, both themes and the icons
  components/                     the icon and the menu
  scripts/                        lint, sizes, content security policy
  e2e/                            the server, DNS, recipient and webhook stand-ins of the browser tests
```

## Running it

```sh
cd webmail
npm ci --ignore-scripts

npm run dev:mock      # mock server on :8788 and Vite on http://localhost:5174/mail/
npm run start:mock    # build, then serve dist/ from the mock on http://127.0.0.1:8788/mail/ with the policies of the server
npm test              # Vitest
npm run lint          # types and the rules of web-shared/scripts/lint.mjs
npm run build && npm run check-csp && npm run size
npm run e2e           # build, then the browser tests against the real server
npm run pictures      # after a build: every page with the samples, on three screen sizes, light and dark
```

Built on 2026-12-24, `npm run size` shows 98.9 KiB (gzip) for the first load. The composer with its editor, the settings and the connecting pages follow three seconds later, or at once when they are opened.

The password of every account of the mock server is `eggmail-demo`:

| User | Shows |
|---|---|
| `lan` | three mailboxes, one of them shared, and messages of an AI waiting for approval (role `tenant`) |
| `mai` | one mailbox, as a `member` |
| `careful` | an account that must set up a second step first |
| `new` | an account without a mailbox |
| `first` | a password that must be changed first |
| `admin` | an administrator, who has no mail here |

## Addresses

| Path | Shows |
|---|---|
| `/mail/` | the mailbox to open first, or the choice of one |
| `/mail/{mailboxId}/{folder}[/{conversationId}]` | a folder: `inbox`, `sent`, …, a folder id, a label, `flagged` or `approvals` |
| `/mail/{mailboxId}/held` | mail the company held back, when it lets people see it |
| `/mail/contacts[?book={company, id}][&who=…]` | the contacts of the person, the people of the company or a shared address book, and one of them |
| `/mail/calendar?show={day, week, month}&date=…` | the calendars; `?q=…` finds events, `?invite=…` starts an event with somebody |
| `/mail/{mailboxId}/search?q=…` | search results |
| `/mail/settings/{general, security, signature, templates, labels, rules, away, senders, apps, import, ai, servers}` | settings; `servers` only where the server is a gateway |
| `/mail/choose` | the mailboxes of the account |
| `/mail/connect-ai?…`, `/mail/connect-server?code=…` | consent for an AI, and for a server without a public address |
| `/mail/?compose=mailto:…` | a new message, for a browser that opens `mailto:` links here |

## How a message is shown

Received HTML is the most dangerous thing the page touches, so several independent barriers stand between it and the session:

1. DOMPurify removes everything that is not on the list of `lib/sanitize.ts`: scripts, forms, frames, event handlers and addresses that are not web, mail, phone or attached images. Remote images and styles that load something are taken out until the reader asks for them, tracking pixels without a trace.
2. The result goes only into an iframe with `sandbox="allow-same-origin allow-popups allow-popups-to-escape-sandbox"`. `allow-scripts` is never there, so nothing in the message can run. `allow-same-origin` lets the page measure the height and attach link handling; without scripts the message can't use it.
3. The document in the iframe is `/mail/frames/message.html`, which the server sends with a policy of its own: `default-src 'none'`, styles inline, images only from `data:` and `blob:`. The second document, `message-with-images.html`, also allows images from the web and is used only after the reader asked for them, for the reader's own mail, or when the settings say "always" or trust the sender's domain, and then only if the message did not fail its DMARC check.
4. `scripts/lint.mjs` lets `MessageFrame.tsx` alone write raw HTML, and refuses any other right in a `sandbox`.

Plain text is written as text nodes; addresses in it become links. Raw messages and attachments are downloaded, never opened in the page.

## Behaviour worth knowing

- **Reading.** The last message and the unread ones of a conversation are open. Opening marks as read; "Mark as unread" stays until the conversation is opened again. After archiving or deleting, the next conversation opens on wide screens and the list on phones.
- **Undo.** Archive, delete and move show "Undo" for six seconds. Sending waits six seconds first, so a message can still be taken back; closing the tab in that time asks first.
- **Drafts** are saved while typing. Each save replaces the draft on the server and gives it a new id.
- **New mail** arrives through the event stream of the API; the page asks again by itself after a lost connection.
- **Later.** A message can be put off until a time, or be sent at a time. Both happen on the server, so nothing needs to stay open.
- **Labels, rules, blocked senders, automatic replies and templates** belong to the mailbox: everybody who may manage it sees and changes the same ones.
- **Three parts.** Mail, calendar and contacts share the switch at the top of the left column (the bar at the bottom of a phone). The column below it and the search above belong to the part that is open.
- **Calendar.** Times are shown in the time zone of the device. Changing an entry that repeats asks whether one day or all of them are meant. An invitation in a message has buttons to answer; the answer goes to the organizer as mail.
- **Sharing.** The owner shares a calendar or the contacts from their menus. Calendars of colleagues are listed below the own ones; a private event there reads "Busy" and cannot be opened.
- **Notifications** are off until the person turns them on in the settings, once per browser. The service worker keeps no pages and no mail.
- **AI.** Everything in plum was written by an AI or gives one access. A message that needs approval waits in "To approve", can be edited, and is sent only by a person. Someone whose role is `tenant` can also create an address for an AI.
- **Themes and languages.** Light and dark follow the system or the choice in the settings; English and Vietnamese follow the browser or the choice. `tests/styles.test.mjs` checks the contrast of both themes and that the token blocks are the same.
- **Browser storage** holds choices only (theme, language, the mailbox to open first, when images are shown and from which domains), never a token or a password.

## End-to-end tests

`webmail/e2e/` drives Chromium against the real server, on the stand-ins described in [dashboard.md](dashboard.md#end-to-end-tests). Every test runs on a desktop in light English and on a phone in dark Vietnamese; `pages` runs in the two other combinations too. CI also keeps the pictures of `npm run pictures` in both web apps for a week (artifact `pictures`), so that a change can be looked at. Every test fails on a console error, a page error or a policy violation it did not expect.

| Spec | Drives |
|---|---|
| `signing-in` | wrong and right password, "Keep me signed in", signing out, a session that ended elsewhere while writing, a temporary password, an administrator |
| `reading` | mail that arrives over SMTP and appears by itself, archiving and undoing, marking unread, flags, search, downloading an attachment, emptying Trash, a mailbox shared for reading only |
| `writing` | a new message with a file that reaches the recipient signed with DKIM, taking a send back, a reply with its quote, a draft after a reload, a refused recipient, a `mailto:` link |
| `message-html` | a hostile message: nothing runs, nothing is loaded, images only after asking; the height of the frame and wide tables |
| `company` | labels, putting off a message, a contact, an event in the calendar with a guest, a second step with an authenticator app |
| `pages` | the policies of the pages and frames; every page in both themes and languages, nothing wider than the screen; theme and language follow the device until chosen |
| `settings` | an app password used over IMAP, the signature, importing an mbox file, an AI's message that waits for approval and is sent |

Not covered: other browsers, a screen reader, importing from Gmail, Microsoft or another live server.
