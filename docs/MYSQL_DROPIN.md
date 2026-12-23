# MySQL drop-in support — current state

> **Re-measured 2026-08-23 against v7.38.18.** This page said "partial
> as of v7.17.0 and a roadmap item for v7.18+" for twenty-one versions
> after that stopped being true. Every `partial` and `pending` cell in
> the table below was executed against the current build and **all ten
> now work**, and both items the "what needs to happen" section asked
> for shipped in v7.38.16 and v7.38.17. The old text is replaced rather
> than annotated, because a page a MySQL user reads to decide whether to
> evaluate SPG is not the place for a historical note.

## Current state — `mysqlwire` protocol (v7.17)

The v7.17 epic shipped a full MySQL 8 / MariaDB 11 wire
protocol shim:

- Handshake protocol — `caching_sha2_password` (the MySQL 8
  default, the fast-path SHA256 XOR proof) and
  `mysql_native_password` legacy auth.
- Query path — `COM_QUERY` simple query, `COM_STMT_PREPARE` /
  `COM_STMT_EXECUTE` / `COM_STMT_RESET` / `COM_STMT_CLOSE` for
  prepared statements, binary-format row data.
- Admin commands — `COM_PING`, `COM_QUIT`, `COM_INIT_DB`,
  `COM_STATISTICS`, `COM_FIELD_LIST`, the SHOW family
  (`SHOW DATABASES` / `SHOW CREATE TABLE` / `SHOW INDEXES` /
  `SHOW STATUS` / `SHOW VARIABLES` / `SHOW PROCESSLIST`).
- Table maintenance — `ANALYZE`, `CHECK`, `OPTIMIZE`, `REPAIR` and
  `CHECKSUM TABLE` answer MySQL's result sets. `OPTIMIZE` frees dead
  rows and refreshes statistics, `CHECK` compares the rows with the
  table's layout and looks up each row in cold storage whatever its
  options, and `REPAIR` does nothing, as on an InnoDB table.
  `CHECKSUM` gives MySQL's number for the same rows, and refuses a
  table with a functional index, a character set other than `utf8mb4`,
  `utf8mb3`, `latin1`, `ascii`, `ucs2` or the UTF-16 and UTF-32 ones,
  a type MySQL does not have, or a date or time outside MySQL's range.
  A time column that declares no precision, such as one a PostgreSQL
  client made, counts each whole-second value as a `DATETIME` and each
  value with a fraction of a second as a `DATETIME(6)`.
- `CREATE TABLE … SELECT` gives a column made by a bare
  `CAST(… AS DATETIME)` or `CAST(… AS TIME)` no digits of a second, as
  MySQL does. A time column the query computes otherwise, such as
  `NOW()`, a time function over a string literal or a `UNION` whose
  branches declare none, declares no precision and keeps the fraction of a second a later `INSERT`
  writes, where MySQL rounds it to the column's precision.
- SSL upgrade via `CLIENT_SSL` capability bit.

Clients, and what each claim rests on. v7.40.11 rewrote this list:
it used to say "confirmed-working clients (each verified by an e2e
test)" and name six, while the only client any test ran was the
`mysql` CLI. When a JDBC driver was finally run against 7.40.10 it
could not open a connection at all — Connector/J reads nineteen system
variables in one statement before it hands back a `Connection`, and
seven of them did not exist. A list that names a client nothing runs
is a claim, not a result.

Exercised by the release acceptance panel, against the published
image, on every release:

- `mysql` CLI 9.7.2 — the official image, dialect and collation cases
- `mariadb` CLI 12.3 — its own expectations, not a second name for
  MySQL's
- JDBC `mysql-connector-j` 9.4.0 — connect, `getGeneratedKeys()`,
  prepared statements, rollback, `DatabaseMetaData.getColumns()`

Exercised by tests over the wire, but not by the driver itself:

- the statement Connector/J opens every connection with, captured
  from MySQL 9.7.2's own `general_log`
  (`crates/spg-server/tests/e2e/e2e_mysql_variable_surfaces_v7411.rs`)

Reported working and NOT gated here — treat as unverified by this
project:

- Python `mysql.connector` / `pymysql`
- Go `go-sql-driver/mysql`
- MariaDB Connector/J, Connector/Node.js
- Rust `sqlx` MySQL backend

Enable with the `SPG_MYSQLWIRE_ADDR` env var on the SPG
container:

```sh
docker run -d \
    -p 3306:3306 \
    -e SPG_MYSQLWIRE_ADDR=0.0.0.0:3306 \
    goliakk/spg:7.17.0
```

The image's PG-wire on `5432` and SPG-native on `5544` stay up
in parallel; one server speaks all three protocols.

## MySQL dialect coverage — measured v7.38.18

The wire shim accepts MySQL clients and the engine speaks the MySQL
dialect when the session is in it. Each row below was executed against
v7.38.18 on 2026-08-23.

