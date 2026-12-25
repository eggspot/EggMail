# Dashboard (`dashboard/`)

A TypeScript single-page app, built with Vite, that talks to the HTTP API of [api.md](../api.md) on the same origin. It is an admin surface and is built to the supply-chain rules of [design.md §9.3](../design.md#93-dashboard-supply-chain). Nothing in `dashboard/` depends on the server's code: the server serves the static build, and a dependency-free mock API (`dashboard/mock`) stands in for the host during development and tests.

## Direct dependencies (6, exact versions pinned, `package-lock.json` committed)

| Package | Version | Kind | Why |
|---|---|---|---|
| `vite` | 8.3.8 | dev | build and dev server, JSX transform |
| `typescript` | 6.0.3 | dev | `tsc --noEmit` type check |
| `vitest` | 5.0.3 | dev | tests |
| `@testing-library/dom` | 10.4.2 | dev | finding elements in tests |
| `jsdom` | 30.1.1 | dev | DOM for tests |
| `@playwright/test` | 1.63.0 | dev | real-browser end-to-end tests (Chromium only; the browser is downloaded by `npx playwright install`, never by an install script) |

Nothing of others runs in the page: it is drawn by our own [building blocks](browser-ui.md). No UI kit, no chart library (the charts are small hand-written SVG components), no state library, no icon or font packages (system fonts, no external requests). `dashboard/.npmrc` sets `ignore-scripts=true` and `save-exact=true`. All versions were published at least 7 days before they were pinned (design §9.3, "minimum release age"; Playwright 1.64 was 6 days old, so 1.63.0 is used). TypeScript 7 was released shortly before this work and is deliberately not used yet.

## Layout

```
dashboard/
  index.html, vite.config.mjs, tsconfig.json, package.json, package-lock.json, .npmrc
  src/
    main.tsx, app.tsx            entry, providers, lazy routes, offline / login gating
    api/                         client.ts (fetch, CSRF, tenant header, problem+json), endpoints.ts (typed calls),
                                 types.ts (wire types), errorMessages.ts (code -> friendly text)
    state/                       app.tsx (session, capabilities, tenants), theme.ts
    lib/                         hooks.ts (loadedPages, cooldown, poll, pageTitle), format.ts, quota.ts,
                                 mailboxes.ts, signInProblems.ts, switchFlow.ts, ...
    components/                  ui.tsx (tables, row menus, dialogs, one-time secrets, fields), settings.tsx (sections and
                                 rows of settings), FilterBar, overview.tsx, navigation.ts, Layout, ServerWarnings,
                                 HistoryGate, ErrorBoundary, charts/, switch/, ...
    pages/                       one lazy chunk per route (admin/ for the admin pages)
    styles/app.css               one stylesheet; colors, sizes and themes come from ../web-shared/styles/tokens.css
  mock/                          dependency-free mock API (see below)
  scripts/                       lint.mjs (check-csp.mjs and size.mjs are in ../web-shared/scripts)
  tests/                         Vitest unit, component and mock-contract tests
  e2e/                           Playwright end-to-end tests against the real server (see "End-to-end tests")
  playwright.config.mjs          Chromium only, one worker
```

## Running it

```sh
cd dashboard
npm ci --ignore-scripts

npm run dev:mock      # mock API on :8787 + Vite dev server on http://localhost:5173 (proxies /api)
npm run start:mock    # build, then serve dist/ from the mock on http://127.0.0.1:8787 with the strict CSP

npm run build         # production build into dashboard/dist
npm run test          # Vitest
npm run typecheck     # tsc --noEmit
npm run lint          # tsc --noEmit + scripts/lint.mjs (security and CSP rules)
npm run check-csp     # fails if dist/ has inline script/style, style= attributes, eval, external URLs
npm run size          # raw and gzip sizes of dist/
npm run e2e           # build, then the Playwright end-to-end tests against the real server (needs Rust, see below)
```

Sign in to the mock as `admin` / `eggmail` (role `admin`, acts on a tenant chosen in the header), `tenant` / `eggmail` (role `tenant`, tenant "Acme Corp") or `mai` / `eggmail` (role `member`: somebody who only has mail). After a second step is set up on the account page, the code is `123456`.

### Mock server switches

`node mock/server.mjs` (or `npm run start:mock`, or `npm run dev:mock` which passes the environment through):

| Variable | Values | Effect |
|---|---|---|
| `MOCK_HISTORY` | `full` (default), `statsonly` | `capabilities.history.mode`; in `statsonly` every per-message endpoint answers `410 history_not_recorded` |
| `MOCK_BACKEND` | `sqlite` (default), `postgres` | `capabilities.backend` (informational only in the UI) |
| `MOCK_WARNINGS` | comma list, default `sqlite_sync_off` on sqlite | `capabilities.warnings` (others: `certificate_expiring`, `self_signed_certificate`, `acme_pending`, `acme_failing`) |
| `MOCK_NOT_READY` | `1` | every API call answers `503 not_ready` |
| `MOCK_LATENCY_MS` | number | artificial latency |
| `MOCK_SIGN_IN_SERVICE` | a name such as `Acme Accounts` | `capabilities.externalSignIn`: the sign-in button and the account links on the Users page. The mock service refuses everybody with `not_linked` |
| `MOCK_GATEWAY` | `0` | `capabilities.linkedServers` is `false`, which hides the linked servers |
| `MOCK_ORCHESTRATED` | `1` | the storage switch reports an orchestrator-managed deployment (cutover patch) |
| `PORT`, `HOST`, `MOCK_DIST`, `VITE_URL` | | listen address, dist folder, proxy non-API requests to a Vite server |

The same switches can be flipped live with `POST /__mock/config` (`{ "history": "statsonly", "warnings": [], "notReady": true }`) and the fixtures reset with `POST /__mock/reset`. The mock implements the endpoints of [api.md](../api.md) with realistic in-memory fixtures and the error cases (`401`, `403` for a missing CSRF token or the wrong role, `404`, `409`, `410` with both codes, `429` with `Retry-After`, `400 validation_failed` with `errors[]`, `503 not_ready`). It is test tooling, not a reference implementation: where the contract is open the shapes in "API contract gaps" below are what it returns.

## How the host serves it

The host serves the contents of `dashboard/dist` as static files under `/` and answers any `GET` that is not an API or operational path and has no file extension with `index.html` (SPA fallback). Paths the host must keep for itself: `/api/`, `/healthz`, `/readyz`, `/metrics`. Assets are content-hashed under `/assets/` and can be cached for a year (`immutable`); `index.html` must be served `no-cache`. All asset URLs are absolute from `/` (Vite `base`).

The build is compatible with this strict CSP (`npm run check-csp` enforces the build side). The mock sends the first policy below; the real host sends the second (it also allows `data:` and `blob:` images and sets no `frame-src`, so frames fall back to `default-src 'self'`):

```
mock: default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self'; font-src 'self'; connect-src 'self'; frame-src 'self'; object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'
host: default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self' data: blob:; connect-src 'self'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'; object-src 'none'
```

plus `X-Content-Type-Options: nosniff`, `Referrer-Policy: no-referrer`, `X-Frame-Options: DENY` and `Cross-Origin-Opener-Policy: same-origin`. The host answers `/assets/*` with `Cache-Control: public, max-age=31536000, immutable` and everything else it serves (the shell `index.html`, the SPA fallback, the favicon) with `no-cache` (the assets used to have no cache header; found by the end-to-end tests). A missing path under `/api/` is an API `404 problem+json`, never the HTML shell.

Docker Node stage (design §9.3):

```sh
cd dashboard && npm ci --ignore-scripts && npm run build   # copy only dashboard/dist into the final image
```

Run `npm audit signatures` and an OSV scan in CI next to it (design §9.3).

The webmail ([webmail.md](webmail.md)) is served from `wwwroot/mail` under `/mail` by the same code, with the same policy. Only its two empty message frames under `/mail/frames/` have a policy of their own.

## Security properties

- The session is an HttpOnly, SameSite=Strict cookie that script cannot read. The CSRF token from `GET /api/v1/me` lives in a module variable (never in web storage) and is sent as `X-CSRF-Token` on every `POST`, `PUT`, `PATCH` and `DELETE`. A `401` from any call returns the user to the sign-in form. Failed sign-ins surface `429` and `Retry-After`.
- One-time secrets (API key, SMTP password, webhook signing secret) are held only in the state of the creating component, shown with a copy button and a warning, and dropped when the user confirms they saved them.
- Stored message HTML is rendered only in `<iframe sandbox="" srcdoc=...>` (no sandbox flags at all: no scripts, no forms, no popups, unique origin) whose document starts with a CSP `<meta>` (`default-src 'none'; img-src data:`). The frame has no styling of its own: a `srcdoc` document also inherits the host page's `style-src 'self'`, so inline styles are blocked whatever the meta says (a `<style>` block of the dashboard's own was a CSP violation until the end-to-end tests found it). The plain-text view is the default. HTML is never inserted into the app DOM. `scripts/lint.mjs` rejects `innerHTML`, `dangerouslySetInnerHTML`, `eval`, inline styles, `fetch` outside `web-shared/client.ts`, external URLs and any `<iframe>` without `sandbox` or with `allow-*` flags.
- No runtime network access except same-origin `/api/v1/*` (and `/readyz`); no CDN, font or analytics requests; no inline script or style, so the CSP above holds.
- Web storage holds only non-secret conveniences: theme choice (`localStorage`) and the acting tenant of an admin (`sessionStorage`).

