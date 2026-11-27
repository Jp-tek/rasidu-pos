# Rasidu sync

The POS works fully offline on the local SQLite file. The sync engine copies local changes to a hosted database that the user selects. A sale never waits for the network.

## How it works

1. The store crate writes each business change to `change_log` in the same transaction as the change.
2. The sync engine opens the data file in read-only mode. It reads `change_log` rows after its cursor, 500 rows in each batch.
3. The engine keeps only the last change for each row in a batch.
4. The adapter writes the batch to the remote database in one transaction (MongoDB: see the limits).
5. After the remote commit, the engine moves the cursor (`last_seq`) in the sync state file.
6. If the engine stops between step 4 and step 5, the next run sends the same batch again. The result does not change, because each remote row keeps `source_seq`, and an older change never overwrites a newer row.

The engine sends data only when the connection has `has_consent = true` and `is_enabled = true`. `sync_now` without consent returns `PermissionDenied`.

A network error causes a retry after 2 s, 10 s, and 30 s. Then the run stops. The engine records a failed `SyncReport` and keeps the cursor. The next scheduled try comes 5 minutes later.

## Schedule

A background thread wakes each 30 seconds. It runs the due connections one at a time.

| Schedule | Rule |
| --- | --- |
| `Manual` | Only `sync_now`. |
| `EveryMinutes(n)` | n must be 5 or more. |
| `EveryHours(n)` | n must be 1 or more. |
| `Daily("HH:MM")` | Local time. |
| `Weekly(d, "HH:MM")` | d = 0 (Monday) to 6 (Sunday), local time. |

If the PC was off at the scheduled time, the run starts one time at the next check. For a time in a DST gap, the run starts at the first valid time after the gap. For a time in a DST overlap, the run starts at the first occurrence only.

## Remote layout

The layout is the same for all databases. The engine creates the tables when it needs them.

- One table (or collection) for each local entity: `rasidu_<entity>`. The entity name must match `^[a-z0-9_]+$`.
  - `id`: the primary key (MongoDB: `_id`).
  - `data`: the full row as JSON (Postgres `JSONB`, MySQL `JSON`, SQL Server `NVARCHAR(MAX)`, MongoDB a sub-document).
  - `updated_at`: the change time from `change_log.at` (RFC 3339 text).
  - `is_deleted`: true after a delete. The engine does not remove rows.
  - `source_seq`: the local `change_log.seq` of the last applied change.
- `rasidu_sync_meta`: `device_id` and `last_seq` (the highest applied seq) for each POS device.

## Connection URLs

| Database | Example |
| --- | --- |
| PostgreSQL | `postgres://user:password@host:5432/db?sslmode=require` |
| MySQL / MariaDB | `mysql://user:password@host:3306/db?require_ssl=true` |
| MongoDB | `mongodb+srv://user:password@cluster.example.net/db` |
| SQL Server | `sqlserver://user:password@host:1433/db?encrypt=true` or an ADO.NET string |

## Security

- Credentials stay on the shop PC. The engine keeps the full URL in the OS keychain: Windows Credential Manager, macOS Keychain, or the Linux kernel keyring.
- Fallback: if the keychain is not available, the engine keeps the URL in memory only. It never writes the password to a file. The connection status shows this, and the user must enter the URL again after a restart.
- The sync state file and `connections()` contain the URL with the password masked (`****`).
- Use a database user with the least privilege: `CREATE TABLE`, `INSERT`, `UPDATE`, and `SELECT` on one schema or database only. Do not use an admin user.
- Use TLS for each database on the internet. All drivers use rustls (no OpenSSL). Do not use `trust_cert=true` or `sslmode=disable` except on a local network.
- The engine puts values in parameters only. Table names come from a validated entity name.

## Limits

- Push only: one device sends to the hosted database. Pull from the hosted database and multi-device merge are not built.
- MongoDB: a standalone server has no multi-document transactions. Each write is idempotent, so a failed batch is safe to send again, but a partial batch can be visible for a short time.
- SQL Server: the adapter compiles and has unit coverage of URL parsing only. It was not tested against a real server.
- Each driver is a cargo feature (`postgres`, `mysql`, `mongodb`, `sqlserver`), all on by default. A driver that is switched off returns `Validation("... not available in this build")`.

## Tests

- `cargo test -p rasidu-sync` runs offline.
- Integration tests: start the containers, then run the gated tests, then remove the containers.

```sh
docker run -d --name rasidu-sync-test-pg -e POSTGRES_PASSWORD=pw -p 55432:5432 postgres:16-alpine
docker run -d --name rasidu-sync-test-my -e MYSQL_ROOT_PASSWORD=pw -e MYSQL_DATABASE=rasidu -p 53306:3306 mysql:8
docker run -d --name rasidu-sync-test-mongo -p 57017:27017 mongo:7
RASIDU_SYNC_DOCKER=1 cargo test -p rasidu-sync --test docker -- --ignored --test-threads=1
docker rm -f rasidu-sync-test-pg rasidu-sync-test-my rasidu-sync-test-mongo
```