| Area | Status | Notes |
|---|---|---|
| `CAST(x AS UNSIGNED INTEGER)` / `SIGNED` / `UNSIGNED` | ✅ | All three spellings (was `partial`) |
| `AUTO_INCREMENT` inline | ✅ | |
| `INSERT … ON DUPLICATE KEY UPDATE` | ✅ | The MySQL spelling, not only PG's `ON CONFLICT` (was `partial`) |
| `REPLACE INTO` | ✅ | (was `pending`) |
| `LIMIT N OFFSET M` / `LIMIT M, N` | ✅ | Both spellings |
| `IFNULL` / `IF()` / `DATE_FORMAT` | ✅ | `DATE_FORMAT('2026-08-23'::date, '%Y/%m/%d')` → `2026/08/23` (was `partial`, "spotty") |
| `mysqldump` output as-is | ✅ | The dump-compat gate runs MySQL and MariaDB dumps of four apps each on every release |
| Collation semantics (`utf8mb4_*`) | ✅ | v7.38.13–18: case folding, `PAD SPACE` vs `NO PAD`, and index keys that agree with the scan |
| `SHOW WARNINGS` / `SHOW COUNT(*) WARNINGS` / `@@warning_count` | ✅ | v7.38.17–18, including the diagnostics area's lifetime |

A MySQL session also accepts PostgreSQL's cast `expr::type`, as in
`SELECT flag::INT FROM t`, which MySQL refuses with error 1064.

### SELECT warning counts in SPG 9.2

After `SELECT CAST('7x' AS SIGNED)`, clients receive one warning in the
result terminator and can read warning 1292 with `SHOW WARNINGS`. SPG
9.1.0 returned 7 with a warning count of zero and an empty `SHOW WARNINGS`
result.

### `POSITION(a, b)` in SPG 9.2

As in MySQL 9.7.2, `POSITION` takes `IN`: `POSITION('ll', 'hello')` is error
1064, and `POSITION('ll' IN 'hello')` is 3. SPG 9.1.0 accepted the comma and
answered 3. Views, defaults, generated columns, checks and functions that
9.1.0 stored with a comma keep their answers after an upgrade in place. In
backquotes the call is error 1630 in MySQL; in SPG it is a function whose
string comes first: `` `position`('hello', 'll') `` is 3.

### `UPDATE … SET col = NULL` on a NOT NULL column in SPG 9.2

When `sql_mode` names neither `STRICT_TRANS_TABLES` nor
`STRICT_ALL_TABLES`, the column takes MySQL's implicit value for its type
and each row raises warning 1048, as MySQL 9.7 does: 0 for a number, an
empty string, `0000-00-00` for a `DATE`, `0000-00-00 00:00:00` for a
`DATETIME` or `TIMESTAMP`. In strict mode the statement still fails with
error 1048. SPG 9.1.0 refused it in every mode.

When the `UPDATE` fails outside strict mode, SPG omits assignment warnings
(1048, 1265, 1364) and warnings from rows skipped by `UPDATE IGNORE` from
`SHOW WARNINGS`. MySQL 9.7 can retain assignment warnings from a failed
update. In MySQL 9.7.4, a duplicate-key failure can list those warnings
followed by error 1062, and a failing scalar subquery can list error 1242
between two 1048 warnings. SPG still lists expression warnings such as
1292 and 1365, followed by the statement error. Both servers send the
statement error in the error packet.

In a three-row comparison with MySQL 9.7.4, an ordinary `UPDATE` over the
MySQL text protocol assigned `NULL` to a different `NOT NULL` integer
column for each ID (1 → `a`, 2 → `b`, 3 → `d`) in an explicit transaction
with `sql_mode = ''`. Without a trigger, both servers reported three 1048
warnings for each tested order (`ORDER BY id ASC` and `DESC`). The row-level
`AFTER UPDATE` trigger inserted an audit row and then rejected ID 2
using `SIGNAL` on MySQL and `RAISE EXCEPTION` in PL/pgSQL on SPG.
With ID 2 excluded, both servers made the same target and audit changes.
MySQL kept two 1048 warnings, while SPG reported no diagnostics.
With ID 2 included, MySQL listed two 1048 warnings (`a`, `b` for `ASC`
and `d`, `b` for `DESC`) followed by error 1644 (`45000`). SPG returned
error 1064 (`42000`) with an empty diagnostics area. On both servers, the
failed statement rolled back all target changes and trigger-written audit
rows before the explicit transaction rollback.

The all-zero date and time are stored as they are, and MySQL clients and
`mysqldump` read them back. PostgreSQL has no such date. A PostgreSQL
client that reads one gets SQLSTATE `22008`, and so does `pg_dump` of the
table:

```text
ERROR:  MySQL zero date '0000-00-00' in column "d" cannot be represented as date
```