## Behavior that must not depend on the backend

Features are identical regardless of storage backend (decision E). The UI adapts only to `capabilities.history.mode`: with `statsonly` the Messages and message-detail pages show an explanatory empty state without calling the API, and a `410 history_not_recorded` or `410 body_expired` from the server is handled with the same explanations (capabilities can be stale). `capabilities.backend` is shown informationally in the header and used by the storage switch wizard only to name the opposite direction. `capabilities.warnings` render as a persistent banner on every page including the sign-in page; `sqlite_sync_off` is a loud alert that can be collapsed for the session but never dismissed permanently.

## The look

Decision 173. The rules a new page follows:

- **Navigation.** Pages are in the groups of `components/navigation.ts`. The operator switches between the company they act for and the server (`/admin/*`).
- **A list** is a `Card` with a toolbar (`SearchField`, `FilterChip`) or a `FilterBar`, and a `Table`. One action of a row is an `IconButton`, more are a `RowMenu`. A value that is normal is plain text or a small state; a chip is only for what stands out.
- **Adding** happens in a `Dialog` that the one main button of the page opens, never in a form under the list.
- **Settings** are a `SettingsForm` with rows. It counts what is not saved yet, can discard it, and sends only what changed (`lib/draft.ts`).
- **Phones.** `Table` gives each cell its role, and the stylesheet turns a row into a block: the first cell on top, the menu beside it, the others as labelled lines; `cell-minor` hides a value that is normal.
- **Colors** come from the tokens only. A text a person reads says what happened in plain words, not a code.

