# Release and packaging

**Status: in use.** The newest release is the release candidate `v0.1.0-rc.2`; what ran is in [progress.md](progress.md). The package is public. Nightly images from before 2026-12-24 hold the earlier .NET program. Facts below are marked **verified** (checked against GitHub or Docker documentation, or by a run of the earlier workflow) or **unverified**. Decisions come from the owner or are design decisions; see [decisions.md](decisions.md), mainly S and 148.

## Decisions

| Topic | Decision |
|---|---|
| Image | **One Docker image** that runs out of the box: SQLite backend (the default), one volume at `/data`, the default ports of [design.md §7.1](design.md#71-listeners). The PostgreSQL backend is selected by configuration (`Storage:Backend=Postgres`) in the **same image** |
| Base | `gcr.io/distroless/cc-debian13`: the C library and CA certificates, no shell, no package manager; runs as uid 1654 |
| Downloads | The same program with the web apps for Linux, macOS and Windows, each for x64 and arm64, attached to the GitHub Release. The Linux program is static, so it needs nothing of the distribution. Attested, not code-signed |
| Platforms | `linux/amd64` and `linux/arm64` (multi-arch manifest) |
| Registry | GitHub Container Registry: `ghcr.io/eggspot/eggmail` |
| Trigger | GitHub Actions on version tags (`vMAJOR.MINOR.PATCH`); a rolling nightly build from `main`; manual runs (published as `nightly-<sha>` only) |
| Auth | `GITHUB_TOKEN` with `packages: write`; **no personal access token** |
| Supply chain | SBOM (one SPDX file per platform; it lists every crate, because `cargo-auditable` writes them into the program), provenance attestations, the licences of everything shipped; GitHub Release with curated notes from `CHANGELOG.md`, per-platform digests, SBOMs and checksums |
| Docker Hub mirror | Optional, a **later** decision |

## Image tags

| Tag | Moves? | Meaning |
|---|---|---|
| `v1.4.2` | never | Exact release, from git tag `v1.4.2` |
| `1.4` | with each `1.4.x` patch release | Latest patch of a minor line |
| `latest` | with each stable release | Latest stable release |
| `nightly` | daily, from `main` | Latest `main` (the "main/nightly" tag; the name `nightly` is a proposal) |
| `nightly-<short sha>` | never | A manual run of the workflow from any branch or commit |

Pre-releases (`v1.5.0-rc.1`) publish only their exact tag; they do not move `1.5` or `latest`. The image of the first one is `0.1.0-rc.1`, without the `v`: the action that made the tag left it out for pre-releases, so the name of the git tag is used as it is now. Version numbers follow semantic versioning and the tag points at the commit that bumps the version.

## GHCR facts

- **Free for public images (verified).** GitHub's billing documentation says "GitHub Packages usage is free for public packages" and "Container image storage and bandwidth for the Container registry is currently free", with at least one month's notice before any change. Private packages have quotas and are billed beyond them.
- **New packages are private by default (verified).** GitHub's documentation says "When you first publish a package, the default visibility is private." Linking a package to a repository affects permissions, not visibility. The documentation does not say that publishing from a workflow in a **public repository** makes the package public, so a **one-time manual step** was planned (done: the package is public and the release workflow pulls the digest it just pushed with an empty Docker configuration on every run): after the first successful publish, open the package's settings, go to the "Danger Zone", choose "Change visibility", select **Public** and type the package name to confirm. **This cannot be undone** ("Once you make a package public, you cannot make it private again"). Until then anonymous pulls fail.
- **Anonymous pull works for public packages (verified):** "You can also access public container images anonymously." Check it after the visibility change with `docker logout ghcr.io` followed by `docker pull`.
- **Linking the package to the repository (verified):** add the label `org.opencontainers.image.source=https://github.com/eggspot/EggMail` in the Dockerfile; publishing from a workflow with `GITHUB_TOKEN` also links the repository. Set the label in the Dockerfile as well, so manual and local builds carry it.
- **First publish must come from the workflow (verified caveat):** GitHub warns that `GITHUB_TOKEN` cannot push if a package was previously pushed to the same namespace without being connected to the repository. Do not seed the package by hand with a personal token.
- **Publishing with `GITHUB_TOKEN` (verified in part):** the documentation lists `GITHUB_TOKEN` for publishing packages associated with the workflow repository; the attestation documentation lists `packages: write` (together with `id-token: write`, `attestations: write`, `contents: read`) for container images.
- **Image name (partly verified):** the format is `ghcr.io/NAMESPACE/IMAGE_NAME`. `eggspot/eggmail` is already lowercase; a lowercase requirement was not stated on the page checked (**unverified**), so keep it lowercase.
- **Unverified:** the organization-level settings that can restrict package visibility or creation (an organization owner may have to allow public packages); nothing else is open here.

## Supply chain

- **SBOM and provenance with Docker (verified):** `docker/build-push-action` takes `sbom: true`; provenance is set with `provenance: mode=max` (public repositories already default to `mode=max`). Caveats from Docker's documentation: provenance contains build argument values, so **never pass secrets as build args** (use secret mounts); attestations require pushing directly to a registry (not `load: true` or the `docker` exporter). **Verified by a run:** with `linux/amd64,linux/arm64` the index carries an SPDX SBOM and a provenance attestation per platform, and `.github/scripts/release-assets.sh` extracts one SBOM file per platform from it.
- **GitHub artifact attestation (verified):** an `attest` action step after the build (documented as `actions/attest@v4`), with `subject-name: ghcr.io/eggspot/eggmail` (fully qualified, **no tag**), `subject-digest` from the build step's `digest` output, `push-to-registry: true`, and workflow permissions `id-token: write`, `attestations: write`, `contents: read`, `packages: write`. **Verified by a run:** on a multi-platform image pushed to a public repository the action also wants `artifact-metadata: write` (it creates a "storage record"; the run log said `Failed to create storage record ... Please check that the "artifact-metadata:write" permission has been included`), which the workflow now grants.
- **GitHub Release** on each tag (a tag with a `-` is marked pre-release): notes from the `CHANGELOG.md` section of the version, the digests of the index and of each platform, one SBOM file per platform, the downloads, and a `checksums.txt` (SHA-256) of all attached files. SBOMs and checksums come from the same workflow as the release, so they detect a damaged download and are **not** an independent proof. That is the registry digest or the build-provenance attestation, whose verification command is in every release note. Attesting the SBOMs themselves is possible and not done.
- **Licences:** `.github/scripts/third-party-notices.py` collects the licence texts of every crate and npm package that is shipped, and stops when one is missing. The file is in the image (`/licenses`) and in every download.

## The release workflow

`.github/workflows/release.yml`. Triggers: a pushed tag `vMAJOR.MINOR.PATCH[-pre]`; a daily schedule for `nightly`, which does nothing when that commit already has one; and `workflow_dispatch`, which publishes **only** `nightly-<short sha>` (never a version tag, never `latest`, no GitHub Release). Standard runners are free for a public repository, so the work is split into jobs that run side by side, and each has only the permissions it needs.

| Job | What it does | Fails when |
|---|---|---|
| `plan` | `plan-release.sh`: refuses a manual run on a tag; for a tag, checks that the commit is on `main`, that the tag equals the workspace version in `Cargo.toml`, and that `CHANGELOG.md` has a non-empty section for it (a pre-release may use `[Unreleased]`). Decides the version, which smoke tests run, and whether `ci` already passed for this commit | any check is false |
| `test` | runs the whole `ci` workflow, only when it has not passed for this commit yet | a check or test fails |
| `files` | builds both web apps and collects the licences, once for the image and all downloads | a licence text is missing |
| `build` | builds the image for `linux/amd64` and `linux/arm64` and pushes it **by digest, without a tag**, with SBOM and `provenance: mode=max`; attests the digest; writes the digests and one SBOM per platform. The Rust stage runs on the build platform and compiles for each target, so nothing is emulated | the build fails, or an SBOM is missing or lists fewer than 100 packages |
| `smoke` | one runner per part: the image, Compose with PostgreSQL and Compose with mailboxes and the spam filter; for a tag or a manual run also the image on arm64, an upgrade of the earlier release, Compose with SQLite, Unbound, and Kubernetes | any check fails |
| `downloads` | not for the nightly: builds, packages and attests the program on six platforms, and tries each package on its own system ([`program.sh`](../deploy/smoke/program.sh): start, both web apps, sign in, a domain, mail over SMTP and the API, delivery, stop, start again). The Linux program also starts on Alpine, Debian 11 and AlmaLinux 8 | a build or a check fails |
| `publish` | checks that the version tag is still free, gives the tested digest its tags and reads each back; for a tag it also creates the GitHub Release with all files | a job before it failed, or a tag does not lead to the digest |

- `build` needs `artifact-metadata: write` besides `packages`, `id-token` and `attestations`: `actions/attest` stores a record that links the attestation to the package. Without it the step still succeeds and only logs `Failed to create storage record`.
- All actions of others are pinned to a commit; the version is in the comment that Dependabot reads.
- Because tags are given only after the tests, a failed run leaves **no tag** on the failed image, and `nightly` keeps pointing at the last good one. A stable tag whose run failed has no image: fix it with a new patch version and never move a tag.
- `ci` and the smoke tests run without write permissions.

### Smoke tests (`deploy/smoke/`)

All scripts run by hand too, **on Linux with Docker** (they find the host address for the DNS stub with `ip route`; set `SMOKE_HOST_IP` elsewhere; `kind`, `kubectl` and `kustomize` are also needed for the Kubernetes one) and use a fresh random password per run. They are safe next to a real deployment of the same files as far as removal goes: `image.sh` uses unique container and volume names and ephemeral loopback ports, `compose.sh` runs every command with `-p eggmail-smoke-<pid>` so `down -v` can only remove its own project, `kubernetes.sh` creates and deletes its own uniquely named kind cluster. The Compose files publish fixed ports (587, 465, 2525, 8443, loopback 8080), so `compose.sh` cannot run where those are taken.

| Script | Proves |
|---|---|
| `image.sh <ref> <version>` | An anonymous pull works. The image holds both web apps and the licences. `--version` prints the version of the build, and `--healthcheck` without a server ends with exit code 1. `mta admin create` works on a new volume. A configuration that cannot work (`EGGMAIL_ACME_EMAIL` without `EGGMAIL_HOSTNAME`) ends with exit code 2 and names the variable. Then **the quick start**: a container with **nothing configured** (only the lab settings of `smoke.py` and local ports are added) becomes healthy by Docker's own check; the log warns about `synchronous=OFF` and the self-signed certificate and holds the generated password **exactly once**; `smoke.py` signs in with it and sends mail; after a restart the data is still there and no second password is printed. The command for a lost password works on the stopped volume. With a host name and an ACME address the listener on port 80 answers, and answers only the challenge path |
| `smoke.py` | The whole way through public interfaces of a running instance: the administrator signs in; a tenant and a domain are created and the domain **verifies** (the script is the DNS server and the recipient's mail server); a message sent over **STARTTLS with AUTH** is delivered to it, **signed with DKIM**. Options add implicit TLS, the API with a key, HTTPS and the self-signed certificate, and **mailboxes**: a mailbox receives a message on port 25, is read over IMAP with an app password, answers, and the webmail page loads. Standard library only (Python 3.9 or later); it also runs against a server on your own computer |
| `upgrade.sh <ref> [<earlier ref>]` | The earlier release (`0.1.0-rc.1` by default) sends mail and keeps it on a new volume; this image then starts on that volume, has copied the databases first, still knows the tenant and the password, and sends mail |
| `compose.sh postgres` | `compose.postgres.yaml` as shipped becomes healthy and passes `smoke.py`; the database is chosen by the single variable `EGGMAIL_DATABASE` |
| `compose.sh sqlite` | `compose.yaml` as shipped (read-only file system, no capabilities) becomes healthy, and the generated password from the log signs in |
| `compose.sh unbound` | EggMail uses the resolver beside it; a signed name answers with the AD flag, and a name with a broken signature answers SERVFAIL |
| `compose.sh mailboxes` | `compose.mailboxes.yaml` and `compose.spam-filter.yaml`: mail to a mailbox passes the spam filter and can be read and answered |
| `kubernetes.sh` | On a kind cluster of its own: the SQLite StatefulSet becomes ready and keeps a tenant when its pod is replaced; the PostgreSQL Deployment with the Unbound part becomes ready and its resolver validates. Network policies are applied, but kind may not enforce them |

What these do **not** prove: delivery to a real mail server on the Internet, DANE against a real host, a certificate from a real authority, a real load balancer, or behaviour on other Kubernetes distributions, k3s included (its overlay is only checked for valid objects). The browser tests of the web apps are in `ci`.

### Release assets and the changelog

- `CHANGELOG.md` follows Keep a Changelog and Semantic Versioning. Changes gather under `## [Unreleased]`; the release pull request moves them to `## [X.Y.Z] - YYYY-MM-DD` and sets the version in `Cargo.toml`. The section is the first part of the release notes, followed by the pull command, the digests, the downloads and the `gh attestation verify` commands.
- `image-digests.txt`: `index <ref>@<digest>` and one line per platform; pin one of these in production.
- `sbom-linux-amd64.spdx.json`, `sbom-linux-arm64.spdx.json`: the SPDX documents BuildKit attached.
- `eggmail-<version>-<platform>.tar.gz` (`.zip` for Windows): the program, `wwwroot` with the web apps, and the licences. `wwwroot` must stay beside the program. Windows and macOS warn about a program that is not signed; signing needs certificates the project does not have.
- `checksums.txt`: SHA-256 of the files above (`sha256sum -c checksums.txt`).

## All workflows at a glance

The repository is public, so runner time is free and the goal is a short wait: independent jobs run side by side, dependencies are cached, and nothing heavy runs for a change to documentation.

| Workflow | Trigger | What it proves | Described in |
|---|---|---|---|
| `ci` | every pull request into `main`; pushes to `main` that touch more than documentation; called by `release` | formatting, clippy on Linux, Windows and macOS, licences and advisories, all tests with PostgreSQL 17 and Pebble, both web apps, both web apps in a real browser, scripts and deployment files. The job `build-test` always reports, so it can be a required check | [development.md](development.md#continuous-integration) |
| `release` | tag, daily, manual | the image and the downloads | this document |
| `fuzz` | weekly and manual | the parsers survive hostile input, one job per target | [security.md](security.md#fuzzing) |
| `accelerated` | manual, and weekly when the repository variable `ACCELERATED_SCHEDULE_ENABLED` is `true` | months of virtual time and large folders on both databases | [testing-offline-coverage.md](testing-offline-coverage.md#accelerated-lifecycle-and-leaks) |
| `bench-gate` | weekly when `main` changed, and manual | allocations per message have not grown | [benchmarks.md](benchmarks.md#the-allocation-gate) |
| `bench-throughput` | manual | the throughput matrix on both databases, for trends only | [benchmarks.md](benchmarks.md#the-throughput-run) |
| `soak` | manual, and monthly when the repository variable `SOAK_SCHEDULE_ENABLED` is `true` | hours of load with `kill -9` and restore drills | [soak.md](soak.md) |

## Deployment files

They are in `deploy/` and are the ones the smoke tests run. [deploy/README.md](../deploy/README.md) explains each file, the ports, what the parts add, and the k3s setup; [operations.md](operations.md) explains the settings.

- **Container ports** (decision 17): `5587` (587, STARTTLS), `4465` (465, implicit TLS), `2525`, `2526` (25: received mail and bounces), `4993` (993, IMAP), `8443` (dashboard, webmail and API over HTTPS), `8080` (HTTP, health checks and first setup only), `80` (certificate checks).
- **The health check uses the absolute path**, `["CMD", "/app/mta", "--healthcheck"]`: the image has no shell, and `/app` is not on `PATH`.
- **The image sets no `EGGMAIL_*` or configuration variable of its own**: it would count as given by the deployment and win over what you set.

## Cutting a release

1. A pull request moves the `Unreleased` entries of `CHANGELOG.md` to `## [X.Y.Z] - date` and sets the version in `Cargo.toml` (`[workspace.package]`) to `X.Y.Z`; `ci` must be green; merge it.
2. Tag the merge commit `vX.Y.Z` (pre-releases `vX.Y.Z-rc.1`) and push the tag. The workflow checks the tag, builds, attests, tests the image, and only then gives it `vX.Y.Z`, `X.Y` and `latest` (stable only) and creates the GitHub Release.
3. First release only: check `docker logout ghcr.io && docker pull ghcr.io/eggspot/eggmail:vX.Y.Z` (the smoke test already pulls the digest anonymously on every run).
4. A broken release is fixed forward with a new patch version; tags and the images they point to are never moved.

## Open items

- Whether to mirror to Docker Hub (later), and under which name.
- Code signing of the downloads for Windows and macOS (needs certificates, an owner decision).
- Whether `main` also gets its own tag besides `nightly`.
- Kubernetes: NetworkPolicy enforcement, other distributions, a managed load balancer with inbound port 25; Helm chart (not planned; the kustomize overlays are the supported form).
- Organization settings that may block public packages: not an issue so far (the package is public and anonymous pulls work).
- The duration of a run is not measured yet for the Rust server.