Other columns and other rows of the table stay readable. To make the
column readable from PostgreSQL, set those values over the MySQL protocol
to a date your application accepts:

```sql
SET sql_mode = '';
UPDATE t SET d = '1970-01-01' WHERE d = '0000-00-00';
```

No setting turns the error into a substitute date.

When `sql_mode` holds `NO_ZERO_DATE`, a zero date written to a `DATE`,
`DATETIME` or `TIMESTAMP` column from anything but the column itself (a
literal, an expression, a subquery, `DEFAULT`, `INSERT … SELECT`, an
expression or `DEFAULT` in an `ON DUPLICATE KEY UPDATE` assignment) fails with error 1292 in strict
mode and is stored with warning 1264 otherwise, as in MySQL 9.7. These
answers differ from MySQL 9.7.4:

- The row number in those messages is the row's place in `VALUES`.
  MySQL reports row 2 for a single row whose value holds a subquery, and
  for some rows of a multi-row statement.
- A partitioned table is written one partition at a time, in the order
  of the partitions' names. When rows in two partitions fail, SPG reports
  the row of the first partition written, and in a non-strict mode lists
  the warnings in that order. MySQL reports the first row. When the
  partitions are chosen by a zero date key, MySQL also gives a 1292 for
  it; SPG gives the 1264 alone. In strict mode, when a row's zero date
  is refused while partitions are chosen, MySQL reports row 1; SPG
  reports the place of the row that holds it.
- A zero date literal on the right of an `ON DUPLICATE KEY UPDATE`
  assignment, such as `ON DUPLICATE KEY UPDATE d = '0000-00-00'`, is
  refused in every mode with a date/time field value out of range
  error. MySQL stores it with warning 1264 when strict mode is off.
- A multi-table `UPDATE` that gives a column its own value, such as
  `UPDATE z, y SET z.d = z.d WHERE z.id = y.id`, succeeds without a
  warning. MySQL fails with 1292 on some of these statements (with a
  `WHERE`, a `JOIN` or a self-join) and warns 1264 in a non-strict mode;
  which ones depends on its plan.

### What the previous version of this section asked for

All of it shipped:

1. **A MySQL fixture in `scripts/dropin-acceptance.sh`** — landed. The
   script runs a MySQL panel and a MariaDB panel, each with its own
   expectations, against a MySQL client image.
2. **A `--dialect mysql` panel** — landed in v7.38.17. Before it, the
   `corpus/mysql/` fixtures had been running in **PostgreSQL dialect**
   since they were created: the runner had no notion of a dialect, so
   those files asserted that MySQL *syntax* parses and nothing about
   MySQL *semantics*. A `dialect` directive and an axis registry now
   fail the run if the MySQL-semantics × index-present intersection is
   ever empty again.
3. **A MySQL acceptance customer** — still open, and the only one. It is
   a request for a real application, not an engineering task.

If you are a MySQL user evaluating SPG, file an issue with your schema —
`scripts/dropin-acceptance.sh --fixture your-schema.sql --dialect mysql`
produces a yes/no.

## Verify it yourself

```sh
# Start SPG with the mysql wire listener enabled.
docker run -d \
    --name spg-mysql-trial \
    -p 3306:3306 \
    -e SPG_MYSQLWIRE_ADDR=0.0.0.0:3306 \
    goliakk/spg:7.17.0

# Connect with any MySQL client.
mysql -h 127.0.0.1 -P 3306 -u spg -e "SHOW DATABASES"

# Run your app's init schema.
mysql -h 127.0.0.1 -P 3306 -u spg < your-init-schema.sql
```

## Migrating data: `spg import` takes stock mysqldump output

v7.22 — an **unmodified** `mysqldump` (or `mariadb-dump`) file,
schema AND data sections, loads straight into an embedded catalog:

```sh
mysqldump -u root -p mydb > dump.sql
spg import --db ./mydb.spgdb --file dump.sql
```

The data sections work as emitted: `/*!40000 …*/` executable
conditional comments (FOREIGN_KEY_CHECKS off, DISABLE/ENABLE KEYS),
`LOCK TABLES` wrappers, multi-row INSERT packing, and — the subtle
one — MySQL backslash string escapes (`\'`). SPG switches its
string-literal lexing per session on the dump's own `SET sql_mode`
preamble, so MySQL escapes and PG's literal-backslash semantics
coexist without flags. The dump-compat gate loads mysql:8.4 and
mariadb:11.4 fixtures (schema and with-data) through `spg import`
on every release.

Note: feeding mysqldump DATA through **psql** does not work — psql
itself splits statements with PG string rules and shreds
backslash-escaped INSERTs before they reach any server. That's a
transport property, not an SPG gap; use `spg import` or the mysql
wire listener.

If it loads, you're drop-in. If it doesn't, the harness will
soon (T11+ MySQL panel) tell you which clause SPG needs to
add — and a fixture PR keeps the coverage from regressing once
we ship it.