## Accessibility and theming

Semantic landmarks and headings, a skip link, focus moved to the page content after navigation, labelled form controls with `aria-describedby` and `aria-invalid`, modal dialogs with a focus trap and focus restore, tab widgets with arrow-key support, status chips that always carry their meaning in text, charts with an accessible name and a data table. Light and dark themes are CSS custom properties (`prefers-color-scheme`, plus a manual System / Light / Dark toggle through `data-theme`); `tests/contrast.test.mjs` computes WCAG contrast for every text pair in all three token blocks. Layouts work down to phone width (navigation collapses behind a Menu button, tables scroll inside `.table-wrap`).

## Bundle size

Pages are loaded when they are opened, so the first load holds the frame and the overview only. `npm run size` prints the sizes. Built on 2026-12-24: 22.1 KiB (gzip) for the first load, 106 KiB for the scripts of all pages together; the largest page, the storage switch, is 6.6 KiB.

## Pages and features

The dashboard has these parts: overview and statistics, message search with timeline and resend, domains with DNS records, webhooks, suppressions, keys and SMTP credentials, settings, tenants, certificates, the warnings about the server, the sandboxed message view, the advisory pressure indicators and the guided storage switch. [api.md](../api.md) is the full list of what the server offers. Every endpoint of api.md that a person would use has a page; the audit (2026-10) found these API features without one, or shown wrongly, and fixed them:

| Where | Change |
|---|---|
| Domain (onboarding) | the page is a checklist for getting a domain ready. A **Setup** card shows **Ready to send** or **Not ready to send** (`readyToSend` of the API), how many required and recommended records are published (advice the customer cannot publish, the reverse DNS and the operator's bounce MX, is shown but not counted), and the one prominent **Check DNS** button (`POST /domains/{id}/verify`, a 30 s cooldown shown on the button). The records table lists the records of the domain (DKIM and its second key, return-path, SPF, DMARC, TLS-RPT, MTA-STS and its host, bounce MX, reverse DNS and, while inbound mail is enabled for the domain, the inbound MX) with the type, host, value, TTL, a Required or Recommended label, a one-sentence note, a status chip (OK, Missing, Invalid, Mismatch, Pending) and, for a broken record, what was found next to what is expected; every host and value has its own copy button. A **Zone file** card shows the same records as zone-file text (`GET /domains/{id}/records`) with one button that copies all of it, and, when `Domains:MtaStsMode` serves a policy, an **MTA-STS policy file** card with the URL, the file and the name that must point at the server. The text is loaded again after every check or key rotation; if the call fails the table is still there |
| Inbound mail | `pages/InboundMessages.tsx` (nav "Inbound mail", `/inbound`): the stored-mail usage (`GET /inbound/usage`), a search (domain, recipient, sender, subject, action, action state, DMARC result, flagged, time range) over the received messages with their SPF/DKIM/DMARC chips and action state, and **Delete matching messages** (`DELETE /inbound/messages?<filters>`) which exists only while a filter is applied and asks for the word *delete*. `pages/InboundMessageDetail.tsx` (`/inbound/messages/:id`): envelope and connection, the checks, the action (what was set at arrival and what the route does now, attempts, the code in `lastError` explained in words, the note, a link to the forwarded outbound message, **Retry the action**), and the content in tabs: text (a `<pre>`), HTML (`MessageHtmlFrame`: empty `sandbox`, `srcdoc` with its own CSP, remote content blocked), headers (a table of text) and attachments. **Nothing received is ever rendered as markup or opened**: every field is a text node, and the raw message and the attachments are fetched with the tenant header (`download()` in `api/client.ts`) and handed to the browser as a Blob with the `download` attribute and a cleaned file name (`lib/download.ts`). `pages/DomainInbound.tsx` (`/domains/:id/inbound`, linked from the domain page): the settings (receive on/off, DMARC action with an explanation of each, limits and retention with the value that applies shown as the placeholder, a warning for "keep forever"; only the members that changed are sent, so a ceiling the operator lowered later never blocks another change), the MX to publish with its check status, A/AAAA, port 25 and MTA-STS guidance, the **routes** (add, edit, enable/disable, delete; the first enabled route in order wins; validation mirrors the server's, which is shown next to the field when it disagrees; warnings such as `spf_not_ok` are shown) and **Try an address** (`GET .../routes/match`). The pages and the nav entry follow `capabilities.inbound.enabled`; with the master switch off the list page explains it and the domain page can still be prepared. Rules of the forms are in `lib/inbound.ts` (unit tested). |
| Domain | the DKIM keys of the domain (signing, waiting for DNS, retired) and cancelling a pending key rotation (`DELETE /domains/{id}/dkim/rotate`); the key card describes the key that signs, not the pending one |
| Webhooks | finishing a secret rotation (`DELETE /webhooks/{id}/previous-secret`, shown while `secretRotationPending`); the `webhook.endpoint.disabled` and `message.cancelled` event types; the attempt log refreshes for 20 s after a test event or a replay (deliveries are asynchronous); replaying a delivery that waits for its retry explains why the server refuses |
| Mailboxes | `/mailboxes` lists the mailboxes of the tenant (filters by domain and status; deleted ones only when asked) and creates one, with a person who may use it. `/mailboxes/:id` changes the people and what each may do, the other addresses, the display name, the storage limit in GiB and the messages it may send a day, and suspends, deletes and restores it. A tenant user can add only themself, because only administrators can list people, and the page says so. The dashboard never shows the mail: a member gets a link to it in the webmail |
| People, groups | `/people` creates and changes the people of the company (name, address, rights of an administrator, second step, sign-in), and resets passwords. Several people are added from a pasted list or a CSV file, one request for each: who is refused stays in the list with the reason, and the first passwords are shown once as a table and a file (`lib/peopleList.ts`). `/groups` has addresses that write to several people, who may write to them and what waits for a moderator |
| Mail rules, protection, quarantine | `/mail-rules`: rules for incoming and outgoing mail, footers and warnings. `/protection`: dangerous files, blocked senders, the virus scanner. `/quarantine`: what was held and why, to release or delete |
| Sign-in | `/sign-in`: second step for everybody, the sign-in service of the company, SCIM, the length of passwords |
| Overview | what waits for the reader (held mail, domains that need a look, people without a second step), storage, the mail of the last day and the latest changes; only the parts the rights of the reader allow. The operator also sees the warnings about the server and its health |
| Audit log, compliance | `/audit`: who changed what, and signed in from where, in sentences (`lib/auditSentences.ts`; a new kind of change needs a name there). `/compliance`: how long mail stays, legal holds, search across mailboxes and export |
| DMARC reports | `/domains/:id/dmarc`: who sends in the name of the domain, by address, with what passed |
| Own account | `/account`: password, second step and passkeys, where the person is signed in |
| Audit log of the operator, sending addresses | `/admin/audit` and `/admin/sending-addresses`: changes outside of companies, and which address a company sends from |
| Storage use | `/usage`: the totals of the tenant, how much of its limit is taken, one bar for each of the last 30 days, and the figures by domain and by mailbox. `/admin/usage` ("Storage by tenant") has the same totals for every tenant |
| Tenants | the storage limit of a tenant, when it is created and later |
| Users | the role "Mail user" (`member`), and, where the server has a sign-in service, the account of that service each user is linked to |
| Admin keys | `/admin/api-keys`: keys for a platform that sets up tenants, with a note about the networks they are accepted from. The card is the one of the API keys (`components/KeysCard.tsx`) |
| Linked servers | `/admin/linked-servers`, only on a server that is a gateway: the servers, their addresses, when each was last connected, the mail that waits, and removing one |
| Certificates | the ACME renewal state (`GET /admin/certificates/acme`: status, last and next attempt, failures, last error) |
| Server status | the maintenance report (`GET /admin/maintenance`) |
| Settings | "takes effect the next time the server starts" for stored values that `requiresRestart` |
| Message | **Cancel delivery** (`POST /messages/{id}/cancel`, decision 86): the button is shown only while the status is `queued` or `deferred` and at least one recipient has no final event on the timeline (it is disabled, with an explanation, when the events could not be loaded). A confirmation dialog lists the waiting recipients as checkboxes (one recipient: named) and sends exactly the selected ones; the confirm button is disabled while none is selected and the other button is labelled "Keep sending" (a plain "Cancel" would be ambiguous next to "Cancel delivery"). The result says which recipients were cancelled, which were left alone because a delivery attempt is running (`inFlight`) or a backend switch holds them (`transferHeld`), and says so when nothing was left to cancel (a repeated request); a `409` explains itself inside the dialog, and the page reloads the message and its timeline afterwards. Other changes to this page: content that was never recorded (`Content:Mode=None`: `not_recorded`, `410 content_not_recorded`), truncated stored content, the real recipient count (the list carries only the first five addresses) |
| Header | the tenant picker follows tenants created, renamed or suspended on the Tenants page (it was loaded once at sign-in); the first tenant of a fresh install becomes the acting tenant |
| Statistics | daily ranges (longer than 30 days): the server rolls hourly rows up into daily rows only for finished days, so the page adds today and yesterday from the hourly rows (a new install showed "no traffic" for 30 and 400 days) |
| Webhook attempts, recent events | the "Event" and "Sending domain" columns appear only when the server fills them (it does not: api.md) |
| Sign-in | a wrong password says so (it said the session had expired); the user of a suspended tenant is told why; a button for the sign-in service of the server, which returns to the page that was asked for, and one sentence for each reason a sign-in there can fail (`lib/signInProblems.ts`); somebody who only has mail gets a page with a link to it instead of the dashboard |
| Relay routes, TLS policies | the administrator pages `pages/admin/RelayRoutes.tsx` and `TlsPolicies.tsx` (nav entries "Relay routes" and "TLS policies", admin only) for `GET/POST/PATCH/DELETE /admin/relay-routes` and `/admin/tls-policies`: a table with the state, the server's `warnings` under each row, an add form, an edit dialog and a confirmation before delete. The relay password is write-only: the field is empty after saving, an edit shows `unchanged` as its placeholder and sends `password` only when something is typed, "Remove the stored user name and password" sends `removeCredentials`, and the table only says "(password set)". Domains are one per line and a server error on one line is shown as "Entry N: ...". A second list limits a route to the mail of some sending domains, and the table then says "Only mail of ...". The form says before the request what the server would refuse: an emptied user name (which would keep the login), TLS mode `none` with a login, and a changed host, port or TLS mode without the password typed again. Level `none` for `*` shows a red notice and a checkbox that must be ticked (it sends `acknowledgeInsecure`); the pages state that `*.suffix` does not cover the bare domain and that policies, MTA-STS and DANE do not apply to the relay hop. The enable/disable button only shows busy on its own row. The TLS page lists how a level combines with MTA-STS and DANE; level `none` and a strict `*` policy are flagged before saving |
| Storage switch | the `verifying` state (the page was blank), the activation result (cutover patch or bootstrap note) on the finalize step, where the server produces it, whether the deployment supplies the storage pointer before activation, the reason when finalize is refused |

The storage switch wizard is built (`pages/admin/StorageSwitch.tsx`, `components/switch/`): direction, drain or quiesce and what to include, preflight, typed confirmation and export passphrase, progress, verification report, confirm, activate, finalize, and rollback until activation. **There is no bundle download**: the bundle is a directory on the server volume (`Switch:BundleDirectory`) written and read by the server only ([switch.md](switch.md)), and design §4.6 has none. The API only switches between backends (`to` must differ from the running backend), so the wizard offers the opposite one; moving SQLite files to another volume is a copy of the stopped server's data directory.

**Users and Account.** `pages/admin/Users.tsx` (administrators only, nav "Users", `/admin/users`) lists the dashboard users (role, tenant, enabled or disabled, created) and offers create (user name, role, tenant for everybody but administrators, an optional password: left empty the server generates one, shown once in the one-time-secret box), role and tenant change, reset password (optional password, a generated one is shown once), enable and disable (confirmation) and delete (confirmation). Errors from the server stay on the page: a taken name under the field, and the last-administrator refusal ("This is the only enabled administrator...") inside the open dialog. Your own row has no reset button (the server refuses it too), and disabling, deleting or demoting your own account shows a warning in the dialog first. A user of a suspended tenant keeps that tenant selectable (marked suspended) in the role dialog. Generated passwords stack in the one-time-secret boxes until each is confirmed, so a second create or reset cannot replace one that was never copied. The password policy (10 to 1,024 characters) is one module (`lib/passwords.ts`) shared by the create form, the reset dialog and the Account page. `pages/Account.tsx` (every signed-in user, nav "Account", `/account`) shows who you are and has the change-password form (current, new, new again; short, equal-to-current and mismatching passwords are caught on the page, a wrong current password is shown under its field by the server's answer, and a lockout shows the `429` message with the wait). After a change the other sessions of the user are signed out and this one continues. Contract: `GET/POST /admin/users`, `PATCH/DELETE /admin/users/{id}`, `POST /admin/users/{id}/reset-password`, `POST /me/password` ([api.md](../api.md#dashboard-users-role-admin-addition)); the mock server (`mock/routes/users.mjs`) implements the same rules, including session invalidation and last-admin protection.

Deliberately not in the dashboard: changing the storage pointer by hand (deployment configuration), Bearer API keys as a sign-in (cookie sessions only).

## End-to-end tests

`dashboard/e2e/` drives Chromium (`@playwright/test` 1.63.0, chromium only, one worker) against the **real server**. What surrounds the browser is in `web-shared/e2e/` and serves the webmail's tests too. `serverApp.mjs` builds the server (`cargo build --release -p eggmail-server`) and puts it into a temporary folder with the built pages beside it, as the Docker image has them (`dashboard/dist` in `wwwroot`, `webmail/dist` in `wwwroot/mail`). `stack.mjs` creates the administrator with `mta admin create` and starts `mta serve` on a temporary SQLite data directory with loopback ports. Three stand-ins take the place of the internet, and the server is pointed at them by configuration (`Dns:Servers`, `Delivery:RemotePort`, `Delivery:AllowPrivateMxAddresses`, `Webhooks:AllowHttp`): a DNS server (a domain's records are published exactly as the dashboard shows them, wrongly, or not at all; the recipients' MX points at the sink), an SMTP sink for the recipients' mail server (a recipient named `reject...` is refused with 550) and a webhook receiver. Nothing is mocked in the server or the browser.

```sh
cd dashboard
npm ci --ignore-scripts
npx playwright install chromium          # once; add --with-deps on a fresh Linux machine
npm run e2e                              # npm run build, then npx playwright test
npx playwright test webhooks             # one spec file
```

Needs Rust, Node 22.12 or later, `openssl` (the certificate upload test makes a certificate) and, for the storage switch specs, PostgreSQL. `EGGMAIL_E2E_BINARY` names a server that is already built, so nothing is compiled. PostgreSQL is found in this order:

1. `EGGMAIL_TEST_POSTGRES`, a connection string to a server whose role may create databases; needs `psql`. Only databases named `eggmail_e2e_*`, which the tests create, are dropped.
2. The binaries in `EGGMAIL_TEST_PG_BIN`, a usual installation folder or `PATH` (`initdb`, `postgres`, `psql`), for a throwaway cluster.
3. None: the switch specs are skipped with the reason. In CI a missing PostgreSQL fails the job.

| Spec | Drives |
|---|---|
| `auth` | wrong and right sign-in, cookie flags, CSRF (missing, wrong, valid token), sign-out ends the session on the server, an ended session returns to the form, API keys never reach `/admin` |
| `tenants-domains` | create, rename, suspend and activate a tenant (its keys stop at once), a storage limit that the usage pages show, add a domain, the DNS records view and copy buttons, the verification states (nothing published: missing; a malformed value: invalid; another key: mismatch, each with found and expected; correct: verified, the recommended records only advice), the ready-to-send state and the required and recommended counts, the zone file on the page, its copy button and the 30 s check limit, DKIM rotation and cancelling it, deleting a domain |
| `domain-onboarding` | a domain with every record published is all OK and ready to send; a mismatching SPF and DKIM key and a malformed DMARC record show with found next to expected; the zone file on the page equals `GET /domains/{id}/records` and `?format=zone`, the long DKIM key is split into quoted strings of at most 255 characters, per-record copy buttons; a second server started with `Domains:Bootstrap` and `Domains:MtaStsMode=Testing`: the `Default` tenant and the listed domains exist and are pending, their records were logged once, the MTA-STS policy is served for `Host: mta-sts.<domain>` (404 for unregistered domains and other paths, other hosts reach the dashboard) and the id of the TXT record is the hash of the served file, the dashboard shows the policy card, Check DNS with everything published is ready to send, a restart registers and prints nothing twice |
| `send-and-messages` | create an API key in the dashboard and use its one-time secret, revoke it, SMTP credentials, send through the API, the message becomes delivered (the sink receives a DKIM-signed copy), detail with events and sandboxed HTML, resend, a refused recipient ends as bounced with the reply in the events, search filters, many recipients, the send page with an attachment, an unverified domain is refused |
| `settings-suppressions` | tenant and global settings (validation, locked values, persistence), suppressions (add, filter, remove, paging, a suppressed recipient is not delivered) |
| `mailboxes` | an administrator creates a mailbox for a mail user, who signs in and reaches it in the webmail; people, other addresses and limits change and the API has them; an address in use and one of a deleted mailbox are refused with the reason; suspend, delete, find and restore; a tenant user takes a mailbox and cannot go over the default limit; an admin key made on the page sets up a tenant and stops when it is revoked |
| `people` | a person is added with a mailbox and signs in with the password shown once; several people are added from a file; the audit log has it |
| `webhooks` | the SSRF guard until an administrator allows loopback, create and test with a signature verified in the test, a failing receiver and replay, edit, disable and delete, secret rotation with both signatures until the previous one is removed, a delivered message produces a signed event |
| `cancel` | a deferred message (the sink answers `451` for recipients named `defer...`) is cancelled from its detail page after a confirmation: the button, the dialog, dismissing it, the result, the `cancelled` event and status, the button gone, repeating the cancel through the API is `200` with nothing cancelled and naming a recipient that never waited is `409`, the list filter `cancelled`, the sink never saw the message, the endpoint subscribed to `message.cancelled` receives a signed event; cancelling one of two recipients leaves the other waiting and cancellable; a key without the `send` scope gets `403` and a key of another tenant `404` |
| `overview-admin` | counters, recent events and the per-domain table after real traffic, server status and maintenance, certificate upload (PEM, wrong key, duplicate, ACME not configured), navigation |
| `storage-switch` | the wizard from SQLite to PostgreSQL: refusals, typed phrase, verification report, source fenced while pending, rollback, and a full switch through the bootstrap file with a restart on PostgreSQL, the data that came along, and finalize; a deployment that pins the storage pointer gets a cutover patch without secrets |
| `users` | an administrator creates a user in the dashboard (generated password shown once, validation, taken name) and the user signs in with it and sees no administration; disabling ends the session at once and blocks sign-in until enabled; reset password; role change signs the user out and moves between tenant user and administrator; the last enabled administrator cannot be disabled or deleted (the message is on the page) while another one can; tenant users and API keys are refused by the API and cookie mutations need the CSRF token; the Account page changes a password (field errors, other session ended, old password dead). The lockout of `POST /me/password` is not driven here: it counts per client address, and failing ten times from loopback would lock every other spec out (the server's tests cover it) |
| `tenant-user` | a tenant account (made through `/admin/users`) sees no administration, cannot change the webhook allowlist, cannot see or touch another tenant, is told when its tenant is suspended |
| `routing` | relay routes (one limited to a sending domain; add with a password that never comes back, edit keeping the password, disable, remove the credentials, delete after confirmation, the server's refusals next to the fields, tenant keys and anonymous callers refused) and TLS policies against the real server: a policy for a destination whose mail server offers no STARTTLS defers the next message and nothing is sent in plaintext, and changing the level back delivers the next message at once; level `none` and a strict catch-all are flagged |
| `csp-pages` | headers of the shell, assets and API, every page of the administrator, the message frame with a hostile message, the sign-in page |
| `zero-config` | the real host started with **nothing configured** (`web-shared/e2e/zeroConfigStack.mjs`; the only additions are a temp data directory that does not exist yet, free loopback ports and the lab settings that point delivery at the fake DNS and sink): `/healthz`, `/readyz` and `mta --healthcheck` succeed; the data directory and databases were created; STARTTLS (587-style, 2525-style) and implicit TLS (465-style) present the self-signed certificate (`web-shared/e2e/smtpClient.mjs`, a small client without packages); the dashboard answers over HTTPS with the persistent `self_signed_certificate` banner; the one-time password from the log (exactly once, between the marker lines) signs in through the form and a wrong one does not; a message submitted with AUTH over STARTTLS, one over implicit TLS and one through the API with a key are delivered to the sink, DKIM-signed; a restart prints no password again and keeps the data. Also: the `EGGMAIL_HOSTNAME`/`EGGMAIL_ADMIN_*`/`EGGMAIL_RELAY` aliases take effect (greeting, certificate name, chosen password, the `configuration-relay` route), `EGGMAIL_DATABASE` alone selects PostgreSQL (needs the PostgreSQL of the storage switch specs), and two variable combinations that cannot work stop the start with the message that names the variable. `deploy/smoke/image.sh` makes the same checks against the pushed Docker image |

Every test also fails on any console error, page error or `securitypolicyviolation` event (an automatic fixture; "Failed to load resource" lines for the 4xx answers a test provokes are not counted, and a test can list messages it expects, for example the browser reporting a blocked remote image). Tests create their own uniquely named data on one shared server, except the storage switch and tenant account specs, which start servers of their own (a switch fences the server it runs on). Not covered: other browsers, a screen reader, Docker, a PostgreSQL source, the domain states `temporary_failure` and `failed` (they need days of simulated time; component tests and the server's own tests cover them).

Things a new test needs to know: the check of a domain is allowed once in 30 seconds; all tests of a worker share one webhook receiver, so look deliveries up by the unique URL of the test; `support/inboundSeed.mjs` writes received messages straight into `queue.db`, with the columns the receive path fills.

What the first run, against the earlier .NET server, found and fixed: `mta admin create --role admin` lost its role (the command parser removed every argument equal to the command name); the bootstrap file was looked for in `/data` when the data directory was given on the command line (a switch then ended in a 500); the cutover patch was never shown; the state `verifying` produced a blank page; assets had no cache header; the message frame violated the CSP with its own `<style>`; the tenant picker was never refreshed; the daily statistics lacked the days not yet rolled up; and two table columns the server never fills.

## Rules worth knowing before changing the code

- **Message HTML.** `MessageHtmlFrame` drops every `<meta>`, `<base>` and `<link>` in one pass over the text, however the tag is written; a tag that never ends loses its meaning by turning its `<` into text. A regular expression that looked for the end of every tag froze the tab for seconds on mail full of unfinished tags. The sandbox and the policies do not depend on this step.
- **Sizes in the inbound settings** are shown in MiB with six decimals, and only values whose text changed are sent, so an untouched value is never written back rounded.
- **A storage switch** never moves by itself: every step is a click, the state of the server decides which step is shown, and a state this dashboard does not know counts as work in progress. The PostgreSQL pool figures (decision 109) carry no link to the switch, because moving to SQLite is never the remedy for a busy pool.
- **Statistics.** Hourly rows are kept for 30 days, and daily rows exist only for days that are over; the page adds the missing days from the hourly rows.
- **Webhook attempts** appear a moment after a test event or a replay, so the page looks again every 2 seconds for 20 seconds.
- **Temporary password.** Every call except `/me`, the password change and signing out is refused, so nothing else is loaded until it was changed.
- **Scope of the router.** `/mail` belongs to the webmail and `/api` to the server, so links to them load a new page (`PAGES_OF_THE_DASHBOARD` in `app.tsx`).
- **Storage limits** are typed in GiB, with a dot or a comma. An empty field means the default of the server for a mailbox and no limit for a tenant.
- **Mock server.** `POST /__mock/config` changes `history`, `backend`, `warnings`, `notReady`, `signInService` and `gateway` while it runs, and `POST /__mock/reset` starts over. Modules in `mock/routes/` are loaded by themselves; each exports `register(router, state)`.

## API contract gaps and additions

[api.md](../api.md) left several shapes open. The dashboard and the mock assume the following. **The API implementation ([api.md](../api.md), [components/api.md](api.md)) adopted all of them and documents them in api.md**; the differences are: a storage switch step in the wrong state answers `409 conflict` (the mock used `409 validation_failed`; the dashboard does not depend on the code), and there are extra response members and error codes (`conflict`, `tenant_disabled`, `content_not_recorded`, `unsupported_media_type`) that the dashboard shows by their `detail` because it has no friendly text for them. `src/eggmail-server/tests/suite/api_contract.rs` checks the real API against `dashboard/src/api/types.ts`. The end-to-end tests run the dashboard against the real API in a browser; where they found the assumptions below wrong, this list says so.

1. **CSRF token:** read from the `csrfToken` member of `GET /me` (the `X-CSRF-Token` response header is not read). The mock sends both.
2. **Sign-out:** `DELETE /api/v1/session` (not in the contract).
3. **Tenant settings:** `GET /api/v1/settings` returns `{ items: [{ key, value, type, options?, description?, locked? }] }`; `PUT /api/v1/settings` takes `{ values: { key: value } }` and returns the same shape. The contract has no tenant settings endpoint.
4. **Global settings** (`/admin/settings`): the same `{ items }` / `{ values }` shapes, with `locked: true` for values set by deployment configuration.
5. **Admin acting on a tenant:** tenant-scoped endpoints need `X-Tenant-Id` for admins. The mock answers `400 validation_failed` without it. The dashboard loads `GET /admin/tenants` after an admin signs in and sends the header.
6. **Validation status code:** `validation_failed` is assumed to be `400` with `errors: [{ field, message }]`; field names are the request member names (`url`, `name`, ...). The client does not depend on the numeric status.
7. **Lists** may be a bare array or `{ items, next_cursor }`; the client accepts both. Messages and suppressions are cursor-paged (`next_cursor`).
8. **Statistics:** `GET /stats` returns `{ granularity, rows: [...] }` (a bare array is accepted); each row has `period` (ISO start), `sendingDomain`, `recipientDomain` and the counters `accepted, delivered, deferred, hardBounce, softBounce, expired, complained, rejected, suppressed`. `GET /stats/recent-events` returns `[{ at, type, recipientDomain, sendingDomain }]`.
9. **Object shapes** not spelled out in api.md: webhook `{ id, url, event_types, enabled, disabledReason, createdAt, secret? }` with event types such as `message.delivered`; webhook attempt `{ id, outboxId, at, status, durationMs, errorClass, snippet }` (the mock also sends `eventType`; the real API does not, and the dashboard shows the column only when present); API key `{ id, name, prefix, scopes, createdAt, lastUsedAt, key? }`; SMTP credential `{ id, username, createdAt, password? }` (create body `{ username }`); tenant `{ id, name, status, createdAt }` with status `active|suspended`. Webhook members are snake_case (`event_types`) as in the contract while most others are camelCase; the client follows the contract literally.
10. **Message detail** carries the text and html parts in `content` (the dashboard falls back to `GET /messages/{id}/content` when they are missing and treats its `410 body_expired` as an expected state).
11. **Admin status:** `{ version, backend, historyMode, uptimeSeconds, queue: { depth, deferred, oldestDueAt }, storage: { healthy, detail, warnings }, certificates: [{ subject, notAfter, source }], pressure: { writerQueueDepth, writerQueueOverThresholdSeconds, commitP99Ms, advisory }, switch: { state } }`. `pressure` is advisory only.
12. **Certificates:** list items `{ id, subject, issuer, san, notBefore, notAfter, source: acme|upload|self_signed, active }`; upload body `{ certificatePem, privateKeyPem }` or `{ pfxBase64, pfxPassword }`; ACME request body `{ domains: [...] }`.
13. **Storage switch:** `preflight` returns `{ ok, checks: [{ name, ok, message, severity }], counts, estimate, notCarried: [...], orchestratorManaged }`. `start` takes the preflight body plus `exportPassphrase` (at least 12 characters, design 4.6) and `confirmation` (the typed phrase `switch to <postgres|sqlite>`). `GET /admin/storage/switch` returns `{ switchId, state, direction, mode, include, progress: { phase, percent, rowsDone, rowsTotal }, verifyReport, cutoverPatch: { kind, text }, orchestratorManaged, error }` with `state` one of `none, draining, quiescing, fenced, exporting, importing, verifying, verified, confirmed, active, finalized, rolled_back, failed` (the real server also reports `verifying`; an unknown state is treated as work in progress). The server creates `cutoverPatch` when `activate` is called (`kind: "patch"` for an orchestrator-managed deployment, `"bootstrap"` with a note when the bootstrap file was rewritten), so the dashboard shows it on the finalize step; `orchestratorManaged` is known from the start. `confirm`, `activate`, `rollback` and `finalize` return the new status; calling them in the wrong state should answer `409`.
14. **CSRF and role failures** are assumed to be `403 forbidden` (no dedicated code is listed in api.md).

## Known gaps

- **Received mail of routes** is read on the dashboard and through the API only. Mail that people read with the webmail or a mail program needs a mailbox. Raw messages and attachments are downloaded through the page (a Blob), so a very large message is held in the browser's memory while it is saved.

- **Message HTML is shown without remote images and without styling.** The frame's policy and the host page's policy (a `srcdoc` document inherits it) block remote content and inline styles, and the browser logs each blocked item to the console. There is no "load remote images" option; the text view is the default.
- Charts are static SVG without hover tooltips; the data table next to them is the accessible alternative.
- **People of a tenant** can be listed only by administrators, so a tenant user cannot give a mailbox to a colleague.
- Lists such as tenants and domains are not paged; suppression search filters the loaded entries only.
- After a switch has been activated and the server restarted on the target, `finalize` from the dashboard needs the old store described as `SwitchSource:*` ([switch.md](switch.md)); otherwise the page shows the reason and the CLI command (`mta migrate-storage finalize`).
- The webhook attempt log and the recent-events ring do not record the event type or the sending domain (api.md), so those columns are absent.
- Verified in Chromium only; no screen-reader pass, no Firefox or Safari run.
- English only; no i18n. Bearer API keys are not used by the dashboard (cookie session only).
