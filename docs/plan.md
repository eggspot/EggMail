# The original plan

EggMail was planned in October 2026 as an outbound mail server written in C#, estimated at about 279 engineer-weeks for people working without AI tools. That program was built and then rewritten in Rust with the same features and more (decision 134). The estimate has no meaning for what is left, so its tables are no longer kept here; they are in the history of this file.

What of the plan is still in force:

## Quality gates

A gate is met when [progress.md](progress.md) says so with a run behind it.

| Gate | Where it is described |
|---|---|
| The smuggling and STARTTLS suites pass | [security-test-map.md](security-test-map.md) |
| Every parser has been fuzzed for a set time without a finding | [security.md](security.md#fuzzing) |
| Accepting a message stays within its allocation budget | [benchmarks.md](benchmarks.md) |
| SPF, DKIM, DMARC and ARC agree with other implementations | [testing-offline-coverage.md](testing-offline-coverage.md) |
| A switch works in both directions, can be rolled back and be resumed | [components/switch.md](components/switch.md) |
| Upgrade, restore and rollback were tried on a real server | [go-live-checklist.md](go-live-checklist.md) |
| Real mail arrives at the large providers with valid SPF, DKIM and DMARC | [go-live-checklist.md](go-live-checklist.md) |
| Seven days under load without a leak or a lost message | [soak.md](soak.md) |
| An independent security audit without an open critical or high finding | [go-live-checklist.md](go-live-checklist.md) |

Before all of them are met, EggMail is not called production-ready.

## Cut order

The plan listed what to drop first if time ran out. Nothing was dropped but Ed25519 signatures for DKIM and own Unicode tables for domain names; comparisons with more servers than Postfix and KumoMTA were left out too.
