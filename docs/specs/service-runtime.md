# Service runtime

How the `ratatoskr-instagram` process takes its configuration, starts, reports its health and stops. An operator and the deployment see this.

## Configuration

- All configuration comes from environment variables with the prefix `RATATOSKR__`, where `__` separates the levels.
- The bus URL, the token path of public resolution and, for the process itself, the database URL are required. Every other key has a default, or is required only when its lane is enabled.
- The admin listener defaults to `127.0.0.1:9082` and the product listener to `127.0.0.1:8095`. Both must be loopback addresses.
- An unknown key under the prefix is an error that names the key. It is never ignored.
- An invalid configuration stops the start. One report on stderr lists every violation at once, before any log pipeline exists, and shows none of the supplied values.
- `check-config` checks the configuration, including the token file, and opens no listener. It exits with 0 or 78.

## Start

- Logs are JSON, with a configurable filter. If the log pipeline cannot start, the process does not start.
- The first record names the service, its version and its git SHA, and shows the effective configuration without secrets.
- A bus without the public resolution surface is an invalid configuration, with exit code 78.
- If a bus task stops before an orderly shutdown, the process stops being ready and exits with a non-zero code.

| Exit code | Meaning |
|---|---|
| 0 | Clean stop, or a valid `check-config` |
| 1 | A failure at startup or at run time, for example a missing database URL or an unreachable broker |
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
- The checks come sorted by name: `bus`, `bus_publish`, `database`, `drain` and `startup`. A failing check has a reason: `startup_incomplete`, `shutdown_requested`, `dependency_unavailable` or `publish_failing`.
- `database` appears only with a configured database. Its failure is visible but does not make the service unready. A probe refreshes it every 5 seconds, so a readiness request never opens a connection.

## Publisher health

- `bus_publish` fails when the last outbox pass tried to publish, at least one publish failed, and the oldest publishable row has `attempt_count >= 3` or is older than 300 seconds.
- It passes again after a pass that published every due row or found no publishable row.
- The relay keeps running meanwhile, and the process does not exit because of this check. An undeliverable row does not fail it.

## Stop

- SIGTERM or SIGINT stops new work. The process finishes inside a configurable window, 10 seconds by default, closes the database pool, flushes telemetry and exits with 0.
- A second signal does not extend the window. If a listener does not stop inside it, the exit code is 1.

## Broker identity

- One function opens every NATS connection and sets the inbox prefix `_INBOX_instagram`.
- `deploy/nats/identity.conf` is a byte-equal copy of the `INSTAGRAM` stanza of the deployed ACL. Its only subscribe permission is `_INBOX_instagram.>`.
- Under that stanza, the service verifies its durable, pulls from it, and publishes `evt.platform.operation.reported.v1` with a JetStream acknowledgement.

## Files for the operator

- `deploy/systemd/instagram.conf.example` sets every key that the capture flow needs: both listeners, the bus URL, the seed path `/etc/ratatoskr/instagram.nkey` under `RATATOSKR__BUS__NKEY_SEED_PATH`, and the public resolution keys with `ACCESS_TOKEN_PATH`. It names the database `ratatoskr` on port 5432 with the role `ratatoskr_instagram`. A test loads it through the configuration loader.
- `deploy/postgres/role.sql` creates that role without a password and without the superuser, createdb, createrole, replication and bypassrls rights. It grants `connect, create` on `ratatoskr` and revokes the `public` schema.

Tests: `crates/instagram-archive/tests/config.rs`, `crates/instagram-archive/tests/telemetry.rs`, `services/instagram-archive/tests/admin.rs`, `services/instagram-archive/tests/boot.rs`, `services/instagram-archive/tests/inbox_prefix.rs`, `services/instagram-archive/tests/nats_transport.rs`.
