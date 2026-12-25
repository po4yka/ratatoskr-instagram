# Developing Ratatoskr Instagram

> Status: Active development
> Last reviewed: 2026-12-23

Implementation plan items 1–9 are implemented. The authenticated Data Export lane and the reprocessing
mutation are disabled by default. The own posts are read when an account is connected. The service binary
has no worker for privacy deletion yet. Data Export stores the exact ZIP before processing, uses parser
`instagram-saved-posts-json-v1`, and reports capture/export gaps without deletion inference. Only
synthetic/redacted export and reprocessing compatibility has been verified.

## Toolchain

Rust/Tokio (pinned by `rust-toolchain.toml` at 1.100.1), SQLx/PostgreSQL, axum, tracing, Prometheus, Reqwest/Rustls, AES-256-GCM, and ZIP/Deflate inspection. NATS and PostgreSQL fixtures are required by the full gate.

## Code size limits

`clippy.toml` beside the root `Cargo.toml` carries the limits: functions at most 100 lines of code, signatures at most 7 arguments, block nesting at most 5 deep, plus `allow-unwrap-in-tests` and the disallowed direct environment reads outside the config module. The numbers are the fresh-tree baseline, not an ambition; an exception is a site-level `#[expect]` with a reason. The gate also enforces the one limit clippy cannot express: no tracked `.rs` file may exceed 850 lines.

## Current validation

A change to documents only needs `git diff --check`. `.github/workflows/fleet.yml` checks the shared
files and the rules that are the same in every repository. A change to code needs the list below.

### Rust — also the CI gate

```bash
cargo fetch --locked
cargo metadata --manifest-path fuzz/Cargo.toml --locked --format-version 1
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo build --workspace --locked
cargo test --workspace --locked
cargo test --workspace --locked --doc
cargo build --workspace --locked --release
```

`cargo deny --locked check` and `cargo deny --config deny.toml --manifest-path fuzz/Cargo.toml --locked check`
run in the separate `deny` job in `.github/workflows/ci.yml`. Both graphs must pass the full
repository policy. The exact libfuzzer-sys 0.4.13 license exception permits its bundled NCSA code;
the global license allowlist and advisory rules stay unchanged. Review the exception when that
tool version changes. A new RustSec advisory cannot hide a clippy or test failure behind it.

`.github/workflows/ci.yml` runs this list against PostgreSQL 17 and an isolated NATS 2 JetStream
fixture. `compose.yaml` exposes PostgreSQL on `127.0.0.1:5436` (user/password/database `instagram`)
and NATS on `127.0.0.1:14225`. Set `INSTAGRAM_ARCHIVE_TEST_DATABASE_URL` to the PostgreSQL URL and
`INSTAGRAM_ARCHIVE_TEST_NATS_URL=nats://127.0.0.1:14225` before the gate. The suite creates
disposable databases and its own JetStream stream/consumer; missing fixtures fail rather than skip.
`services/instagram-archive/tests/nats_transport.rs` also starts a private authorization-enabled `nats-server` (the binary must be on `PATH`; CI extracts it from the pinned `nats:2.15.4-alpine` image) to prove that a refused publish fails readiness; set `INSTAGRAM_ARCHIVE_TEST_PORT_BASE` to confine its listener to 20 ports from that number upward instead of an ephemeral port.
CI additionally runs the 850-line file ratchet and a guard asserting this command list is
byte-identical to `.github/workflows/ci.yml`.

## Local run

```bash
docker compose up -d
RATATOSKR__BUS__URL=nats://127.0.0.1:14225 cargo run -p ratatoskr-instagram-archive-service
# operator plane on 127.0.0.1:9082: /health/live /health/ready /metrics /version
# product plane on 127.0.0.1:8095: GET /v1/instagram/*, POST/GET /v1/data-exports
```

