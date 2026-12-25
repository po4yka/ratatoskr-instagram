# Service runtime

How the `ratatoskr-instagram` process takes its configuration, starts, supervises its tasks, reports its health and stops. An operator and the deployment see this.

The relay of the outbox, the consumers, the inbox, the supervision and the readiness come from the crate `ratatoskr-service-runtime` of `ratatoskr-contracts`. [`service-runtime.md`](https://github.com/po4yka/ratatoskr-contracts/blob/main/docs/specs/service-runtime.md) there describes them. This file states what the service adds or sets.

## Configuration

- All configuration comes from environment variables with the prefix `RATATOSKR__`, where `__` separates the levels.
- The bus URL and, for the process itself, the database URL are required. Every other key has a default, or is required only when its lane is enabled.
- The admin listener defaults to `127.0.0.1:9082` and the product listener to `127.0.0.1:8095`. Both must be loopback addresses.
- An unknown key under the prefix is an error that names the key. It is never ignored.
- An invalid configuration stops the start. One report on stderr lists every violation at once, before any log pipeline exists, and shows none of the supplied values.
- `check-config` checks the configuration and opens no listener. It exits with 0 or 78.

## Start

- Logs are JSON, with a configurable filter. If the log pipeline cannot start, the process does not start.
- The first record names the service, its version and its git SHA, and shows the effective configuration without secrets.
- The service needs no token of Meta.
- The process serves both listeners as soon as they are bound, also while the bus is down. It tries the bus again until it answers, and only then starts the relay and the consumers.

| Exit code | Meaning |
|---|---|
| 0 | Clean stop, or a valid `check-config` |
| 1 | A failure at startup or at run time, for example a missing database URL or an unreachable database |
| 2 | A wrong command line |
| 78 | Invalid configuration |

## Admin listener

| Route | Answer |
|---|---|
| `GET /health/live` | `200` from the bind until the exit, also while draining. It asks no dependency |
| `GET /health/ready` | `200` or `503` with the named checks |
| `GET /metrics` | Prometheus text, with a build-info gauge labelled with version and git SHA |
| `GET /version` | Service name, role, crate version, git SHA (`unknown` outside a container build) and Rust version |

- Every answer has `Cache-Control: no-store`, also a `404`. An unknown path gets a plain `404` without an error envelope.
- Readiness is `503` until startup is complete and every listener is bound, then `200`, and `503` again when draining starts.
- The checks come sorted by name: `database`, `drain`, `startup`, `bus`, and one for each supervised task that runs. One failing check makes the service unready, except `database`.
- A failing check has a reason: `startup_incomplete`, `shutdown_requested`, `dependency_unavailable`, or the word that the runtime crate gives, for example `disconnected` for `bus` and `publish_failed` for `outbox`.
- `database` appears only with a configured database. Its failure is visible but does not make the service unready. A probe refreshes it every 5 seconds, so a readiness request never opens a connection.

## Supervised tasks

| Check | Work | Runs when |
|---|---|---|
| `outbox` | The relay. It publishes the outbox | The bus answered once |
| `ratatoskr_instagram_browser_capture` | Consumes the capture commands | The bus answered once |
| `ratatoskr_instagram_deletion_acks` | Consumes Knowledge's acknowledgements | The bus answered once |
| `outbox_upkeep` | Queues unacknowledged removals again, sets the outbox gauges, deletes finished rows | A bus is configured |
| `data_export_worker` | Imports the exports and publishes their posts in portions | `RATATOSKR__DATA_EXPORT__ENABLED` |

- A task that ends, fails or panics is down and starts again after 1 to 30 seconds. The other tasks and both listeners keep running, and the process does not exit.
- `outbox` is down with `publish_failed` when the oldest unpublished row has failed three times, or has failed and is older than 300 seconds. It is up again after that row is published. An undeliverable row does not make it down.
- A durable that is absent, or whose filter, ack policy or ack wait differs from what the service expects, keeps its consumer down. The service never creates one.
- The relay takes its poll interval and its batch from `RATATOSKR__PUBLISHER__POLL_INTERVAL_MS` and `RATATOSKR__PUBLISHER__BATCH_SIZE`. Its other settings are the defaults of the crate, except that it deletes no row.

## Why the relay deletes nothing

The relay of the crate can delete each row some time after its publish. This service switches that off, for two reasons:

- A removal must stay until Knowledge acknowledges it, because the service queues it again ([removal-acknowledgement.md](removal-acknowledgement.md)).
- The row of a captured or updated fact is the record that the source was published and with which content. Later work reads it.

The service uses the relay of the crate and no relay of its own, because a repeat needs only one more statement: it clears `published_at`, and the relay publishes the row again. `outbox_upkeep` deletes what nothing reads any more, 7 days after its publish: the operation reports, and the removals that Knowledge applied. A refused removal stays for the operator.

## Stop

- SIGTERM or SIGINT makes readiness fail and stops new work. The listeners and the supervised tasks finish together inside a configurable window, 10 seconds by default. The process then closes the database pool, flushes telemetry and exits with 0.
- A second signal does not extend the window. If a listener does not stop inside it, the exit code is 1. A task that does not stop is logged and ended.

## Broker identity

- One function opens every NATS connection and sets the inbox prefix `_INBOX_instagram`.
- `deploy/nats/identity.conf` is a byte-equal copy of the `INSTAGRAM` stanza of the deployed ACL. Its only subscribe permission is `_INBOX_instagram.>`.
- Under that stanza, the service verifies its durable, pulls from it, and publishes `evt.platform.operation.reported.v1` with a JetStream acknowledgement.

## Files for the operator

- `deploy/systemd/instagram.conf.example` sets every key that the capture flow needs: both listeners, the bus URL and the seed path `/etc/ratatoskr/instagram.nkey` under `RATATOSKR__BUS__NKEY_SEED_PATH`. It names the database `ratatoskr` on port 5432 with the role `ratatoskr_instagram`. A test loads it through the configuration loader.
- `deploy/systemd/ratatoskr-instagram.service` runs `/usr/local/bin/ratatoskr-instagram-archive` as the user `ratatoskr-instagram`, after `check-config`, as a part of `ratatoskr.target`. It reads `/etc/ratatoskr/instagram.conf` and writes its log to `/mnt/nvme/ratatoskr/logs/instagram.log`. The process can write only below `/mnt/nvme/ratatoskr/blobs/ratatoskr-instagram`, which only Data Export needs. The memory and CPU limits are starting values and are not measured.
- `deploy/sysusers.d/ratatoskr-instagram.conf` declares that user.
- `deploy/postgres/role.sql` creates that role without a password and without the superuser, createdb, createrole, replication and bypassrls rights. It grants `connect, create` on `ratatoskr` and revokes the `public` schema.

## Release artifact

- Every commit on `main` publishes `ghcr.io/po4yka/ratatoskr-instagram:sha-<full commit SHA>`: the binary `ratatoskr-instagram-archive` for `linux/arm64` and glibc 2.36, `SHA256SUMS` and an SPDX SBOM, with a build-provenance attestation. [`release-artifacts.md`](https://github.com/po4yka/ratatoskr-workspace/blob/main/docs/specs/release-artifacts.md) of the workspace has the rules.
- The job `artifact` of `.github/workflows/ci.yml` builds the `Dockerfile` on an arm64 runner for every pull request too. It starts the binary with `instagram.conf.example` against PostgreSQL and a NATS broker that holds both durables, and expects `200` from `/health/ready`, the commit in `/version`, and exit code 0 after SIGTERM. Its broker has no accounts, so the job proves nothing about the nkey. Nothing is published before this job and the gate have passed.
- To check an artifact, run `gh attestation verify oci://ghcr.io/po4yka/ratatoskr-instagram:sha-<commit> --repo po4yka/ratatoskr-instagram --source-digest <commit> --signer-workflow po4yka/ratatoskr-workspace/.github/workflows/reusable-release-artifact.yml`, and then `sha256sum -c SHA256SUMS` beside the binary.
- The image stage `runtime` serves only that job. The host runs the binary under systemd.

Tests: `crates/instagram-archive/tests/config.rs`, `crates/instagram-archive/tests/telemetry.rs`, `services/instagram-archive/tests/admin.rs`, `services/instagram-archive/tests/boot.rs`, `services/instagram-archive/tests/inbox_prefix.rs`, `services/instagram-archive/tests/nats_transport.rs`, `services/instagram-archive/tests/unit_file.rs`.
