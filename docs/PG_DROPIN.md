# PG drop-in support — public commitments + how to verify

SPG is a single-database, drop-in replacement for PostgreSQL for
applications whose schema/code lives inside SPG's PG-dialect
coverage. This page is the **public-facing commitment** —
`PG_MIGRATION.md` is the full matrix; this page is the
60-second yes/no and the harness you run yourself.

## TL;DR

| Question | Answer |
|---|---|
| Is my PG app drop-in? | Run `scripts/dropin-acceptance.sh`. ✅/❌ in one minute. |
| What's the floor we promise? | The `scripts/fixtures/` files. Every published SPG image runs them green. |
| How do I make sure my app stays drop-in across SPG upgrades? | Add your schema to `scripts/fixtures/` and PR it — your file becomes a permanent regression fixture in SPG CI. |

## The one-line swap

### Network mode (any PG client — Rust / Java / Python / Go / Node / psql)

```sh
# Before:  postgres://user:pw@db-host:5432/myapp
# After:   point at goliakk/spg:7.17.0; same URL shape, same SCRAM-SHA-256
#          auth, same wire protocol.
docker run -d -p 5432:5432 -e SPG_ADMIN_PASSWORD=pw goliakk/spg:7.17.0
```

The server's own database takes its name from `POSTGRES_DB` when set,
otherwise from the database name the first connection that creates an
object or writes a row used (`myapp` above). From then on a connection
to a database that does not exist is refused with `3D000`, as on
PostgreSQL; `postgres` and `template1` stay open for maintenance tools,
and further databases are made with `CREATE DATABASE`. A name given by
mistake is corrected with `ALTER DATABASE old RENAME TO new` from a
session on `postgres`.

### In-process mode (Rust + sqlx — `spg-sqlx`)

```rust
use spg_sqlx::{SpgConnectOptions, SpgPool, SpgPoolOptions};

let pool: SpgPool = SpgPoolOptions::new()
    .max_connections(20)
    .connect_with(SpgConnectOptions::file("./spg.db".into()))
    .await?;
// Stock sqlx code (query / query_as / pool.begin / RETURNING /
// query!() compile-time validation) runs unchanged.
```