`deploy/systemd/instagram.conf.example` is the operator example: the loopback listeners `127.0.0.1:9082` and `127.0.0.1:8095`, the database URL, and the bus URL with `RATATOSKR__BUS__NKEY_SEED_PATH=/etc/ratatoskr/instagram.nkey`. `services/instagram-archive/tests/boot.rs::the_shipped_example_loads` loads it through the configuration loader, so it cannot rot. `deploy/systemd/ratatoskr-instagram.service` is the unit, and `services/instagram-archive/tests/unit_file.rs` compares it with the example. A capture needs no token of Meta.

A removal fact (`social.source.removed.v1`) is published again until Knowledge acknowledges it (XR-021 CONTRACTS.md R5-11). `RATATOSKR__TOMBSTONE__RESEND_AFTER_SECONDS` (default 600, 30 to 86400) and `RATATOSKR__TOMBSTONE__RESEND_CAP_SECONDS` (default 21600, at most 604800) set the timing; the process verifies the Edge-provisioned durable `ratatoskr_instagram_deletion_acks` on `ratatoskr_events` before it reports ready, so a local run against the bare `-js` fixture needs that durable created first (filter `evt.knowledge.deletion.acknowledged.v1`, explicit acknowledgement, 30 second ack wait). `services/instagram-archive/tests/deletion_acks.rs` runs the round trip against a private broker that enforces the shipped stanza, with the events stream's duplicate window shortened to 200 ms so a test can see the second copy of a message id.

`RATATOSKR__STORAGE__DATABASE_URL=postgres://instagram:instagram@127.0.0.1:5436/instagram` (the
development compose database; a deployment uses the shared database `ratatoskr` as the role
`ratatoskr_instagram`, see `deploy/postgres/role.sql`) is required to start; `<binary> check-config` validates configuration without binding (exit 78 when
invalid). Both listeners bind loopback only; the product plane trusts its caller to name the acting
`user_ref` because user authentication lives in `ratatoskr-platform`, so opening it beyond loopback
is a deployment decision to make together with that boundary moving.

A connected account needs the two keys `RATATOSKR__CREDENTIALS__KEYRING` (`version:key`, separated by
commas, each key 32 bytes in base64, for example from `openssl rand -base64 32`) and
`RATATOSKR__CREDENTIALS__CURRENT_KEY_VERSION`. Without them the process starts, `connect` is refused and
no post is read. Keep each key version that still seals a token. `RATATOSKR__OWN_MEDIA__CADENCE_SECONDS`
and `RATATOSKR__OWN_MEDIA__FACTS_PER_PASS` set the pace. `RATATOSKR__PROVIDER__BASE_URL` can point to a
fake on a numeric loopback address and to no other host than the one of Meta. The tests use
`test_support::fake_meta` and call the passes with a given time, so they never sleep.
[`official-account-connection.md`](docs/specs/official-account-connection.md) describes the commands.

Data Export additionally requires `RATATOSKR__DATA_EXPORT__ENABLED=true`, absolute disjoint
`BLOB_ROOT` and `STAGING_ROOT`, and `BEARER_TOKENS=owner-uuid:opaque-token[,..]`. Every archive,
entry, path, ratio, poll, and batch limit is configured under the same prefix; defaults and exact
HTTP/parser behavior are documented in `README.md`. Roots must be private and service-owned. Do not
enable the lane until retention/access policy and owner-bound credentials are provisioned.

`REPROCESSING` requires a maximum item count per invocation. It stays disabled unless `ENABLED=true`
and that value is finite and nonzero.

Parser reprocessing is an operator process mode, not HTTP:

```bash
ratatoskr-instagram-archive reprocess-export dry-run --owner UUID --run-id UUID --parser instagram-saved-posts-json-v1
ratatoskr-instagram-archive reprocess-export apply --owner UUID --run-id UUID --parser instagram-saved-posts-json-v1 --operation-id UUID
```

