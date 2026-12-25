# Instagram connector testing strategy

Required tests:

- URL classification/canonicalization and malicious URL cases.
- Explicit Share/Browser capture idempotency and provenance.
- Captured text: hand-over to Knowledge, the newest command of Platform wins, history, no loss by a link, one owner only, removal.
- Safe Data Export import: ZIP slip/absolute/backslash/duplicate/symlink/encrypted/unsupported/truncated
  inputs, exact count/size/ratio limits, 256-case property runs, deterministic parser output,
  unknown evidence, replay-safe reconciliation, exact completeness math, owner isolation, and
  terminal restart behavior. Both shapes of the saved posts, repaired text, ZIP64 and folder entries,
  portions, one end for every operation, and a refusal over a real socket. A local 60-second libFuzzer harness is available under `fuzz/`.
- Missing-data versus deletion semantics.
- Closed deletion completeness inventory; cross-owner refusal; preview/apply fidelity; capture
  erasure; the end of an operation whose fact a removal deletes; idempotent outbox/audit replay and late Knowledge completion non-resurrection.
- Parser reprocessing receipt/parser refusal; dry-run zero mutation and apply report fidelity;
  bounded checkpoint resume/replay; omission retention; CLI JSON/stdout/stderr/exit contract.
- SQL schema initialization, outbox/inbox redelivery, and no-secret/content logging.
- Planned workspace mobile/extension capture -> Instagram -> Knowledge flow.

Fixtures are synthetic or user-authorized and scrubbed; no test needs an account or contacts
Instagram.
The admitted Data Export fixture is synthetic/redacted and proves parser behavior, not current
compatibility with a real Instagram owner export. Adding such evidence requires a separately
authorized, scrubbed fixture review; personal exports and media never enter the repository.
No test proves real-owner export compatibility, downstream Knowledge
consumption, or fleet legacy cutover; those remain separate integration evidence boundaries.

## Test-first

`AGENTS.md` carries the rule: work on one behaviour at a time, add a failing test, then make it pass.

The loop:

1. Write the test that states the behaviour. Run it. Confirm it fails, and read the failure — a test that
   fails because it does not compile has proved nothing about the behaviour.
2. Write the smallest change that makes it pass. Run it again.
3. Refactor only once it is green, adding no test and changing no behaviour.

One check stands behind this, and it cannot see the order: a step in `.github/workflows/fleet.yml`
fails when this repository holds a manifest and a `ci.yml` that never runs a test.

`ratatoskr-workspace/docs/QUALITY_GATES.md` records why the order itself is not checkable, rather
than leaving the gap to be discovered.