See [`README.md`](../README.md#sqlx-embed-in-process-no-daemon) for the full quick start and
[`PG_MIGRATION.md`](../PG_MIGRATION.md#concurrency-model--spg-sqlx-pool-semantics-v718)
for the v7.18 concurrency model (Pool scales reads, writes
serialise, transactions stay on the writer — PG read-committed
default).

## What "drop-in" means here

Drop-in = **your unmodified PG schema + your unmodified
application + your unmodified test suite, on SPG, all green**.
Not "you can rewrite to be SPG-compatible" — no rewrite.

Concretely, every PG feature in this matrix must continue to
work across SPG releases, and SPG CI gates a regression here as
release-blocking:

- Type system: every column type in [`PG_MIGRATION.md`](../PG_MIGRATION.md#data-types)
  marked ✅ — `BIGINT` / `BIGSERIAL` / `NUMERIC(p,s)` / `TEXT` /
  `BOOLEAN` / `TIMESTAMPTZ` / `JSON` / `JSONB` / `BYTEA` /
  `TEXT[]` / `INT[]` / `BIGINT[]` / `tsvector` / `tsquery` /
  `VECTOR(N)` (incl. `USING SQ8` / `USING HALF`) / `UUID` /
  `DATE` / `INTERVAL`.
- DDL: `CREATE TABLE` with FKs (4 referential actions), CHECK
  constraints, `BIGSERIAL` inline PK, multi-column indexes,
  `USING ivfflat` / `USING hnsw (… vector_cosine_ops)`,
  `CREATE EXTENSION` accepted as no-op, `CREATE TYPE … AS ENUM`,
  `CREATE DOMAIN`, `CREATE VIEW` / `CREATE MATERIALIZED VIEW`.
- DML: multi-row `INSERT ... VALUES (...), (...)`, `INSERT ...
  ON CONFLICT (cols) DO { NOTHING | UPDATE SET ... }`,
  `INSERT/UPDATE/DELETE ... RETURNING ...`.
- Queries: full `SELECT` shape — JOINs (incl. `LATERAL` /
  cross / full-outer-rewritten), CTEs incl. `WITH RECURSIVE`,
  window functions, correlated subqueries, `GROUP BY ALL`,
  `DISTINCT [ON]`, `UNION` / `UNION ALL`,
  `EXISTS` / `IN (subq)`.
- Transactions: `BEGIN` / `COMMIT` / `ROLLBACK` / `SAVEPOINT`,
  `RELEASE SAVEPOINT`, `ROLLBACK TO SAVEPOINT`. PG
  read-committed isolation by default.
- Full-text search: `to_tsvector`, the four query
  constructors (`plainto_tsquery`, `to_tsquery`,
  `phraseto_tsquery`, `websearch_to_tsquery`), `@@`, `ts_rank`,
  `ts_rank_cd`, real GIN inverted index.
- PL/pgSQL: `CREATE FUNCTION ... LANGUAGE plpgsql AS $$ ... $$`
  + `CREATE TRIGGER ... FOR EACH ROW EXECUTE FUNCTION fn()`.

## Backup + PITR

Drop-in PG users expect WAL-based PITR. SPG v7.18 ships the four
subcommands matching that expectation: `spg backup-pitr`,
`spg verify-pitr`, `spg pitr-restore`, `spg prune-pitr`. Default SLA:

- **RPO ≤ 1s** — every commit fsyncs to the WAL before returning
- **RTO ≤ 10min** — replay = snapshot read + WAL apply
- **Retention 24h** — `SPG_PITR_RETENTION_HOURS=24` default

External archival rides on `SPG_PITR_ARCHIVE_CMD` (same loud-failure
semantics PG's `archive_command` has). Full operator playbook in
[`PG_MIGRATION.md`](../PG_MIGRATION.md#backup--pitr-v718).

## Verify it yourself — `scripts/dropin-acceptance.sh`

```sh
# Default — the 35-case PG dialect panel against the latest
# published SPG image.
scripts/dropin-acceptance.sh

# With your own schema or your team's init-schema.sql added on
# top — your file passes = SPG drops in for your app.
scripts/dropin-acceptance.sh \
    --fixture path/to/your-pg-extensions.sql \
    --fixture path/to/your-init-schema.sql
```

Output: markdown report (default `./dropin-acceptance-report.md`)
with per-case pass/fail + first ERROR line on any failure.
Exit code: 0 all pass / 1 any fail / 2 harness error — wire it
straight into your CI.

### Migrating data: `spg import` takes stock pg_dump output

v7.22 — an **unmodified** `pg_dump` of your database (default
format with `COPY … FROM stdin` data blocks, or `--column-inserts`)
loads straight into an embedded catalog, atomically:

```sh
pg_dump --no-owner --no-privileges mydb > dump.sql
spg import --db ./mydb.spgdb --file dump.sql
```

PG 18 emission shapes (`\restrict` wrappers, named inline NOT NULL
constraints, identity columns, `UNIQUE NULLS NOT DISTINCT`,
schema-qualified types/opclasses) parse as-is; serial/identity
columns keep numbering after import. The dump-compat gate loads
every fixture through BOTH the wire and this import path on every
release.

## Current fixtures (regressions are release-blocking)

| Fixture | Source | What it proves |
|---|---|---|
| [`scripts/fixtures/mailrs-init-schema-v1.7.142.sql`](../scripts/fixtures/mailrs-init-schema-v1.7.142.sql) | mailrs `develop @ v1.7.142` | mailrs's live production schema (~260 lines, post-D-pre cleanup) loads cleanly on SPG. |
| [`scripts/fixtures/mailrs-pg-extensions.sql`](../scripts/fixtures/mailrs-pg-extensions.sql) | mailrs `develop @ v1.7.142` | `CREATE EXTENSION vector` accepted as no-op (SPG ships VECTOR builtin). |

When a real customer (you?) brings their PG schema, drop the
file into `scripts/fixtures/` and PR it — it becomes a
permanent regression target in SPG CI.

## Carve-outs — what's NOT in the drop-in promise

These are out of scope, as [`PG_MIGRATION.md`](../PG_MIGRATION.md) § A7
also records:

- Multi-master / quorum replication
- Full `pg_catalog.*` introspection (the subset Rails/ActiveRecord, sqlx
  and `pg_dump` read works; full coverage isn't promised)

One difference is on purpose: pgvector's `vector` and `halfvec` and
hstore's `hstore` are built in, and can be used without
`CREATE EXTENSION` (PostgreSQL refuses them with 42704,
`type "vector" does not exist`, until the extension is created).
`CREATE EXTENSION vector` / `CREATE EXTENSION hstore` is still accepted,
and adds the extension's rows to `pg_extension`, `pg_type` and
`pg_proc`, which `pg_dump` reads.

A table written over the MySQL protocol can hold MySQL's all-zero date
(`0000-00-00`), which no PostgreSQL `date` or `timestamp` can be. Reading
one over the PostgreSQL protocol, in `COPY … TO` or through `pg_dump`
fails with SQLSTATE `22008` and names the column;
[`MYSQL_DROPIN.md`](MYSQL_DROPIN.md) says how to find and replace them.

SPG keeps only tables, sequences and views in a session's temporary
namespace. When `pg_temp` is the first schema of the search path
(`SET search_path = pg_temp, public`), PostgreSQL creates every object a
CREATE names without a schema there, as a temporary object. SPG does that
for `CREATE TABLE`, `CREATE SEQUENCE`, `CREATE VIEW`, `CREATE TABLE AS`
and `SELECT INTO`, and refuses the other kinds with SQLSTATE 0A000
(`temporary functions are not supported`, and so on): collations,
functions and procedures, domains, types, aggregates, operators, text
search configurations and dictionaries, conversions, statistics objects
and materialized views. The same CREATE with an explicit `pg_temp.`
schema is refused the same way. Put `pg_temp` later on the path, or name
a permanent schema, to create these objects.

A record assigned to a column of a composite type is refused in fewer
cases than PostgreSQL 18.6 refuses it. In the cases below SPG fits the
record to the column's type field by field and stores it, or reports a
value that does not fit (22001), where PostgreSQL refuses the statement
whatever the values are:

- a scalar subquery that answers a whole row of a derived table or a
  CTE, `INSERT INTO t VALUES (1, (SELECT x FROM (SELECT …) x))`: 42846,
  `cannot cast type record to …`;
- a cast to the type of such a row passed on by a derived table,
  `SELECT s.x::a FROM (SELECT x FROM (SELECT …) x) s`: 42846, the same
  message (SPG fits it as an explicit cast, which cuts a long string);
- `ARRAY[x]` over such rows, given to a column of an array of the type:
  42804, `… is of type a[] but expression is of type record[]`;
- a record of another row type: a column of another composite type, a
  view's whole row, or a cast to another type (`ROW(…)::other`): 42804,
  `column "r" is of type a but expression is of type other`. A view's
  row under an alias that the view itself reads a relation by
  (`FROM vw a` over `SELECT * FROM a`) is refused, with 42846.

`INSERT … SELECT` of a derived table's, a VALUES list's or a CTE's whole
row, or of a column that passes one on, is refused as PostgreSQL refuses
it (42846). A UNION of a table's rows and such rows is refused too, with
42846 where PostgreSQL reports 42804, `UNION types a and record cannot be
matched`.

For an extension name unavailable in the current build, SPG can accept
`CREATE EXTENSION` and record the name in `pg_extension` so a dump can
restore. It warns that the extension is "not provided by this build".
The catalog entry supplies none of the extension's functionality.

A statement that read a built-in type name as a user type or a
relation's row type of the same name (`int4range` read as `s.int4range`
under `SET search_path = s, pg_catalog`) is read again once that type or
relation is dropped: a prepared statement (PREPARE, or Parse on the
wire) then answers as the built-in type. PostgreSQL 18.6 keeps the plan
it made and fails it with SQLSTATE XX000 (`cache lookup failed for
type …`) or keeps reading the dropped type, until the statement is
prepared again. Likewise a PL/pgSQL statement already run reads a type
created later under an unchanged search path on its next run, where
PostgreSQL 18.6 keeps its plan for the rest of the session.

With `check_function_bodies = off`, PostgreSQL still parses and binds a
`BEGIN ATOMIC` / `RETURN` body and refuses a name that does not exist;
SPG makes the function and reports the name at the first call. With the
setting on (the default) both refuse a `BEGIN ATOMIC` body that calls a
function that does not exist at CREATE.

SPG does not use PostgreSQL's `postgresql.conf` or `pg_ident.conf`.
`SHOW config_file` and `SHOW ident_file` return empty strings.
`SHOW hba_file` returns the configured authentication file path when
`SPG_HBA_FILE` is set, and an empty string otherwise.

A REPEATABLE READ block that runs an `UPDATE` or `DELETE` on a row that
another session has changed and committed since the block's snapshot gets
SQLSTATE 40001, as in PostgreSQL, but not always from the statement. SPG may
answer the `UPDATE` or `DELETE` with success and fail the `COMMIT` with
40001. Nothing of the block stays then. A retry loop has to wrap the
`COMMIT` too, and run the whole block again from `BEGIN`.

A feature that is neither in the drop-in promise nor in this list is a
gap.

## Upgrading a database that calls `position(a, b)`

`position(a IN b)` is the form to write. As in PostgreSQL 18.6,
`position(a, b)` with the name bare is a syntax error at the comma, and
`"position"(a, b)` and `pg_catalog.position(a, b)` call the function, whose
string comes first. SPG 9.1.0 read all three as `position(a IN b)`. A
database it wrote keeps that meaning after an upgrade in place.

Before you dump such a database with SPG 9.2 and restore it, here or into
PostgreSQL, look through the routines that run `EXECUTE` or `PREPARE`: the
strings they execute are not rewritten, and after the restore they are read
as PostgreSQL reads them. The [changelog](../CHANGELOG.md) has the query that
lists these routines, and what to look for in each.

## How regressions are caught

SPG repo's `.github/workflows/ci.yml` runs
the harness on every push to develop and uploads its markdown
report as a CI artifact.

Regression policy: any case that flipped from ✅ to ❌
between releases is a release blocker (the gate stops master /
release tagging until the dialect work to restore the case
lands).