Both modes write exactly one newline-terminated JSON report to stdout and diagnostics only to
stderr. Exit codes are `0` success, `1` operational/integrity failure, `2` invalid grammar, and `78`
invalid configuration. Apply requires `RATATOSKR__REPROCESSING__ENABLED=true`; dry-run remains
read-only. Legacy monolith import is intentionally absent and belongs to fleet cutover.

Roll out against a freshly created development database with reprocessing off. Verify a dry-run
first, then enable the apply lane while watching the closed lifecycle metrics.
The Instagram outbox is the
producer evidence boundary; Knowledge must independently prove consumption of deletion requests.
Rollback disables the CLI apply, leaving committed audit, outbox and checkpoints intact for safe
replay. There is no down migration: development databases are recreated from
the single prior `schema.sql`, and parser rollback is another explicit supported reprocessing run.

The deterministic hostile/property suite is part of `cargo test`. With local nightly and
`cargo-fuzz`, run the additional bounded smoke as:

```bash
build-gate -- cargo +nightly fuzz run data_export_archive -- -max_total_time=60
```

Set mandatory `RATATOSKR__BUS__URL` to a credential-free `nats://` or `tls://` endpoint for the
durable Instagram browser-capture consumer. In production also set
`RATATOSKR__BUS__NKEY_SEED_PATH` to the absolute path of the service nkey seed. The NATS role must
subscribe to `cmd.instagram.capture.requested.v1` and acknowledge the preprovisioned durable
consumer `ratatoskr_instagram_browser_capture`; Platform owns creation of the `ratatoskr_commands`
stream and that consumer. The Instagram identity must not receive broad `$JS.API.>` permission.
While the service cannot authenticate, connect, or obtain the fixed consumer, it serves its product API,
is not ready and tries again.

The same identity must be
allowed to publish `evt.platform.operation.reported.v1`, `evt.platform.notification.raised.v1` and
`evt.social.source.{captured,updated,removed}.v1`; a denied publish is silent for the client, so a
stuck outbox means: check the NATS server log for a `Publish Violation`, and `/health/ready` says so with a failing `outbox` check once the oldest unpublished row has failed three times, or has failed and is older than 300 seconds (the relay keeps retrying and the process does not exit; the check passes again after the row is delivered). An envelope larger than the broker's `max_payload` minus 1 KiB can never be delivered: its row gets `undeliverable_at`, the gauge `instagram_outbox_undeliverable` counts it, and it never affects readiness. Without a bus nothing
publishes and outbox rows stay unpublished (they are never marked delivered). If a consumer
or the outbox relay stops, readiness fails and the task starts again. `tests/browser_capture_e2e.rs` runs one permalink with a text through the real
consumer and the JetStream relay against the isolated NATS fixture.

## Workflow

1. Verify the capability exists for the connected account type and token.
2. Record acquisition method and saved authority explicitly.
3. Send no provider request for a capture; ask only the official API, about the own account.
4. Store raw export/capture evidence before normalization and preserve unknown records.
5. Test privacy, expiry, replay, importer limits, media policy, and no-cookie/no-hidden-API invariants.

Default tests use synthetic exports and no personal account credentials.

## After you clone

Turn on the pre-commit hook, which refuses a private key or a credential in a URL. Git cannot turn it on
for you, so each clone does it once:

```bash
git config core.hooksPath .githooks
```

## The Rust skills in this repository

`.agents/skills/` holds eighteen Rust skills vendored from `po4yka/rust-skills`, and
`.claude/skills/` symlinks to them. Unlike the steps above this needs nothing from your machine: the
files are in the tree, so a fresh clone already has them.

Update them with the catalogue and never by hand:

```bash
npx skills update
```

That rewrites `.agents/skills/` and `skills-lock.json` from the catalogue. Run it in one repository,
read the diff, then apply the same change to every Ratatoskr repository whose stack is Rust.
`ratatoskr-workspace/.github/workflows/drift.yml` fails when one copy differs from the others.
