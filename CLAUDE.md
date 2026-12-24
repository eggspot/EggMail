# EggMail — Claude Code instructions

Self-hosted mail server in Rust (SMTP, HTTP API, delivery tracking, mailboxes, IMAP, MCP) with two web apps. MIT OR Apache-2.0.
Status: not production-ready. `docs/progress.md` says what is verified; keep it honest.

## Layout
- `src/eggmail-*`: every Rust package (one Cargo workspace; new packages go there too). `eggmail-server` builds the program `mta`.
- `dashboard/` (administration) and `webmail/` (people's mail, served at `/mail`): TypeScript + Vite, npm, drawn by our own
  building blocks in `web-shared/ui` (docs/components/browser-ui.md, decision 156). Other shared code: `web-shared/`.
- `fuzz/`: small workspace of its own for `cargo fuzz`; the targets are in `src/eggmail-fuzz-targets`.
- `deploy/`: Compose, Kubernetes, smoke tests. `bench/`: throughput matrix, comparison, soak.

## Build, test, run (no Docker locally — images are built by GitHub Actions only)
- `cargo test --workspace` (one package: `-p eggmail-mime`), `cargo clippy --workspace --all-targets`, `cargo fmt --all`.
- PostgreSQL tests: set `EGGMAIL_TEST_POSTGRES`; otherwise skipped. ACME tests against Pebble: docs/development.md.
- Run: `cargo run -p eggmail-server --bin mta -- serve --Sqlite:DataDirectory=./data` (with the web apps: docs/development.md).
- In `dashboard/` or `webmail/`: `npm run dev:mock`, `npm run lint`, `npm test`, `npm run build`, `npm run check-csp`, `npm run e2e`.

## Rules
- Protocol packages (list in `src/eggmail-server/tests/suite/architecture.rs`, decision 135) take only the dependencies named
  there. `unsafe` is forbidden everywhere.
- SQLite and PostgreSQL are a storage choice only: every feature must behave identically on both,
  with tests on both backends.
- Performance is a first-class goal; benchmark hot-path changes (`src/eggmail-bench`). No claims
  without reproducible numbers (docs/benchmarks.md).
- Design decisions are numbered in docs/decisions.md; cite/add one for any non-obvious choice.
- Every behaviour-changing PR adds a line under `Unreleased` in CHANGELOG.md. The version lives in
  `Cargo.toml` (first release 0.1.0); release flow in docs/release.md.
- Settings, metrics and API routes are compared with docs/operations.md and docs/api.md by tests: change both together.
- Both web apps share one look (decision 173, docs/components/dashboard.md "The look") and have light and dark themes
  (system preference or a forced `data-theme`): keep the three color token blocks of `web-shared/styles/tokens.css` in sync (their contrast tests check them). No inline styles; keep the CSP clean
  (`npm run check-csp`). Text people read in the webmail goes into `en.ts` and `vi.ts`.
- Dependencies are exact versions at least seven days old; `cargo deny` and `npm audit signatures` run in CI.
- Security-relevant changes: update docs/security-test-map.md with a regression test.
- Go-live tracking: docs/go-live-checklist.md + docs/progress.md (not a separate readiness file).
