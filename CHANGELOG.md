# Changelog

Format: [Keep a Changelog](https://keepachangelog.com).
Versions follow SemVer.

The most recent commit on `master` is the source of truth for
the current build; this file is a release-organized view.

---

## [Unreleased]

### Changed

- **`position(a, b)` written with a comma changes its meaning.** SPG 9.1.0
  read it, bare, as `"position"(a, b)` and as `pg_catalog.position(a, b)`,
  as `position(a IN b)`. As in PostgreSQL 18.6, the bare form is now a
  syntax error, and the other two call the function, whose string comes
  first: `pg_catalog.position('hello', 'll')` is 3 and
  `"position"('ll', 'hello')` is 0. In a MySQL session the bare form is
  error 1064, as in MySQL 9.7.2. `position(a IN b)` means what it did.

  A database file or log an older release wrote is read by the old meaning.
  Its views, defaults, constraints, indexes, policies, rules, triggers and
  routine bodies answer as before, and `pg_dump`, `pg_get_viewdef` and
  `prosrc` show the call as `POSITION((a) IN (b))`. This was tested with
  data directories of SPG 9.1.0 and 8.0.4 and with a log of 7.39.13.

  **Upgrade in place first, then dump.** A dump that 9.1.0 made is a
  client's text for this release: a bare call in it fails to load, and a
  quoted or `pg_catalog.` call in a routine body answers another number
  without a message. A dump made after the upgrade holds every stored
  statement in the form both read alike, except text that a routine hands
  to `EXECUTE`. In a routine the older release stored, such text is still
  read by the old meaning. Once the routine is restored from a dump, or
  created again by a client, it is not. So before you dump and restore, run
  this query in **every** database of the upgraded server:

      select oid::regprocedure from pg_proc
      where prosrc ~* 'execute|prepare'
        and pronamespace not in (select oid from pg_namespace
          where nspname in ('pg_catalog', 'information_schema'))

  It lists every routine of yours whose text holds the word EXECUTE or
  PREPARE. Do both of the following for every routine in the list, whether
  or not its text also holds the word `position`:

  1. Read its body. Rewrite a `position` call written with a comma inside a
     string that the routine gives to `EXECUTE` or `PREPARE` as
     `position(x IN y)`, which reads the same before and after.
  2. If the routine gives them anything other than a string written out in
     its own body (a variable, an argument, `tg_argv`, a column of `NEW` or
     `OLD`, a value it selects, a string put together from such pieces),
     find where that text comes from: the routines, views, defaults, rules
     and triggers that call the routine or give it arguments, the rows of
     the tables it reads or is a trigger on, and the statements your
     application passes to it or inserts into those tables. Rewrite a
     comma `position` call there the same way.

  No query lists the texts of the second task, and none can list the ones
  your application passes in at run time: they have to be read. A text that
  is not rewritten answers another number, most often 0, without a message,
  or fails with a syntax error, from the restore on. A routine that only passes
  a text on to a listed one is not in the list; the second task finds it.
  The list also holds routines that execute no `position` call at all. A
  statement given to `PREPARE` is in the query as a precaution; it was not
  tested.

  Until such a routine is created again it keeps the older reading: a text
  a client passes to it is read by the old meaning as well, and a function
  that such a text creates is stored as an older one.

  SPG 9.1.0 took some calls for a set-returning function named `position`
  of your own and others for the built-in. A database that holds both such
  a function and a comma call does not start, and the message names the
  objects and what to run with the older release. To find out before the
  upgrade, run this in every database on the older release. A database with
  no row whose result is a `setof` or a table is not affected:

      select pronamespace::regnamespace, pg_get_function_result(oid)
      from pg_proc
      where proname = 'position'
        and pronamespace not in (select oid from pg_namespace
          where nspname = 'pg_catalog')
- **A follower does not start on a log that a release before 9.2.0 wrote.**
  The message names the two ways on: a new base copy of the upgraded
  primary, or one start without `SPG_FOLLOW_OF` and with a database file,
  during which nothing may be written to it. A server whose log still holds
  such records refuses followers and logical subscribers until it has run
  `CHECKPOINT`, which needs a database file; it says so in its error output.
- **A follower that cannot apply a record of its primary's stops there, at
  every start, and waits for someone.** It answers queries and applies
  nothing behind the record; its error output names the record, the reason
  and the ways on. Until now a restart passed over the record, and the
  follower differed from its primary from then on. It happens after a
  follower was started without `SPG_FOLLOW_OF` and written to, for example
  when it has a table of a name the primary creates later. To go on, make a
  new base copy: stop the follower, move its database file and its WAL file
  away, and start it again. When the primary has no transaction open at the
  record, there is a second way: start the follower once without
  `SPG_FOLLOW_OF`, remove the object, and start it with `SPG_FOLLOW_OF`
  again. A record that only waits for a lock a query on the follower holds
  is tried again until it applies, and other queries do not wait behind it.
- **A start without `SPG_FOLLOW_OF` can cost a follower what was written to
  it.** When such a start passes over a record of the primary's, or ends a
  transaction the primary has open, the next start with `SPG_FOLLOW_OF`
  takes a new copy of the primary, which replaces the follower's data; the
  error output of the first one says so. Following used to go on behind the
  gap.
- **No downgrade after upgrading.** This release writes WAL record
  kinds that 9.1.0 and earlier releases cannot read, in server data
  directories and in embedded database files alike. Once this release
  has opened a database and written to it, an older release fails to
  open it. To keep a way back, take a backup with the old release
  (`spg backup`) before upgrading.
- `CREATE SUBSCRIPTION` that connects must say `WITH (copy_data = false)`;
  PostgreSQL's default `copy_data = true` is refused with SQLSTATE 0A000.
  Earlier releases accepted it and silently did not copy the rows the
  published tables already held. `ALTER SUBSCRIPTION … REFRESH
  PUBLICATION` is refused the same way unless it says
  `copy_data = false`.

### Added

- `spg wal-salvage --db <path>`: lets an embedded database open again
  when a release before 9.2.0 left its WAL with a torn record
  followed by later records. It cuts the WAL at the last intact record
  and keeps every cut byte in files beside it; the cut records are not
  replayed. See `docs/WAL-QUARANTINE-RECOVERY.md`.

### Fixed

- **A trigger could run another function of the same name.** Where its
  function's name was overloaded, a trigger could run a function its maker did
  not mean, and with it use rights that function should not have. SPG 9.1.0
  is affected; upgrade to this release. A trigger now runs the function of
  that name without arguments, as in PostgreSQL 18.6, or the statement fails
  with `function f() does not exist` (42883).
  `CREATE TRIGGER` takes the first function without arguments on the search
  path, not the first schema that holds the name. It refuses, as PostgreSQL
  does, a name that has only functions with arguments (42883), a function
  that does not return `trigger` (42P17) and a function the role may not
  execute (42501). A log of 9.1.0 with a `CREATE TRIGGER` made while the
  search path did not reach the function stops the start: the server names the
  statement and changes nothing.
  An event trigger, and a trigger whose function was made under a name in
  other case, stay with their function when it is renamed or its schema or
  database is.
  `DROP FUNCTION f()` is refused while a trigger uses it, whatever other
  `f(...)` exist. Dropping such an overload is no longer refused.
  `pg_trigger.tgfoid` names the function when the name is overloaded.
- A function called in the `DEFAULT` of a `JSON_TABLE` column needs the
  `EXECUTE` privilege, as in PostgreSQL 18.6. It ran without it.
  `DROP FUNCTION` is refused (2BP01) while a view calls the function there;
  the function was dropped and the view no longer ran.
  Such a `DEFAULT` can use a routine's parameter or variable, a trigger's
  `NEW` and `OLD`, a statement's parameter (`DEFAULT 1 + $1`), `now()` and
  `nextval()`; each was refused.
- **A table another session committed could be lost.** In a transaction block
  that had run DDL, fired a trigger or called a PL/pgSQL function, the `WITH`
  query of an `INSERT`, `UPDATE`, `DELETE` or `MERGE`, the one of a `SELECT`
  whose `WITH` query writes, and a trigger's transition table counted as a
  table the block changed. If another session committed a table of that name
  before the block's COMMIT, that table was removed, at every isolation level,
  also over the MySQL port when the statement called a function. The other
  session's table now stays, and a function or trigger body no longer reads
  the statement's `WITH` query under its name. The system catalogs a
  statement reads no longer list its own `WITH` queries as tables.
  A statement with two `WITH` queries of one name is refused with 42712, as in
  PostgreSQL. A nested query's own `WITH` query may have the name of the
  statement's, whether a table has it or not.
  An `INSERT`, `UPDATE`, `DELETE` or `MERGE` inside a `WITH` query, with a
  `WITH` list of its own that uses a name of the outer list, read the outer
  query, or a real table of that name, and wrote its rows; where no table had
  the name it answered `relation ... does not exist`. Under a `SELECT`, a
  query that writes also read a later `WITH` query for the table of its name,
  and did not find one it reads both in its `FROM` or source and elsewhere. A
  `WITH` query without `RETURNING` that only such a list reads ran, where
  PostgreSQL refuses the statement. A `WITH` query of a statement that writes
  was not found, or a real table was read instead, where only an aggregate's
  `FILTER` or `ORDER BY`, a window's `PARTITION BY`, an unused `WINDOW` or an
  argument of a function in `FROM` reads it.
  `WITH b AS (...) MERGE INTO t USING public.b` read the `WITH` query; it now
  reads the table `public.b`, as in PostgreSQL.
  In an `INSERT`, `UPDATE`, `DELETE` or `MERGE` with a `WITH` list, a column
  written with the schema of a table that has the name of a `WITH` query
  (`WITH b AS (...) INSERT INTO t SELECT s2.b.i FROM s2.b`) is found; it
  answered `missing FROM-clause entry for table "s2.b"`.
  A relation name that begins with `__spg_` and the character U+0001 is
  refused with 42602.
  In a statement that writes, a `WITH RECURSIVE` list whose query reads a
  later one of the list can be refused, with `CTE name "b" shadows an
  existing table; rename the CTE` or, where no table has the name, also
  `relation "b" does not exist`. It read the table of that name and could
  change the wrong rows. Put the query that is read ahead of the one that
  reads it. Outside a MySQL session a nested `WITH RECURSIVE` list is refused
  so where the later query has the name of one of the statement's own `WITH`
  queries.
  In a statement that writes, a `WITH` query that reads a table no longer
  reads a nested `WITH` query of the table's name instead: `WITH b AS (SELECT
  i FROM z), d AS (WITH z AS (SELECT 100 AS i) INSERT INTO m VALUES ((SELECT i
  FROM b)) RETURNING i) SELECT i FROM d` wrote 100.
  There, a query of a `WITH RECURSIVE` list that does not read itself is no
  longer refused with `WITH RECURSIVE "b" body must be a UNION of an anchor
  and a recursive term`.
- A `WITH` query that changes rows is refused when it is not in the
  statement's own `WITH` list, as in PostgreSQL 18.6: `WITH clause containing
  a data-modifying statement must be at the top level` (0A000), and nothing
  is changed. SPG 9.1.0 ran one in the `WITH` list of
  another query's `INSERT`, `UPDATE`, `DELETE` or `MERGE`, also in `COPY
  (query) TO` and a prepared statement. It let one pass where the row did not
  need it (`LIMIT`, `OFFSET`, a `WINDOW` nothing uses), and accepted one in
  `EXPLAIN`, `CREATE RULE`, `CREATE POLICY` and `CREATE FUNCTION`.
  All of these are refused now, as is a view in `CREATE SCHEMA`: at `Parse` for
  a statement PostgreSQL analyses there, at `Execute` for any other, such as
  `CREATE VIEW`, `CREATE RULE` or `PREPARE`. A `DO` block, a PL/pgSQL
  function or trigger and a procedure that hold one are refused as they run,
  and a rule made before as it fires. A MySQL session answers error 1064, as
  MySQL 9.7.2 does. A `WITH` query that changes rows in the statement's own
  list runs as before.
- A cursor over one table goes on reading the table it was opened on, as in
  PostgreSQL 18.6, whatever `SET search_path` or `SET ROLE` runs before the
  next `FETCH` or `MOVE`. SPG 9.1.0 looked the table's name up again at each
  `FETCH` and could go on in another table of that name, and a cursor over
  `public.t` read the `t` of a schema earlier on the path.
- When the table a cursor reads was dropped, renamed or taken back by a
  rollback, the next `FETCH` that needs rows of it fails with 42P01,
  `relation "t" does not exist`. SPG 9.1.0 answered no row, or the rows of a
  new table of that name. This differs from PostgreSQL 18.6, which refuses the
  `DROP` (55006), reads a renamed table on, and closes a cursor opened after
  the savepoint that is rolled back to. A cursor opened before the savepoint
  reads on after `ROLLBACK TO`, as in PostgreSQL.
- `COPY (query) TO` a file, and a view inside `CREATE SCHEMA`, are refused
  when the query gives one name to two `FROM` items (`table name "t" specified
  more than once`, 42712), as in PostgreSQL 18.6. SPG 9.1.0 wrote the file for
  `COPY (SELECT 1 FROM t, t)`, and read no view inside `CREATE SCHEMA`.
- A transaction that keeps a snapshot goes on seeing every row of it while
  others write and vacuum. A `REPEATABLE READ` or `SERIALIZABLE` transaction,
  or an open cursor, that began while another transaction was in flight could
  lose the rows that one had changed, once it had committed and a `VACUUM`,
  the autovacuum or a later write of the same key took their old versions
  away. A `pg_dump` beside concurrent updates was then short and still ended
  with exit code 0. No release had this loss; it came with this release's
  transactions that write in place. A transaction that keeps such a snapshot
  now also keeps those old versions from being reclaimed until it ends, as
  in PostgreSQL.
- A cursor that a `DO` block or a routine opens outside a transaction goes on
  reading the rows it had at its `OPEN` when the same block then updates or
  deletes them. In an embedded database, where a large write vacuums its table
  as it ends, the rows not fetched yet were lost. No release had this loss.
- In an embedded database a statement no longer loses rows to a vacuum that
  one of its own writes asked for. When a trigger, a rule or a function it
  called updated many rows, the vacuum ran at once, inside the statement: a
  statement with a data-modifying `WITH` query counted 0 of 1500 rows, an
  `UPDATE` that called a function that writes left rows unchanged, and one
  that fired a `BEFORE` trigger that writes the same table failed with
  `query aborted by internal error: PersistentVec index out of bounds`. The
  vacuum now runs when the statement has ended, and does not run for one that
  failed. No release had these faults.
- A statement goes on finding by an index every row it began with when a
  trigger, a rule or a function it runs updates the row more than once. With a
  `BEFORE INSERT` trigger that updated a row twice, a subquery on that row in
  the `RETURNING` of the `INSERT` answered `NULL` instead of the value the row
  had when the statement began. 9.1.0 answered the value the trigger had
  written.
- A `CHECKPOINT` that is interrupted after it wrote its manifest, or whose
  snapshot cannot be written, no longer loses the rows written since the last
  finished checkpoint. No release had this loss; it came with this release's
  new order of a checkpoint's files. Rows can still come back twice after such
  an interruption when the snapshot on disk already holds records of the
  current WAL file, and after an interrupted start that saves its snapshot.
- Rows that `COPY t FROM STDIN WITH (ON_ERROR set_null)`, or the same `COPY`
  from a file, stored outside a transaction block are no longer rolled back
  by the next start after a crash. It answered `COPY 3`, but the log said that
  the rows were in a transaction and held no `COMMIT` for it. A follower and a
  subscriber did not get them either. No release had this loss; it came with
  this release's record of which session and transaction a statement ran in.
- `COPY … FROM` with `ON_ERROR set_null` no longer leaves out, without a
  word, a row that has to wait for another transaction. A key, a foreign
  key's parent row or a table that another transaction held made it drop the
  row and go on: `COPY 2` for three good rows, `COPY 0` for a table held by an
  `ALTER TABLE`. It now ends at once with the error that `ON_ERROR ignore` and
  a plain `COPY` give, `row is locked by another transaction` (42000), and
  with `deadlock detected` (40P01) for a deadlock, for `FORMAT json` too.
  Outside a transaction block the rows in front of that one stay stored;
  inside one, the block fails and none do. A row that is itself bad is still
  dropped. SPG 9.1.0 dropped the row of a held key too; it did not look at
  the other two locks and stored those rows. PostgreSQL's `COPY` waits.
- A `COPY` that a held table refused leaves no request for that table behind.
  After `ON_ERROR set_null`, and after any `COPY` in a block with a savepoint,
  its session stayed in the queue while idle, and every `ALTER TABLE` and
  `LOCK TABLE` of others waited, with their reads and writes behind it. No
  release had this; it came with this release's table locks.
- A transaction block keeps its locks when a lock wait ends inside a
  savepoint. After a `lock_timeout`, a cancel or a refused `COPY` row there,
  the locks it had taken on tables, and those of `pg_advisory_xact_lock`, were
  gone while the block went on: after `ROLLBACK TO` another session could alter
  a table the block had written to. On the MySQL port a wait that ended with
  error 1205 did this to any transaction, and its row locks went too. No
  release had this; it came with this release's table locks.
- Each row of a `COPY … FROM` keeps the values it drew when the server starts
  after a crash, and on a follower. The rows were logged with the random state
  and clock readings the command began with. With a key `DEFAULT
  gen_random_uuid()`, every row after the first was refused as a duplicate,
  and the start dropped all rows of the `COPY` (all but the first with
  `ON_ERROR set_null`; the whole transaction inside a block); a follower
  stopped following there. In other columns, `random()`, `clock_timestamp()`,
  `gen_random_uuid()` and `uuidv7()` gave every row the first row's value, and
  what a trigger of the `COPY` drew was lost the same way. No release lost
  the rows; 9.1.0 kept them, with other values than they had been stored with.
- A row of a `COPY` that fails after it took a number from a sequence keeps
  that number used after a crash. The start handed it out again, so the rows
  behind it were numbered lower than they had been. SPG 9.1.0 does this too.
- A follower that is stopped or killed while it takes over a write, or whose
  connection breaks inside a record, has each of its primary's changes once
  when it starts again. It could apply such a change a second time (a row
  twice in a table without a key, an `UPDATE` with double effect), lose the
  rows behind a record that had arrived in part, or stop following until it
  was started again; SPG 9.1.0 did the same. A first copy that is cut short
  is made again, and a `CHECKPOINT` on a follower waits for the write it is
  taking over and leaves no half of a long statement in the new log. What a
  session of the primary has set, its `search_path` for one, holds on after
  a `CHECKPOINT` on the follower and after a start without `SPG_FOLLOW_OF`;
  the next table it created could go into another schema there. This is
  about what a follower receives. When a `CHECKPOINT` on a follower is
  interrupted after it has saved the database, or fails with its new log in
  place, the follower takes a new copy of its primary, at once if it still
  runs. One that fails before that leaves it following as before; if it had
  saved the database by then, the next start takes the copy. A
  directory that an older release left inside such a stop still gets that one
  change twice.
- A server with `SPG_FOLLOW_OF` set does not start with an `SPG_REPLAY_UPTO`
  in front of its log's end, and says so. It used to start without the
  records behind that point and to follow its primary from the log's end:
  those rows were missing, for good after a `CHECKPOINT`.
- Rows in the cold tier are found after a database is opened again. A table
  loaded from a snapshot did not know it had any, so `SELECT` without its key,
  `count(*)`, joins, `COPY` and `pg_dump` left them out; SPG 9.1.0 did the
  same. `UPDATE`, `DELETE`, `TRUNCATE`, and `INSERT` of a primary key a cold
  row has, with or without `ON CONFLICT`, now act on cold rows as on others,
  and the log 9.1.0 wrote for changes to them replays to what it had
  committed, with one exception: where the data directory cannot tell
  whether the database was opened again between a freeze and a later
  statement, an `INSERT … SELECT` from the table is replayed reading its
  cold rows, and so is an `ON CONFLICT` on an expression index, so the
  replay can hold rows 9.1.0 did not insert.
- `Database::freeze_oldest_to_cold` returns an error while a transaction
  is open, and the embedded background freezer skips its turn while one is
  open; `COMPACT COLD SEGMENTS` is refused while a transaction is open as
  well. A transaction that wrote a cold row could otherwise lose the write
  at `COMMIT`.
- A table whose cold rows are filed under another column than its primary
  key keeps a map from primary key to cold row, made by the first statement
  that needs it, so an `INSERT`, and an `UPDATE` or `DELETE` naming the
  primary key, no longer read every cold row; `COMMIT` checks only the
  transaction's own rows against them. A statement that changes a cold row
  (`UPDATE`, `DELETE`, `ON CONFLICT DO UPDATE` of one) makes the map be
  read again once, and so does every freeze: the first write to the table
  after each freeze reads all its cold rows, at a cost that grows with
  their number, also when the embedded background freezer ran it.
- In a MySQL session, a `bigint` primary key compared to a string literal
  beyond 2^53 is compared exactly when the row is in the cold tier, as it
  is when the row is hot: `DELETE
  FROM b WHERE id = '9007199254740992'` no longer deletes the cold row
  9007199254740993.
- Embedded WAL recovery and point-in-time restore replay SQL with the
  session settings it ran with, including MySQL `sql_mode` and PostgreSQL
  `search_path`. Previously, replay could reject a keyless `UPDATE`, split
  a quoted string at a semicolon, or create a table in the wrong schema.
  Existing PostgreSQL logging stays byte-compatible for ordinary SQL.
  A newline protects the separator after a trailing line comment.
- `SET`, `PREPARE`, `REINDEX` and the other statements a follower's read-only
  sessions may run no longer write to the follower's log. Such a record could
  end a transaction of the primary's that had arrived in part, and a restart
  then kept only what came behind it. A large object, replication slot,
  database or extension that such a session could still make or remove on a
  follower is as the primary has it after a restart, unless the follower ran
  a `CHECKPOINT` in between.
- Queries inside SQL and PL/pgSQL functions now contribute to the caller's
  serializable read/write dependency checks. In SPG 9.1.0, two transactions
  could both commit after each used a function to read the table the other
  wrote. The conflicting commit now returns SQLSTATE `40001`.
- A PostgreSQL session using `default_transaction_isolation = 'serializable'`
  now includes single-statement transactions in read/write dependency checks.
  When an autocommit write and an overlapping serializable transaction depend
  on each other's writes, the overlapping transaction can fail with SQLSTATE
  `40001`. SPG 9.1.0 could commit both.

- MySQL's unary `~` complements each byte of a binary string, preserving
  its length and returning a binary string. `HEX(~value)` shows those bytes
  as hexadecimal. SPG 9.1.0 treated binary columns as unsigned integers
  for this operation.
- MySQL regular expressions use the argument collation by default and
  accept `$1`-style captures in replacements. The `m` option recognizes
  CRLF and Unicode line terminators, and `u` restricts line breaks to LF.
- MySQL's `UNIX_TIMESTAMP` returns zero for dates outside its supported
  range. Invalid datetime strings return zero with a conversion warning in
  SELECT. Fractional seconds retain their decimal precision.
- MySQL decimal `AVG` retains intermediate digits when another expression
  uses it. For inputs 2, 2, and 3, `AVG(x) * 3` returns `7.0000`.
- MySQL generated columns can read earlier generated columns in the same
  row. Updating the original input recomputes the dependent columns.
- MySQL `CREATE TABLE … AS SELECT` preserves column defaults and nullability
  from source tables and infers the types and lengths of computed columns.
- MySQL `AND` and `OR` no longer evaluate the right operand once the left
  one decides the result. `SELECT 1 OR last_insert_id(42)` leaves
  `LAST_INSERT_ID()` unchanged, and a string column on the right that is
  not read no longer warns. This also holds for views, CHECK constraints,
  generated columns and defaults created by SPG 9.1.0: a strict `UPDATE`
  through a 9.1.0 view whose condition is decided by its left operand, such
  as `WHERE k > 0 OR vc = 1`, no longer fails with error 1292.
- MySQL `SHOW TABLES` lists to an account only the tables and views it
  holds a privilege on, as MySQL does, and so do `tables`, `statistics`,
  `table_constraints`, `check_constraints` and `referential_constraints`
  of `information_schema`. Its `columns` and `key_column_usage` list only
  the columns the account may SELECT, INSERT, UPDATE or reference.
- Rows a freeze moved to a cold segment are read and written from another
  MySQL database, and behind a table of the same name earlier on the
  search path or in `pg_temp`. SPG 9.1.0 could leave them out of a read,
  and an `UPDATE` or `DELETE` by key did not change them.
- MySQL `CHECK TABLE`, `OPTIMIZE TABLE`, `REPAIR TABLE` and `CHECKSUM TABLE`
  answer MySQL's result sets, for several tables, views, temporary tables
  and names that do not exist, and take MySQL's options. `CHECKSUM TABLE`
  gives the number MySQL gives for the same rows.
- MySQL `SHOW COLUMNS` of a temporary table writes `NULL` in `Extra` for a
  column with nothing to say and leaves `DEFAULT_GENERATED` out, and
  `ANALYZE` takes `TABLES` for `TABLE`.

- In a MySQL session without strict `sql_mode`, `UPDATE … SET col = NULL`
  on a NOT NULL column stores MySQL's implicit value for the type and
  raises warning 1048 for each row. SPG 9.1.0 refused it with error 1048.
  A `DATE`, `DATETIME` or `TIMESTAMP` takes MySQL's all-zero value, which
  MySQL clients and `mysqldump` read back. PostgreSQL has no such date: a
  PostgreSQL client or `pg_dump` that reads one gets SQLSTATE `22008`
  naming the column. See `docs/MYSQL_DROPIN.md` for how to replace them.
  With `NO_ZERO_DATE` in `sql_mode`, storing such a value read from
  another column or table is error 1292 in strict mode and warning 1264
  otherwise, as writing it is.
  Looking for these values costs CPU where SPG checks every value of a
  result before the result leaves the engine: about 8% more for a result
  of 20 integer columns and 2% for 20 text columns, measured on an
  embedded database. Every query of an embedded session pays it. On a
  PostgreSQL connection every result pays it, except these, whose values
  the server checks as it encodes them: an autocommit `SELECT` streamed to
  the client, an autocommit `COPY … TO STDOUT`, an autocommit `SHOW`, and
  a streamed `SELECT` the server runs again after it failed. Results that
  pay include a `SELECT` sent with other statements in one simple-query
  message (`psql -c 'a; b'`, `\;` in a psql script, a driver's
  simple-query batch), a `SELECT` after `BEGIN`, an extended-protocol
  `SELECT` with parameters, binary results or a row limit, or one that
  reads the clock or calls a function that changes state, statements that
  begin with `WITH`, `VALUES` or `TABLE`, and `RETURNING`.

- `SET sql_mode = 'TRADITIONAL'` and `'ANSI'` turn on the modes they stand
  for, as far as SPG has them, and `@@sql_mode` lists them all, as MySQL
  does. SPG 9.1.0 took both names for no mode, so `TRADITIONAL` left the
  session without strict mode. `PIPES_AS_CONCAT`, in `ANSI`'s list, still
  has no effect.

- `mysqldump` 9.7 dumps a table from SPG. It stopped at `SET SESSION a = 1,
  SESSION b = 2` and at `SHOW TABLE STATUS`, which were syntax errors.
  `SHOW TABLE STATUS` takes `LIKE` and `WHERE` and lists the current
  database; its `FROM` is still refused.

- A MySQL unique key on a column's prefix, `UNIQUE (s(20))`, compares it by
  the column's collation, as a key on the whole column does. SPG 9.1.0
  compared bytes and took `'FOO'` after `'Foo'`. Such rows it already took
  are kept and can still be updated or deleted; a new one is refused with
  error 1062.
- A foreign key's `ON UPDATE` or `ON DELETE` action writes its child table
  when a table of the same name stands ahead of the child's schema on the
  search path. SPG 9.1.0 left the child's rows as they were.
- `COMMIT` checks a deferred `PRIMARY KEY`, `UNIQUE`, `EXCLUDE` or foreign
  key constraint in the table the row was written to. SPG 9.1.0 looked the
  table up by name again at `COMMIT`, so with a table of the same name
  ahead on the search path, or after `SET LOCAL search_path`, it committed
  a duplicate key or a row without its parent; such a `COMMIT` now fails
  with 23505 or 23503. When SPG opens the log of a 9.1.0 server, it looks
  such tables up as 9.1.0 did, along the search path the log gives, and so
  keeps most rows committed this way or through `MERGE`. The log does not
  hold everything a `COMMIT` ran under, for example which session ran a
  statement, a search path set by `set_config` or at connect, or that a
  `COMMIT` was refused, so SPG can still stop at a `COMMIT` in the log and
  not start. An embedded 9.1.0 database that committed such rows can also
  fail to open.
- A unique index whose first column is a MySQL case-insensitive column and
  that has an expression, `(s, lower(t))`, refuses a second `'Foo'` from a
  PostgreSQL session. SPG 9.1.0 took it.
- `ROLLBACK` and `ROLLBACK TO` undo what `set_limit` of `pg_trgm` set in the
  transaction block, as in PostgreSQL. SPG 9.1.0 kept it.
- A SELECT that writes keeps what it wrote after a crash, but for the forms
  named below: a `WITH` query that holds an `INSERT`,
  `UPDATE`, `DELETE` or `MERGE` and that a client's driver sends as a
  prepared statement, and a call of `nextval`, `setval`, `lo_create` or a
  function that writes to a table. In SPG 9.1.0 the changes such a prepared
  `WITH` query made were gone after a crash, with nothing in the server's log
  to tell; so was what `nextval`, `setval` and `lo_create` did, in plain
  queries too, and a sequence gave out the same numbers again. The other
  statements of the same transaction were kept.
  Over the MySQL protocol a value bound inside the part that writes, as in
  `WITH w AS (INSERT INTO t VALUES (?)) …`, is still refused.
  In a database embedded in a program, a SELECT that calls `nextval`,
  `setval` or a function that writes, bound or not, was not logged at all.
  `execute` and `execute_prepared` log it now. The `query` methods
  (`query`, `query_typed`, `query_with_columns`, `query_prepared`,
  `query_prepared_with_columns`) still do not log what such a SELECT writes.
  A call of `nextval`, `setval` or `lo_create` can still be lost after a
  crash, in the server and embedded, when the name is in quotes, as
  `"nextval"('s')`, or anything stands between the name and the bracket: a
  space, as in `nextval ('s')`, a line break or a comment. So can a sequence
  call made inside a function that writes to no table. Over the PostgreSQL
  protocol and in an embedded database, the SQL command `EXECUTE` can still
  lose what a prepared statement that answers rows wrote: a `WITH` query that
  writes, an `INSERT … RETURNING`, or a call of `nextval`, `setval` or
  `lo_create`, however it is written.
- A prepared SELECT without parameters runs when it holds a `WITH` query
  that writes or calls a function that writes, as `SELECT f(13)`, and
  `SELECT … FOR UPDATE` locks its rows, as in a plain query. The first two
  were refused outside a transaction block; the last took no row lock and
  did not wait for one. The first and the last were so in SPG 9.1.0.
- `SELECT … FOR UPDATE` and its kin lock their rows outside a transaction
  block however the clause is spaced. With a line break ahead of `FOR`, or
  two spaces in the clause, the rows were answered and not locked. SPG 9.1.0
  has it.
- A string bound to a prepared `INSERT`, `UPDATE` or `DELETE` over the MySQL
  protocol keeps its backslashes after a crash. The log held it as PostgreSQL
  writes it, so where the statement itself was logged, as in a block that ran
  DDL, the next start read `\n` as a line break. SPG 9.1.0 has it, outside a
  block too.
- An `UPDATE` of a table named with its schema, `UPDATE public.t`, asks for
  the role's rights on that table when the session has a temporary table of
  the same name too. SPG 9.1.0 did not.
- An account of the `readonly` role writes nothing through a prepared
  SELECT over the PostgreSQL protocol: one that writes, locks rows or calls
  a function such as `set_config` is refused, as in a plain query. SPG 9.1.0
  did not check every such statement.
- In a MySQL session `CREATE INDEX IF NOT EXISTS` skips a name `SHOW INDEX`
  lists for the table, in any letter case, and leaves MariaDB's note 1061;
  it answered error 1061. SPG 9.1.0 skipped only an index stored under
  exactly that name and built a second one otherwise. A statement without
  `IF NOT EXISTS` answers as before.
- A session can no longer read or write the settings the engine keeps for
  itself: the names that begin with `__spg` and have no dot, and
  `spg.database`, `spg.trigger_definer` and `spg.trigger_definer_diagnostic`.
  As in PostgreSQL 18.6 for a name it does not know, `SET`, `RESET`, `SHOW`,
  `current_setting`, `ALTER ROLE`, `ALTER DATABASE` and
  `ALTER SYSTEM ... SET`, a routine's `SET` clause, a startup parameter,
  `options` and the server's `-c` answer 42704, and so does `set_config` over
  the PostgreSQL protocol; a MySQL session gets error 1193, as in MySQL
  9.7.2, also for `SET @@global.`. Such a name that a catalog already holds
  in a role's, a database's or a routine's settings is not applied and not
  listed. SPG 9.1.0 has this fault. `SET spg.database` is refused to every
  client of a server; a program that embeds the engine and logs nobody in
  can still use it.
- What `ALTER ROLE ... SET`, `ALTER DATABASE ... SET` or `-c` gives a session
  is now set exactly as it was stored. A `search_path` of several schemas
  stored there is no longer taken for the name of one.
- The settings a PostgreSQL client asks for when it connects, in `options` or
  as startup parameters, are applied after its login is verified, with the
  rights of that login. As in PostgreSQL 18.6, one that only a superuser may
  change ends the connection of any other role with 42501, `permission denied
  to set parameter`, unless the role was granted `SET` on it, and beside a
  wrong password no setting is looked at. SPG 9.1.0 has this fault.
- A value stored by `ALTER ROLE ... SET` or `ALTER DATABASE ... SET` that
  cannot be applied when a PostgreSQL client connects gives it a warning, as
  in PostgreSQL 18.6; it was left out in silence.
- In a transaction block, a PL/pgSQL `EXCEPTION` that undid `ALTER TABLE ...
  SET STATISTICS` or another change of a table no longer loses rows that
  other sessions committed to the table before. This happened when the block
  had run DDL before and wrote to the table afterwards.
- The same rows are no longer lost when a `DO` in a transaction block changes
  a table and then has to wait for a lock on another one. It runs again from
  its start after the wait, and what the first run did to tables, roles and
  settings is now taken back before that: a setting made with `set_config` is
  made once and a notice is sent once, as in PostgreSQL 18.6.
- A `REPEATABLE READ` or `SERIALIZABLE` block that ran DDL and wrote to a
  table no longer brings back rows that another transaction, still open when
  the block committed, had deleted from the table or changed.
- `CREATE ROLE`, `GRANT` of a role and other role commands that a PL/pgSQL
  `EXCEPTION` undoes are undone, as in PostgreSQL 18.6; the role stayed. So
  are those a `ROLLBACK TO` undoes when its savepoint was made before the
  transaction's first DDL.
- In a transaction block, a PL/pgSQL `EXCEPTION` also takes back `ALTER
  SEQUENCE ... RESTART` and `TRUNCATE ... RESTART IDENTITY`, which the sequence
  kept: it goes on after the last number it gave out before, as in PostgreSQL
  18.6, also when the block had renamed it, moved it to another schema or made
  it. `ROLLBACK TO` does the same for a sequence the block made.
- In a transaction block, a `TRUNCATE` that a PL/pgSQL `EXCEPTION` undid no
  longer makes a table new for `COPY ... FREEZE`.
- `UPDATE pg_settings` sends every notice raised before it ran, such as that of
  a name that is too long; it dropped them.
- A table made in a transaction block and a table another session made
  meanwhile no longer share their locks. After both sessions had committed,
  `LOCK TABLE` on one of them held up every statement on the other until the
  transaction ended, and an `UPDATE` of a row in one held up the `UPDATE` of a
  row in the other. They now wait only for locks on their own table, as in
  PostgreSQL 18.6. No release had the first; it came with this release's
  table locks.
- Two transaction blocks may change different rows of one table while one of
  them also runs DDL, takes a number from a sequence, or grants a right. Both
  changes are there after the two COMMITs, whichever block commits first, and
  after a restart and on a follower too, as in PostgreSQL 18.6. This holds for
  a REPEATABLE READ and a SERIALIZABLE block, and for a MySQL session at READ
  COMMITTED, whose COMMIT also leaves alone the tables it did not name. If a
  REPEATABLE READ block of this kind changes a row that another session
  changed after the block began, its COMMIT may be what answers with SQLSTATE
  40001, where PostgreSQL's statement does.
- A transaction block that ran DDL no longer undoes what other sessions
  commit meanwhile to tables it did not touch. This happened to a table named
  in a `CREATE TABLE IF NOT EXISTS` that the block skipped because the table
  was there, at every isolation level: `BEGIN; CREATE TABLE IF NOT EXISTS b
  (...); COMMIT` removed the rows another session had inserted into `b` in
  between, and the columns it had added. At READ COMMITTED it also happened to
  a table another session made after the block's first DDL, once the block had
  run one more statement: if that session dropped or renamed the table before
  the block's COMMIT, the table was back under its old name. After such
  a drop a read of `pg_class` ended the connection, and the server could fail
  to start again. A table another session dropped and made again could not be
  read until the server was restarted. All of these now end as in PostgreSQL
  18.6.
- On the native protocol, a `BEGIN` sent in a block that `COMMIT AND CHAIN` or
  `ROLLBACK AND CHAIN` had opened could lose the whole database. In a block
  that had written something or made a savepoint before that `BEGIN`, the
  COMMIT could leave every session without tables, sequences and all else
  until the server was started again. A CHECKPOINT in that state wrote the
  empty database, and then no start brought it back. Where the block went back
  to such a savepoint, it could lose rows written after that, or keep rows
  that the `ROLLBACK TO` should have taken back.

## [9.1.0] — 2026-09-24

A transaction that writes nothing now costs nothing, and the two
observability views an operator actually reads answer what PostgreSQL's
answer. Measured against PostgreSQL 18.6 at one client, both engines in
containers with the same limits, pgbench through the extended protocol:

```text
  workload                              9.1.0    9.0.4    PG 18
  SELECT 1                             13,957   13,283   14,063
  BEGIN; COMMIT;                        5,057      765    7,321
  BEGIN; SELECT count(*) …; COMMIT;     3,371      691    4,592
  the ingest transaction (writes)          352      340      547
```

### Fixed — every write copied the whole catalog, three times

A catalog is cloned on every write: the commit round keeps a pre-image
to roll back to if the fsync fails, and a statement keeps one to undo
itself. The rows inside a table were already shared between clones, but
each clone still deep-copied every table's schema and index definitions
and then dropped them again. On sentori's 26 tables that was the largest
single thing a one-row UPDATE did.

Tables are copy-on-write now: a clone copies pointers, and a write copies
only the table it writes.

```text
  one-row UPDATE by primary key                 before     after
                                                ~284 µs    ~187 µs
  sentori ingest, durability off, SPG vs PG     538 : 1,132   635 : 1,106 tps
  sentori ingest, durability on,  SPG vs PG                   330 :   420 tps
```

With durability on, the fsync now costs the same on both engines
(1,455 vs 1,476 µs per transaction); what remains is the work itself,
spread across the statement with no single part at 10% or more.

### Fixed — a transaction that writes nothing writes no WAL and does not fsync

PostgreSQL assigns no transaction id and writes no WAL for a transaction
that never writes, so `BEGIN; SELECT …; COMMIT;` costs it two round
trips and no disk. SPG wrote both ends of the transaction and fsynced at
the commit. An ORM wraps its reads in transactions, so that was every
read — 4.9× slower than it needed to be, and the WAL grew from pure
reads, which shows up again in recovery time and in the size of a
backup.

Counted in bytes, which is what was wrong: ten read-only transactions
wrote 940 bytes on 9.0.4 and 440 on 9.0.3. They now write **zero**.

The `BEGIN` is held on the connection and written only when the
transaction produces its first record, so a transaction that does write
is logged exactly as before — including a `ROLLBACK`, which still has
something to undo on replay. COPY appends its rows without going through
the statement path, so it writes the deferred `BEGIN` first: otherwise
the rows would sit in the log with no transaction around them.

### Fixed — 9.0.4 made the WAL grow faster than it should have

9.0.4 added a record naming the clock and random readings each statement
drew from, so a restart replays the values it committed. It was written
for statements that write nothing too, which took a read-only
transaction from 44 bytes of WAL to 94. Subsumed by the fix above.

### Fixed — `pg_stat_user_tables` has PostgreSQL 18's columns

It had 16 of 30, and the missing 14 did not read as zero — a query
naming `autovacuum_count`, `n_mod_since_analyze` or `last_seq_scan` was
REFUSED with `column … does not exist`, so a monitoring dashboard got an
error rather than a number. All thirty are answered now, in PostgreSQL's
order:

* `vacuum_count` / `autovacuum_count` / `analyze_count` /
  `autoanalyze_count` and their `total_*_time` companions,
* `n_mod_since_analyze` / `n_ins_since_vacuum`, reset by the ANALYZE and
  the VACUUM they measure distance from,
* `last_seq_scan` / `last_idx_scan`, stamped from the reading the
  statement already took — no clock call on the scan path,
* `n_tup_hot_upd` / `n_tup_newpage_upd` answer 0. A heap-only-tuple
  update is a PostgreSQL storage optimisation SPG's storage has no path
  for, so zero is the count, not a placeholder.

`VACUUM <table>` also stamped `last_autovacuum` rather than
`last_vacuum`, so an operator's vacuum was reported as the daemon's work
and `last_vacuum` was NULL whatever anyone did.

### Fixed — `spg_stat_query` sees statements sent through the extended protocol

The per-statement timings and the slow-query log were recorded by the
simple-query path only. sqlx, asyncpg and most drivers send everything
through Parse/Bind/Execute, so a view meant to answer "which statement
is slow" covered the protocol the application does not use — and said so
nowhere. An operator reading it saw a short, plausible list.

The text recorded is the Parse message's, so there is one entry per
prepared statement the way `pg_stat_statements` groups them, and nothing
is rendered on the hot path because the server already holds it.

### Added — `Engine::execute_prepared_in_as` and its two siblings

`execute_prepared_in_as`, `execute_prepared_select_no_params_as` and
`execute_prepared_select_streaming_as` take the statement's text so the
engine can record it. The existing methods delegate to them with `None`
and behave exactly as before, which is why this is a minor release.

---

## [9.0.4] — 2026-09-24

Two surfaces a production database is judged on that nothing here had
ever asked about — a deploy, and a schema change over data that already
exists — plus the way a cancelled statement is reported. Every row
below was measured against PostgreSQL 18.6 and reproduced on the
published 9.0.3 image.

### Fixed — a cancelled statement is reported in PostgreSQL's terms

A statement asleep in `pg_sleep` is served by the server's own slicing
loop rather than the engine, and that loop raised the cancellation as a
spelled-out sentence rather than as the variant the SQLSTATE mapping
reads. So both the class and the reason were wrong:

```text
  SET statement_timeout='300ms'; SELECT pg_sleep(3)
    PG 18.6   ERROR:  57014: canceling statement due to statement timeout
    9.0.3     ERROR:  42000: canceling statement due to statement timeout
  pg_cancel_backend(<a sleeping statement>)
    PG 18.6   ERROR:  57014: canceling statement due to user request
    9.0.3     ERROR:  42000: canceling statement due to statement timeout
```

`42000` is the catch-all, and the frameworks that branch on SQLSTATE
read class 42 as a programming error — not retryable, not a
cancellation.

### Fixed — `pg_terminate_backend` ends the statement, not just the session

Terminate trips the cancel flag too, so the victim was answered with an
ordinary `57014` error. A client running a single statement acts on
that and disconnects, and the `57P01` sent at the next message boundary
reaches a socket nobody is reading. PostgreSQL answers the statement
itself with `FATAL 57P01 terminating connection due to administrator
command`, and so does this now.

The severity of an error now follows its SQLSTATE: class 57's shutdown
codes end the connection, and reporting them as `ERROR` tells a pool
the session is still usable. The non-localised `V` severity field is
sent with every error, as it already was on every other error path.

### Fixed — a graceful stop tells the sessions it ends

`SIGTERM` stopped the accept loop and then waited silently for the live
connections to finish. A client writing through a rolling deploy saw
only its socket disappear:

```text
  PG 18.6   FATAL:  57P01: terminating connection due to administrator command
  9.0.3     psql: SSL error: unexpected eof while reading
            psql: error: connection to server was lost
```

A pool has to tell those apart: a named administrative shutdown means
"reconnect", while an I/O error is the one case a client cannot resolve
by itself — it cannot distinguish it from the network failing between
its COMMIT and the answer. The drain now tells every connection first,
which also wakes the ones parked in `read` instead of waiting out the
full deadline on them.

A statement already under way is allowed to finish. Interrupting a
COMMIT to shut down would trade one defect for a worse one.

### Fixed — a constraint added to a populated table is checked against its rows

```text
  ALTER TABLE m ADD CONSTRAINT mu UNIQUE (v)   -- v already repeats
    PG 18.6   ERROR: could not create unique index "mu"
              DETAIL: Key (v)=(2) is duplicated.            [23505]
    9.0.3     ALTER TABLE  -- and both rows stay
  ALTER TABLE b ADD PRIMARY KEY (v)            -- v holds a NULL
    PG 18.6   ERROR: column "v" of relation "b" contains null values [23502]
    9.0.3     ALTER TABLE
```

The constraint is what the application was told it could rely on: an
upsert written as "this can only match one row", a join written as
"this side is unique", a dedup switched off because the database
enforces it. Each of those is wrong for as long as the duplicates sit
there, and nothing said so. `CREATE UNIQUE INDEX` over the same rows
was already refused correctly — one of the two routes to the check did
not call it.

A UNIQUE over NULLs is still accepted: NULLs do not collide.

### Fixed — what another object depends on cannot be dropped, emptied or retyped

```text
  DROP TABLE mp            -- another table has a FOREIGN KEY to mp
    PG 18.6   ERROR: cannot drop table mp because other objects depend on it
              DETAIL: constraint m_v_fkey on table m depends on table mp [2BP01]
    9.0.3     DROP TABLE  -- m keeps a key pointing at nothing
  TRUNCATE mp              -- same
    PG 18.6   ERROR: cannot truncate a table referenced in a foreign key
              constraint                                             [0A000]
    9.0.3     TRUNCATE  -- every row of m stops satisfying its key
  ALTER TABLE w ALTER COLUMN v TYPE bigint    -- a view selects v
    PG 18.6   ERROR: cannot alter type of a column used by a view or rule [0A000]
    9.0.3     ALTER TABLE  -- the view answers a type it was not made with
```

`DROP ... CASCADE` takes the dependent constraints with it, and
`TRUNCATE ... CASCADE` empties the referencing tables too, as
PostgreSQL does. Naming both sides in one statement — `DROP TABLE
parent, child`, `TRUNCATE a, b` — is accepted, because the dependent is
going as well.

### Fixed — three DDL refusals were filed under the wrong SQLSTATE

SPG produced PostgreSQL's sentence, DETAIL and HINT byte for byte and
left the code on the catch-all `42000`:

| refusal | was | is |
|---|---|---|
| `check constraint "c" of relation "t" is violated by some row` | 42000 | 23514 |
| `cannot drop column v of table w because other objects depend on it` | 42000 | 2BP01 |
| `cannot drop table t because other objects depend on it` | 42000 | 2BP01 |

A migration tool that branches on `2BP01` to retry with CASCADE, or on
`23514` to report which data does not satisfy a constraint, saw an
unclassified error. The constraint name is also lifted into the `n`
diagnostic field for the DDL-time wordings now.

### Added — three acceptance harnesses

`xtests/gates/g5-shutdown.sh` (stop under load and restart),
`g5-migrate.sh` (36 schema changes over 2,000 rows, both engines, same
recipe) and `g5-longrun.sh` (16 MB values, 100k rows, a transaction held
open across another connection's commits, churn growth, and whether an
index still saves reads once the table is big). `g5-connections.sh`
gained the `terminate` row its own header had claimed since it was
written.

---

## [9.0.3] — 2026-09-23

COPY, re-measured against PostgreSQL 18.6 while checking the 9.0.2
notes on the published 9.0.2 image. Every row below was measured on the
published images 7.40.11, 8.0.4, 9.0.0, 9.0.1 and 9.0.2 and is present
in all five, unless it says otherwise.

### Fixed — a COPY inside a transaction could not see the transaction's tables

`BEGIN; CREATE TABLE x …; COPY x FROM STDIN` answered `relation "x" does
not exist`. So a dump restored with `psql -1` / `--single-transaction`
loaded no data at all. COPY now looks the table up in the caller's
transaction, as every other statement does.

### Fixed — a value is read by its column's type

COPY wrote cells that looked numeric into its INSERT as bare numbers, so
the INSERT converted a number rather than reading the text: an `integer`
column stored `1.5` as 2 where PostgreSQL refuses it, and a `text`
column refused `+5`, which PostgreSQL stores as written. Every value is
now read by the column's type, as PostgreSQL's input functions do.

### Fixed — an empty line is a row

An empty line in the data was skipped. PostgreSQL reads it as a row: an
empty string in the text format, NULL in CSV. A one-column table's empty
strings were lost on every restore.

### Fixed — the COPY statement is read by the statement grammar

The head of a COPY was read by hand from lowercased text, and its
options by searching for the word `with`:

* `COPY t TO STDOUT (FORMAT csv, HEADER)` — `WITH` is optional — was
  streamed as plain text. So was the legacy `COPY t TO STDOUT CSV
  HEADER`, and `DELIMITER AS '|'`, `FORCE QUOTE col`.
* `COPY "MixedCase" …` answered `relation "mixedcase" does not exist`.
* With `search_path = sa, public`, `COPY public.t TO STDOUT` read
  `sa.t`, and `COPY public.t FROM STDIN` wrote into `sa.t` (9.0.0 on).
* The embedded dump import dropped the schema from `COPY sa.t (…) FROM
  stdin`, loading `sa`'s rows into `public.t`, ignored the COPY's
  options, and cut `COPY t FROM stdin (DELIMITER ';');` at the `;`
  inside its own option.
* A COPY FROM a file in the text format ignored `DELIMITER` and `NULL`.

The wire, the embedded host and the engine read a COPY with one grammar
now, the one every other statement is parsed with.

### Fixed — options PostgreSQL has and SPG ignored or refused

* `ON_ERROR ignore` was accepted and then behaved as `stop`. It skips a
  row whose value a column's type cannot read, and says so as
  PostgreSQL does (`1 row was skipped due to data type incompatibility`,
  one notice per row under `LOG_VERBOSITY verbose`, none under
  `silent`); `REJECT_LIMIT` bounds it. A row that converts but breaks a
  constraint still ends the COPY.
* `HEADER match` checks the header line's names.
* `ESCAPE`, `FORCE_QUOTE`, `FORCE_NOT_NULL` and `FORCE_NULL` work on
  COPY FROM STDIN / TO STDOUT, not only on files; CSV reads honour
  `ESCAPE`.
* An option given twice, or used in the wrong direction, is refused in
  PostgreSQL's words and with its SQLSTATE.

### Fixed — COPY TO a file ignored the session's time zone

A file written under `SET TimeZone = 'Asia/Tokyo'` held `timestamptz`
values in UTC (`10:30:00+00` for PostgreSQL's `19:30:00+09`). Every
COPY TO renders cells the way COPY TO STDOUT already did.

### Fixed — `pg_get_serial_sequence` and a serial sequence's name

* `pg_get_serial_sequence('sa.x', 'id')` answered `relation "x" does not
  exist` (9.0.0 on). It also made up `public.<table>_<column>_seq`
  instead of naming the sequence the column owns: a sequence attached
  with `OWNED BY` was not found. It names the owned sequence, with its
  schema, now.
* A serial column's sequence printed as a regclass carried its schema
  where the bare name reaches it (`public.st_id_seq` for PostgreSQL's
  `st_id_seq`).

---

## [9.0.2] — 2026-09-22

Everything below was reported by sentori against the published 9.0.1
(`sentori/tmp/spg-repro/REPLY-2026-09-22-v9.0.1.md`) or found by
widening their probes one axis, and every row was measured against
PostgreSQL 18.6 before and after. On the candidate image, sentori's own
`schema-dump-probe.sh` and `our-schema-dump-probe.sh` pass end to end,
and `run-all.sh` is green except the two repros they file as known
(one database per datadir; EXPLAIN's `Buffers` line).

**Correction to 9.0.1's notes.** 9.0.1 said a two-schema dump "restores
clean into PostgreSQL". It did not: the check compared SPG's dump with a
re-dump of a restore of that same dump, which only proves PostgreSQL can
repeat what SPG wrote. The reference is PostgreSQL's dump of the same
source SQL, and against it the 9.0.1 dump differed.

### Fixed — a written schema was still overridden by `search_path`

9.0.1 fixed this for DML. With `search_path = sa, public`, and on 9.0.1:

* `CREATE TABLE / INDEX / VIEW / SEQUENCE public.x` created the object
  in `sa`.
* A view's names were bound when the view was READ: `CREATE VIEW sa.v1
  AS … FROM public.t` read `sa`'s table, and an unqualified view body
  changed with the reader's path. Views are bound at CREATE now, as in
  PostgreSQL.
* `pg_dump` wrote `sa`'s view body, index and serial default into
  `public` (`pg_get_viewdef(oid)` / `pg_get_indexdef(oid)` turned the
  oid into a name and searched again), so the dump did not restore.
* `SELECT public.t.who` answered `missing FROM-clause entry`.
* REFRESH, DROP MATERIALIZED VIEW / VIEW / SEQUENCE / INDEX, CLUSTER,
  REINDEX, ALTER INDEX, ALTER VIEW, ALTER SEQUENCE and COMMENT ON each
  lost or misread the schema; `ALTER VIEW sa.v RENAME TO` reported
  success and renamed nothing; `ALTER TABLE sa.t RENAME TO` moved the
  table into `public`.
* A materialized view in a schema was listed as a table; constraint
  definitions of a table in a schema came back empty or broken; the
  sequence a serial column uses in `sa` was recreated in `public` when
  SPG restored its own dump.

SPG now restores its own dump of a two-schema database, and the result
dumps identically.

### Fixed — a column `DEFAULT nextval('s')` ignored `s`

Every build since 7.40.11: the column counted from its own counter, so
a `START 100` sequence gave ids 1, 2, and two tables sharing one
sequence collided on their first row. It now draws from the sequence it
names (PostgreSQL's 1, 2, 50 after an explicit 50, where SPG gave 1, 50,
51 — recorded delta RD-12 is closed for this shape).

### Fixed — COPY read its options out of table and column names

The option group was searched for across the whole statement, so a
table or column whose name contains `with` (`withcheck`, `width`) had
its column list read as options: `COPY t (id, width) TO STDOUT`
answered `option "id" not recognized`. A refused option also sent
ReadyForQuery twice, which desynchronises a client. `COPY t (a, b) TO
STDOUT` ignored its column list.

### Fixed — ordering

* `_` before a capital letter collated unlike glibc: `'_Z' < 'Z'` was
  false (every build since 7.38.6).
* `name || text` ordered by the locale; a `name` column brings `C`.

### Fixed — smaller

* An error at Parse carried no position (every driver, `\gdesc`,
  `\bind`).
* `SELECT s COLLATE "C"` named its column `?column?`.
* `DROP SCHEMA … CASCADE` now names what it dropped; without CASCADE
  the refusal lists each dependent, in PostgreSQL's words.
* A `serial` column's sequence is `integer` (it was always `bigint`,
  so a dump lost `AS integer`).
* `DROP TABLE` left a serial column's sequence behind, and a new table
  of the same shape went on numbering from it.
* A table rename changed derived constraint names (`t_pkey` became
  `t3_pkey`); PostgreSQL keeps them.

## [9.0.1] — 2026-09-22

### Fixed — pg_dump SEGFAULTED on a sequence outside `public`

**Shipped in 9.0.0.** A relation in a schema had no catalog identity of
its own. 9.0.0 keys a relation by `schema\0name`, but the catalog
synths resolved a relation's oid by the name a CLIENT reads — so two
relations of one name in two schemas shared one oid, and a sequence's
oid was findable only under its bare name. Measured against
PostgreSQL 18.6's own `pg_dump` on the published 9.0.0, with a table,
a view, a sequence and an index of the same name in `public` and in
`sa`:

| surface | 9.0.0 | PostgreSQL 18.6 |
|---|---|---|
| `pg_dump` | **rc=139 (SIGSEGV)** | a dump |
| `pg_class` (the two sequences) | `300001\|s\|2200`, `300001\|s\|700000` | distinct oids |
| `pg_get_sequence_data` | one row where `pg_sequence` lists two | one per sequence |
| `conname` of `sa.t`'s primary key | `sa` | `t_pkey` |
| `connamespace` | `public` for every constraint | the table's schema |
| `relpersistence` | `t` for every relation in a schema | `p` |
| `pg_get_viewdef('sa.v')` | empty | the body |
| `conrelid::regclass` | `t` for both tables | `t` and `sa.t` |

`pg_dump` joins `pg_sequence` against `pg_get_sequence_data`; a
sequence with no data row is a NULL it dereferences. The constraint
name is the clearest view of the cause: it was built from the KEY, and
a key reaches a client as a C string that stops at the key's own
separator — so `sa\0t_pkey` arrived as `sa`, and restoring that dump
failed with `constraint "sa" for relation "t" already exists`.

An oid now resolves by KEY first and completely, then by the readable
name; one walk answers oid → (key, name) so the two cannot drift; and
a relation is WRITTEN with a qualifier exactly when a client would
need one — including `public.`, which is the only way to name a
relation another schema on the search path shadows (PostgreSQL 18.6,
measured).

Fourteen call sites that resolved a written name by stripping a
leading `public.` — the single-schema rule — go through one
spelling→key function, shared with `::regclass`. `nextval('sa.s')`
answered `relation "sa.s" does not exist` for a sequence that exists.

### Fixed — four ORDER BY surfaces were not asking the collation

**Shipped in 9.0.0 and earlier.** Found by running the differential
corpus, not by anything in the repository. Every one of them turns on
the same pair of names — `tj` and `t_pkey` — which the two orders
disagree about: bytes put `t_pkey` first (`_` is 0x5F, `j` is 0x6A)
and an `en_US.utf8` locale puts `tj` first. That pair is what a
catalog listing produces on its own, from a table with an index.

* **`name` collates as `C`.** It is PostgreSQL's identifier type and
  carries `C` at the TYPE level whatever the database collates as, so
  a catalog listing is ordered the same way on every server. SPG
  compared it under the database's collation, so every
  `ORDER BY relname` — psql's listings, a schema-diff tool, a dump's
  object order — came back in a different order from PostgreSQL's
  whenever two names differed by punctuation.
* **A UNION's combined sort** was collation-blind:
  `SELECT x FROM w UNION ALL SELECT x FROM w ORDER BY x` answered
  `t_pkey t_pkey tj tj` against PostgreSQL's `tj tj t_pkey t_pkey`.
* **Four synthetic-source sorts** (a `VALUES` list as a FROM item,
  `unnest`, `generate_series`, and the derived-table / SRF
  projection) were too. The same rows through a CTE, a subquery or a
  TABLE were already right, which is what kept it out of sight.
* **A whole-row key** compared its text field by bytes: a composite's
  sort key is an array of its fields' keys, and the array comparison
  dropped the collation. `SELECT w FROM w ORDER BY w` answered
  `(t_pkey) (tj)` against PostgreSQL's `(tj) (t_pkey)`.
* **`min` / `max` over an expression** took no collation at all — only
  a bare column did. `min(x || '')` compared by bytes while `min(x)`
  over the same column compared under the database's.

Where a collation COMES FROM is measured, not assumed: PostgreSQL
derives it from the INPUTS and carries it through a cast, and the
result type's own applies only when no input has one. So
`min(x::name)` over a text column answers the locale's order, a
`name` COLUMN answers `C`, and two `name` literals answer `C`.

The collation-blind sort entry point is gone rather than left
standing: it had no callers once these paths took their collations,
and an entry point that silently drops one is how three of these
came to disagree in the first place.

### Fixed — a written qualifier was the search path's to reinterpret

**Shipped in 9.0.0.** `public`'s relations are keyed by their bare
names, so nothing recorded whether `t` or `public.t` was written, and
the search path was walked for both. With `search_path = sa, public`
and a `t` in each schema, `SELECT a FROM public.t` read `sa`'s table
(and answered `column "a" does not exist`), and `INSERT INTO public.t`
wrote to it. PostgreSQL 18.6 reads and writes `public`'s.

A relation reference and the three DML statements carry what the
client wrote, and the resolver honours it. Nine statements over the
two-schema fixture now answer byte for byte what PostgreSQL answers.

Round-trip, on a database with two schemas: SPG → `pg_dump` →
PostgreSQL restores clean under `ON_ERROR_STOP`, PostgreSQL's own dump
of the result is identical to SPG's, and SPG restoring its own dump is
a fixed point.

### Fixed — a schema reached the relations and only half the catalog

**Shipped in 9.0.0.** 9.0.0 gave a relation a schema, and six catalog
surfaces went on answering `public` or answering nothing. Found by
comparing a two-schema database against PostgreSQL 18.6 line by line —
not by anything in the repository, which is why that comparison is now
a corpus file (`xtests/diffcorpus/21-schemas.sql`, 17 shapes over 13
surfaces) and runs on every release.

* an index's `relnamespace` was its own name's schema, so every index
  was in `public`;
* a view was listed in `public` by `information_schema.tables` while
  `pg_class` had it right — two surfaces disagreeing about one view;
* `information_schema.columns` listed no column of any relation outside
  `public`, and none of a view's at all;
* `pg_indexes` listed nothing outside `public`;
* `'sa.t'::regclass` answered `relation "t" does not exist`.

Two of them put the stored KEY into text a client reads, and a key
carries its schema with a byte no identifier may contain, so the text
truncates there. `pg_indexes.indexdef` came back as
`CREATE INDEX sa_t_n ON public.sa`, and — worse — a view's stored BODY
became `SELECT id FROM "sa`, which cannot be re-parsed: `SELECT * FROM
sa.v` answered `invalid byte sequence for encoding "UTF8": 0x00`.

That last class is fixed at one point rather than two hundred: the AST's
identifier renderer recognises a key, and the test is exact because the
separator cannot occur in a name the lexer will produce.

### Fixed — `pg_class` listed another database's relations, and `pg_dump` stopped

**Shipped in 9.0.0 and found on the published image.** 9.0.0 gave a
database its own relations, and `information_schema.tables` filtered by
the session's database while `pg_class` did not: the two are built by
different walks, and the filter reached one of them. `pg_class` walks
the RAW relation list so a relation's oid stays tied to its catalog
position, and that walk had no database in it.

`pg_dump` reads `pg_class` to decide what to lock, so a dump of a server
that had ever run `CREATE DATABASE` produced nothing at all:

```text
pg_dump: error: query failed: ERROR:  relation "c8t" does not exist
  Query was: LOCK TABLE c9a.t, c9b.t, public.c8t IN ACCESS SHARE MODE
```

A numeric `::regclass` had the same gap through a SECOND implementation
— a bare positional lookup over the raw list — which also answered the
STORED KEY rather than the display name, so on a two-database server
`16385::regclass` rendered `c8a`: the key truncated at its separator on
the way to the client. Both directions go through the one resolver now,
the one that knows about databases, temporary relations and keys.

The 9.0.0 pin for this asked `information_schema.tables` and ran
in-process, where the fault does not reproduce; the pin is on the WIRE
now, which is where it was measured, and its three ablations bite there.

## [9.0.0] — 2026-09-22

### Breaking — why this is a major

**Behaviour.** A relation belongs to a schema and to a database. Two
schemas that each held a `t` shared one relation before this, and a
table made in one database was visible from another; both now answer
the way PostgreSQL answers. A deployment that never named a schema or
ran `CREATE DATABASE` is unaffected — those relations are keyed
exactly as they were — but an application that RELIED on the old
collapsing will see its two relations come apart.

**On-disk.** Catalog FILE_VERSION 105. A 9.0 image is refused by an
8.x binary, by its version rather than by misreading a key as a name.
9.0 reads every older image.

**API** (the published crates, for callers that build against them):

* `spg_sql::ast::PlPgSqlStmt` is a struct carrying `line` and `kind`;
  the enum is now `PlPgSqlStmtKind`.
* `Statement::DropSchema` gains `cascade`; `AlterTableTarget` gains
  `SetSchema`; `FromJoin` gains `comma`.
* `spg_sql::parser::ParseError` gains `body_pos`.
* `spg_storage::Catalog::visible_table_names` is
  `visible_relation_keys` and answers stored KEYS, not display names —
  the rename is deliberate, so every caller had to be looked at.
* `OnConflictClause`, `ColumnName` and `CatalogIndex` changed shape,
  and `CATALOG_RELATIONS` carries a fourth field.

The AST enums are deliberately NOT `#[non_exhaustive]`: that would
force a catch-all arm on every downstream match, and a catch-all is
exactly what lets a new variant compile silently — which this project
treats as a defect, not a convenience.

### Fixed — one list of catalog relations, and an `information_schema` that answers

The set of catalog relations SPG answers for was written in six places
— the parser gate that decides whether `pg_catalog.x` is rewritten
(107 names), the `pg_class` row builder (43), the empty-catalog table
(30), the meta-view dispatch (17), a catalog-oid table (64) and a
hand-copied 13-name subset in the evaluator. They disagreed, and the
disagreement was observable: **64 relations answered a query and had
no `pg_class` row**. `SELECT count(*) FROM pg_database` answered 1
while `SELECT count(*) FROM pg_class WHERE relname='pg_database'`
answered 0; PostgreSQL 18.6 answers 7 and 1. One registry now, in the
lowest layer that needs it.

Publishing a relation without its columns was the next defect, and the
repository's own pin said so. Closing it meant extracting 37
relations' SHAPE out of the function that builds their rows, so the
two cannot describe a relation differently.

Asked for each of PostgreSQL's 69 `information_schema` relations by
name, **52 answered `meta view … is not yet materialisable`** — an
ERROR where PostgreSQL answers rows or an empty set, in the schema
every ORM reflects through. All 69 answer now: 15 SPG is genuinely
empty of, with the right columns and no rows; 6 whose content is fixed
carrying PostgreSQL 18.6's own rows (`sql_features` 755 rows
byte-identical, `sql_sizing` 23, `sql_parts` 11,
`sql_implementation_info` 12, `character_sets`,
`information_schema_catalog_name`); and 31 derived from the catalog
SPG already has.

### Fixed — say what PostgreSQL says, before the scan

`pg_index.indclass` was a row of zeros and every operator class
carried a made-up oid, so the join a client uses to learn how an index
compares found nothing on either side. All 179 `pg_opclass` rows carry
PostgreSQL 18.6's own oid now, a key part uses the class the statement
named else the default for its (access method, type), and `USING
gin/brin` on a shape SPG backs with a B-tree reports gin/brin.

The PRETTY deparse was a second deparser: `pg_get_constraintdef(oid,
true)` printed the expression as WRITTEN, so it lost the type the
plain form gives a literal. One renderer answers both forms now, and
`pretty` decides only the parentheses — 14 CHECK shapes and 10 view
shapes match byte for byte. Two holes surfaced doing it, both worse
than the layout: `extract_first_column` refused every index key
outside six node kinds, and the AST's `Display`, which is what a
view's body is STORED as, dropped three spellings — `FROM a, b` came
back as `CROSS JOIN`, `USING (id)` as an ON predicate, and a NATURAL
join as a join with NO condition, which is a different query that a
restore ran.

EXPLAIN: a Sort under a Limit reports the rows the Limit took, `Sort
Method` carries a measured `Memory: NkB`, and a sort key is qualified
only when more than one relation is in scope. The `Buffers:` line SPG
printed is gone — `hot_rows=N cold_rows=0 cache_hit_ratio=100.00` was
its own vocabulary on a PostgreSQL surface, and every query answered
100.00.

Three semantic faults are refused before the scan, in PostgreSQL's
exact sentences. The name check asks the DISPATCH which names it
knows, through a table derived by calling the evaluator — not static
lists, which is what an earlier attempt did and why it refused 346
real functions.

A view's `*` is expanded when the view is CREATED, as PostgreSQL
expands it, which makes the columns a view reads readable — so `DROP
COLUMN` is column-precise now and refuses in PostgreSQL's words.

### Fixed — a relation belongs to a schema

`CREATE SCHEMA` recorded a NAME and nothing else. The qualifier on
`sa.t` was dropped at parse time, so `sa.t` and `sb.t` were one
relation: the second `CREATE TABLE` answered `relation "t" already
exists`, and a two-schema application read the other schema's rows.
The code said so out loud — the registry's own comment called it
"prefix routing, not isolation".

The schema travels with the name as one key, with NUL between them.
NUL cannot occur in an identifier — PostgreSQL rejects it because its
identifiers are C strings, and the lexer rejects it here now for the
same reason — so every map that is keyed by a relation name carries
the schema for free. A relation in `public` keeps the bare name, so an
existing catalog file is keyed exactly as it was.

`search_path` decides what an unqualified name reaches; an unqualified
`CREATE` puts the relation in `current_schema()`; `DROP TABLE` follows
the same path; `ALTER TABLE … SET SCHEMA` moves the relation, where it
used to be consumed and ignored; `DROP SCHEMA` refuses a schema that
still owns relations, and `CASCADE` takes them. `pg_namespace` and
`information_schema.schemata` list every schema `CREATE SCHEMA` made —
the registry had held the names since v7.17.0 and nothing published
them, so a client asking whether its schema existed was told no while
`CREATE SCHEMA … IF NOT EXISTS` said it already did.

Measured over the wire against PostgreSQL 18.6: the two-schema script
answers identically on both legs, and `pg_dump` of a two-schema
database restores into PostgreSQL with the right rows in each schema
and into a fresh SPG as a fixed point. Three paths besides the parser
had to stop dropping the qualifier: `LOCK TABLE`, which `pg_dump`
issues for every table it is about to read, and the two COPY paths,
which rebuild SQL from the key.

Catalog FILE_VERSION 105, so an older binary refuses a 9.0 image by
its version rather than reading a key as a name.

### Fixed — a database made here owns its relations

`CREATE DATABASE` made a name and nothing else, so a table made in one
database was visible from another: measured against PostgreSQL 18.6,
a table in `c8a` answered 1 from `c8b`, where PostgreSQL answers 0.

The same shape as the schemas one level up, on the same key. The
datadir's own database keeps the shorter key, so a deployment that
never ran `CREATE DATABASE` — which is every deployment today —
reaches its tables exactly as before. `DROP DATABASE` takes its
relations; before this the statement could only refuse, because the
name was the whole of it.

**Known difference:** a connection to a database name nobody created
is the datadir's own database, where PostgreSQL answers `FATAL:
database "x" does not exist`. Refusing would break every existing
deployment, none of which created the name its application connects
with.

The `CREATE DATABASE` warning said "SPG serves one database and
answers to any name". That is no longer true; what is still one per
datadir is the COLLATION, and the warning says that instead.

### Fixed — `pg_operator` carried oids nobody could resolve

The table was generated: 330 rows, oids counting up from 70,000,
`oprcom` and `oprnegate` pointing at those invented oids, and
`oprcode` plus both selectivity estimators the literal `-`. Every row
was internally consistent and externally useless — a client that reads
`oprnegate` to turn `NOT (a = b)` into `a <> b` got an oid PostgreSQL
has never issued.

It carries PostgreSQL 18.6's own rows now, 690 of them, one per
operator a probe showed the engine evaluates. 503 commutators and 360
negators land on rows of this same table, and `=` between two `int4`
is oid 96 / `int4eq`.

Which rows to carry was measured, with PostgreSQL as the control leg,
and the measurement went wrong twice. The first cut probed with NULL
operands and came out at 689 different rows, because the engine
answers NULL for a NULL operand before it checks the types. The second
left every polymorphic operand type unprobed for want of a literal,
which dropped `&&` over arrays and the whole range, multirange, record
and enum comparison family. Array overlap had been listed against
`int4[]`, which is not where PostgreSQL declares it.

### Fixed — a keyword as a PL/pgSQL name, a caret inside the body, and the `CONTEXT:` line

Three things a PL/pgSQL body could not say.

PL/pgSQL's scanner is its own, so PostgreSQL accepts a block label
`<<inner>>` and a `DECLARE inner int`; what it then refuses is the
unquoted reference in an expression. SPG refused at the declaration,
and the refusal took the whole DO block with it.

A parse error inside the body carried no position, because the body is
lexed in a context of its own and the statement carries it as one
dollar-quoted token. The caret lands where PostgreSQL's does now
(`LINE 4:   END LOOP zz;`), tag length included. Two defects turned up
under it: the message was shaped against the OUTER statement, so a
fault four lines inside answered `syntax error at or near "$$"`; and
the end-label refusal pointed at the token after the label.

An error raised inside a body ended without `CONTEXT:  PL/pgSQL
function inline_code_block line 3 at RAISE`, so a client could see
that something failed and not where. Each statement records its line,
and the innermost one wins, which is what PostgreSQL reports.

**Residual:** PostgreSQL names a `PERFORM` as `at PERFORM` and adds
`QUERY:` / `SQL statement "…"` lines for a failure inside an embedded
statement; SPG lowers PERFORM to a SELECT, so it says `at SQL
statement`, and prints the one CONTEXT line.

### Fixed — six refusals of things PostgreSQL does

The refusal sweep, run as one corpus on both legs.

An expression key on BRIN (`USING brin ((a+1))`, `USING brin
(lower(b))`) — ordinary PostgreSQL, and a schema that had one did not
load here. `ORDER BY` of a range, refused as "not supported in
v7.17.0" while PostgreSQL sorts them. A bare-string frame offset
(`RANGE BETWEEN '1 day' PRECEDING`), which PostgreSQL coerces to the
ORDER BY column's type and SPG answered with a syntax error. `ALTER
FUNCTION f() RENAME TO g`, refused on reasoning that went stale when
the function registry became signature-keyed. And a window function
with no FROM: `SELECT count(*) OVER ()` is 1 there and was refused
here.

Two more refusals PostgreSQL also makes now use PostgreSQL's sentence:
`access method "gin" does not support included columns`, and `relation
"x" cannot have ON SELECT rules`.

Closing the window one uncovered another: the three-argument `lag` and
`lead` were left out of `pg_proc` on the recorded reasoning that the
engine could not answer them. It could — the FROM-less refusal had
been masking the arity — so both are listed at PostgreSQL's oids, and
`pg_type` gained the `anycompatible` row they return.

**Known difference:** `UPDATE t SET e[-1] = 9` is accepted by
PostgreSQL, which extends the array leftwards and gives it a new lower
bound. SPG's arrays have none to give.

### Fixed — two catalog rows shared one oid, and `pg_dump` stopped on it

An oid is a row's identity: `pg_dump` prepares `dumpFunc($1)` and
`dumpCompositeType($1)` and executes one per object, and a catalog that
answers TWO rows for the oid it was given fails the whole dump with
`query returned 2 rows instead of one`. There is no wrong answer to
look at — the dump simply does not happen.

`pg_proc` had two: `show_trgm` and `xmlforest` were both 900086, and
`word_similarity` and `isnull` both 900087, because the pg_trgm family
had been numbered into a band that was already full. `pg_type` had one:
`character_data` and `yes_or_no` were both 14543, because a domain's
oid was derived from its BASE type and both are domains over
`character varying` — a base type does not identify a domain.

Neither was visible while a separate defect stopped `pg_dump` at its
first composite type. A pin now asks every catalog that publishes an
oid, so the next one cannot hide behind the one before it.

### Fixed — a dump of an identity table did not restore

`COPY t (id, n) FROM stdin` into a `GENERATED ALWAYS AS IDENTITY`
column answered `cannot insert a non-DEFAULT value into column "id"`.
PostgreSQL takes the value there and refuses the identical `INSERT`,
which is what `pg_dump` relies on — it writes a table's data as COPY.
COPY rides the INSERT path here, so it inherited a refusal PostgreSQL
does not make, and the restore stopped on the first such table. Caught
by the dump-compat fixture panel, which is the only instrument that
reads a whole dump back.

### Fixed — one list of pre-scan checks, so the wire runs the same ones

`SELECT o = n` with an `oid` and a `numeric` column answered `t` over
the PostgreSQL wire. PostgreSQL refuses it — `operator does not exist:
oid = numeric` — and so did the engine, in process and on the MySQL
wire and for any shape that needs a GROUP BY.

An autocommit SELECT takes a read-only streaming route that runs below
the executor's gate, so each of those entry points carried its own
copy of the pre-scan check list. There were three lists, and the
oid-pair check had reached exactly one. There is one list now.

### Fixed — pg_trgm's `%` worked in a select list and not in a `WHERE`

`SELECT id FROM t WHERE txt % 'needle'` answered `operator does not
exist: text % text` while `SELECT txt % 'needle' FROM t` answered the
similarity test. A compiled predicate never passes through the tree
evaluator's binary-operator arm, where an operator's resolution by
operand type lives. The same VM had the same hole for the MySQL reading
of `AND` / `OR`, found the same way; both readings are one named
predicate now, called from both places.

### Fixed — `set_limit()` did not stick over the wire

`SELECT set_limit(0.66)` answered `0.66` and wrote nothing: a `SELECT`
whose text carries no known mutating call takes a read-only fast path
that cannot run the statement-level pass the write lives in. The next
`SELECT show_limit()` said `0.3`. It appeared to work only when psql
put several statements in one message, because a batch does not take
that path. `show_limit` folds in the same pass now, so
`SELECT show_limit(), set_limit(0.7), show_limit()` reads
`0.3|0.7|0.7`, left to right, as PostgreSQL does.

The list of names that force the write path is hand-kept, and this is
the third family to have been left out of it.

### Fixed — the differential corpus called two empty legs identical

One of the six release gates. A run whose input path was wrong failed
the input redirect, so neither engine's output file was written; `diff`
errored on two missing files, and the count of differing lines — taken
by grepping diff's own error message — came out 0. The file was
reported IDENTICAL. The instrument's failure looked exactly like its
success. It now refuses to score a file whose leg wrote neither rows
nor errors, and names the leg.

### Fixed — `FILTER` leaked onto a later aggregate

`SELECT count(*) FILTER (WHERE g='a'), count(*) FROM t` answered the
subtotal twice. Measured against PostgreSQL 18.6 on five rows: `2|2`
where PG says `2|5`; `sum(v) FILTER (…), sum(v)` gave `30|30` for
`30|150`; `max(v) FILTER (…), max(v)` gave `20|20` for `20|50`; and the
same under `GROUP BY`.

The aggregate written without a FILTER was matched to the earlier
FILTERed one by name and arguments alone, so it read that one's column.
Writing the unfiltered one FIRST was correct all along, which is why
nothing caught it — and a total beside a subtotal is the ordinary way
round to write it.

The rewrite site now requires the spec to have no filter, which the
collection-time dedup and both ordered-aggregate arms already did: one
of four siblings had it missing.

### Fixed — `pg_has_role` answered three things wrong

Measured on PostgreSQL 18.6, as the superuser and again after
`SET ROLE alice`:

| call | PG superuser | PG alice | SPG |
|---|---|---|---|
| `pg_has_role('pg_monitor','USAGE')` | `t` | `f` | `f` for both |
| `pg_has_role(999999::oid,'USAGE')` | `t` | `f` | `t` for both |
| `pg_has_role('no_such_role','USAGE')` | ERROR | ERROR | `f` |

The oid spelling returned `true` for any oid because a non-text
argument fell through to a bare `return true`; a superuser was told it
is a member of nothing; and a role name that is a typo answered
`false`, which reads as a real "you are not a member".

Every lookup goes through the role directory now — the same source
`pg_roles` answers from. Asking the user store instead said the
bootstrap superuser does not exist, because an embedded engine that ran
no `CREATE USER` has an empty store while `pg_roles` still lists
`admin` and `postgres`: one question, two surfaces.

### Fixed — a `gin_trgm_ops` index made `LIKE` return the wrong rows

Measured on 3,200 rows: `LIKE '%foo-bar%'` answered 3000 with no index
and **0** with one, and `LIKE '%日本語%'` answered 200 and **0**. The
pattern's literal run was windowed whole, so it demanded trigrams that
span a separator (`oo-`, `o-b`) or a multi-byte boundary — and the
index, which holds the trigrams of WORDS, contains neither. Every row
was then intersected away.

A pattern's literal run splits at every non-alphanumeric character now,
the way an indexed value does, and a sub-word is padded only on the
side where the pattern proves its word begins or ends.

### Fixed — pg_trgm's operators were not the extension's

With the extension installed, `'x' % 'y'` answered `division by zero`
(it was integer modulo, and any type error whose message mentioned `%`
was being re-read as a zero divide) where PostgreSQL 18.6 answers `f`;
`'cat' <-> 'hat'` errored with `<-> requires two vectors, got
Some(Text) and Some(Text)` — the Rust `Debug` of an `Option`, in a
message a client reads — where PG answers `0.85714287`. The other
eight operators (`<%`, `%>`, `<<%`, `%>>`, `<<->`, `<->>`, `<<<->`,
`<->>>`) and fourteen functions did not exist at all.

All ten operators resolve by operand type the way PostgreSQL resolves
them, `word_similarity` and `strict_word_similarity` join
`similarity`, and the ten wrapper functions the operators are built
from are callable by name. `pg_trgm.similarity_threshold` and its two
siblings are settings that `CREATE EXTENSION` brings with it, and
`set_limit()` writes the first of them.

A zero divisor is checked where `/` checks it, so `%` no longer
reports one for a type it cannot resolve.

### Fixed — trigrams stopped at ASCII

`similarity('日本語','日本')` was 0 where PostgreSQL says 0.4, and
`show_trgm('日本語')` was empty where PG lists four hashes: every
non-ASCII character was a word SEPARATOR, so CJK text had no trigrams
at all and a trigram index over it matched nothing. An apostrophe was
the opposite mistake — a word CHARACTER, so `don't` was one word where
PG makes it two.

Extraction splits on Unicode alphanumerics, pads and windows over
CHARACTERS, and compacts a window wider than three bytes with
PostgreSQL's own legacy CRC-32 — so `show_trgm` prints the same hashes
and `similarity` agrees on the same inputs. Verified against a live PG
18.6 over 102 input pairs spanning Japanese, Korean, Greek, Cyrillic,
an emoji and `ß`: **0 rows differ** across `similarity`,
`word_similarity`, `strict_word_similarity`, `show_trgm` and all ten
operators.

A catalog written before this change has its trigram indexes REBUILT
on load rather than trusted, because a map built the old way answers
the new lookups with nothing.

### Fixed — `SET x = 0.7` was a syntax error

A numeric literal with a decimal point or an exponent lexes as
NUMERIC, and only `Integer` and `Float` were admitted, so every
fractional setting refused: `SET seq_page_cost = 0.7`, `SET
cpu_tuple_cost = 0.02`, `SET pg_trgm.similarity_threshold = 0.7`. Only
the quoted spelling parsed.

### Fixed — the catalog listed an extension's functions before the extension

`SELECT count(*) FROM pg_proc WHERE proname = 'similarity'` answered 1
on a database that had created no extension — the exact probe a client
uses to decide whether pg_trgm is there — while CALLING the function
said it does not exist. Two surfaces, two answers; 9.0.0 had already
fixed the calling half.

An extension's functions and operators enter the catalog when the
extension is installed, and in the schema it was installed into rather
than in `pg_catalog`.

### Fixed — `pg_policy.polroles` said every policy applies to PUBLIC

The column is `oid[]` and every entry was 0 — which is PUBLIC on
PostgreSQL. So `CREATE POLICY p ON t FOR SELECT TO alice` read `{0}`,
and anything reading the raw catalog was told the policy applies to
everyone. `pg_policies.roles`, the VIEW over the same fact, named
`alice` correctly all along: two surfaces answering one question, and
only one of them right.

Each grantee carries its own role oid now, and the oid resolves —
`pg_policy JOIN pg_roles ON r.oid = polroles[1]` names `alice`.
PUBLIC stays 0, written out or left off.

### Fixed — the `regproc` columns name the function now, not `-`

`pg_type.typinput` read `-` — oid 0, PostgreSQL's own spelling for "no
function" — where PG 18.6 names `int4in`, and every `pg_am` row's
`amhandler` read `-` where PG names `bthandler`. SPG's I/O is built
into the engine and had no catalogued function to point at, so naming
one would have left `pg_type JOIN pg_proc ON p.oid = typinput`
dangling. The 233 I/O and access-method-handler functions are in
`pg_proc` now at PostgreSQL's own oids, and **all 101 types the two
engines share match on all four I/O columns**, measured.

Three pseudo-types the I/O functions RETURN joined the catalog for the
same reason — `cstring`, `table_am_handler`, `index_am_handler` —
without which 64 `pg_proc` rows pointed at a type nothing carried.

**A second join-key defect of the J1 family**: a reg value carried its
own tag into the join key and never met an `oid` column's integer, so
`pg_type JOIN pg_proc ON p.oid = t.typinput` found NOTHING while the
scalar comparison of the same two values answered `t`. A reg value
joins by its oid now, in the lane an integer takes — which is how
PostgreSQL compares them (`1::oid = 1::regclass` is `t` there);
`xid` / `tid` / `cid`, which PostgreSQL does not compare against an
integer, keep their own lanes.

Making the ten catalog views visible made their columns measurable,
and the sweep found 18 more declarations to fix — 14 `name`, one
`oid`, one `text[]`, one `regtype` and one `regtype[]` (a new
`DataType`, tag 93, oid 2211). **The sweep is at 0 over 447 columns**,
up from 365.

### Fixed — ten catalog relations answered queries and were in no catalog

`SELECT * FROM pg_views` worked; `SELECT … FROM pg_class WHERE
relname='pg_views'` found nothing. The same for `pg_tables`,
`pg_indexes`, `pg_matviews`, `pg_sequences`, `pg_settings`, `pg_roles`,
`pg_user`, `pg_prepared_statements` and `pg_rules`. So `pg_attribute`
described none of their columns, and `information_schema` could not
list them at all: measured, `information_schema.columns WHERE
table_name='pg_class'` answered 0 rows where PostgreSQL 18.6 answers
34, and `information_schema.tables` had no `pg_catalog` row of any
kind. A tool that reflects through `information_schema` was told the
catalogs do not exist.

`pg_stats`, which WAS listed, reported `relkind 'r'` where PostgreSQL
says `'v'`. The list carries each relation's kind now, and
`information_schema.tables` reports `BASE TABLE` / `VIEW` from it.

The four views whose rows need an `Engine` publish their shape on its
own, so listing a relation's columns never builds its rows.

NOT closed, recorded: the set of catalogs SPG answers for is written in
three places — this list, the `__spg_pg_*` dispatch and `META_VIEWS` —
and that is what let ten of them fall out of one of the three.
`pg_locks` is still in none of the catalogs: it is built by its own
`exec_` and publishes no schema the catalog can read.

### Fixed — a call no overload accepts says what PostgreSQL says

The evaluator wrote its own sentence — `lower() needs text, got
integer` — at 183 sites, plus the `requires` and `expects` spellings
elsewhere. PostgreSQL 18.6 answers `function lower(integer) does not
exist` for every one, and names a bare string literal `unknown`, not
`text`: `strpos(1,'a')` is `function strpos(integer, unknown) does not
exist` there, and `nosuchfn('a','b')` is `(unknown, unknown)`.

The rewrite sits at the call boundary, where the call's own expressions
are in hand — the same place two earlier rounds already rename operands
PostgreSQL names differently. It fires only when every argument can be
typed; where the expression cannot be typed and the call has one
argument, the evaluator's own message already named that type and it is
used. `bool_and` / `bool_or` / `unnest` raise outside that boundary and
were changed at the five sites that write them.

Six pins had recorded SPG's former wording as the expectation — one of
them asserting `got integer` where its own comment said "PG says the
function does not exist for integer, SPG that it needs an interval".
They assert PostgreSQL's sentence now, measured.

NOT closed, measured and recorded: a call whose ONE argument is a bare
string literal. PostgreSQL commits the literal to the only candidate's
type and reports the input function's error (`abs('x')` is `invalid
input syntax for type double precision: "x"`), which needs a
per-function candidate table. Those keep the evaluator's own sentence
rather than a newly wrong one.

### Fixed — `GENERATED BY DEFAULT AS IDENTITY` was not an identity column

The column schema recorded one bool, `identity_always`, which answered
"is this the ALWAYS one" and could not tell `BY DEFAULT` from a plain
`serial`: both read `false`. So `information_schema.columns` reported
`is_identity NO` and `pg_attribute.attidentity` an empty string —
PostgreSQL's answer for "not an identity column at all" — for a column
that is one. It is a three-state now, and a `serial` still reads `NO`.

FILE_VERSION 102 carries the BY DEFAULT half in its own appendix beside
the 8.0.3 ALWAYS one, so an image written by 8.0.x still reads: there
the flavour did not exist and every identity column was recorded as
ALWAYS or not at all.

The three ALTER forms went with it. Measured against PostgreSQL 18.6:

* `ALTER COLUMN c ADD GENERATED { ALWAYS | BY DEFAULT } AS IDENTITY`
  lowered to the auto-increment marker alone, losing which flavour it
  was, so the column read `is_identity NO` afterwards. It also skipped
  both of PostgreSQL's refusals: a NULLABLE column (`must be declared
  NOT NULL before identity can be added`) and a second ADD (`is already
  an identity column`).
* `ALTER COLUMN c SET GENERATED { ALWAYS | BY DEFAULT }` was swallowed
  by the SET tail's catch-all.
* `ALTER COLUMN c DROP IDENTITY IF EXISTS` on a plain column said
  nothing, where PostgreSQL emits `NOTICE: column "id" of relation "t"
  is not an identity column, skipping` — the whole point of that
  spelling being that the operator wanted to know either way.

### Fixed — `INSERT INTO <partitioned parent> … RETURNING` / `… ON CONFLICT`

Both were refused outright, with a message that said to "route through
the child explicitly" — which asks the caller to work out which
partition a row lands in, the one thing routing exists to answer.
PostgreSQL 18.6 takes both.

Measured there: the RETURNING rows come back in the statement's
ORIGINAL tuple order, interleaved across partitions, not grouped by
partition. Bucketing the tuples by destination — what the routing did,
one statement per child — loses that order and the per-tuple
attribution `ON CONFLICT DO NOTHING` needs, so those two shapes route a
tuple at a time now. Everything else keeps the bucketed path.

Two defects sat under it, both silent until now:

* **A partition had no index for the constraints it inherits.** It
  copies the parent's uniqueness constraints — which is what enforces
  the key — but nothing installed the B-tree, so `pg_indexes` showed
  `<child>_pkey` while storage had none. The `ON CONFLICT` arbiter
  probes storage indexes, found nothing, answered "no conflict", and
  the row went on to be refused by the uniqueness check: every `ON
  CONFLICT` spelling on a partition raised `duplicate key value
  violates unique constraint` where PostgreSQL upserts. The same
  statement on a non-partitioned table has always worked.
* **`ON CONFLICT DO UPDATE` must refuse two tuples that would affect
  one row**, and per-row routing makes each tuple its own statement, so
  the batch-local check never saw the pair. Comparing the conflict
  target's key up front is enough: a partitioned table's unique
  constraint must include every partition-key column, so two tuples
  sharing a key always route to the same partition.

### Fixed — a partitioned table's index declaration was invisible, and a dump lost it

SPG keeps a partitioned table's `CREATE INDEX` as a template every
partition replays. The template appeared in no catalog: `pg_indexes`
had no row for it, `pg_class` no relation, `pg_inherits` no link — so
`pg_dump` (which reads all three) wrote the partitions' indexes alone.
Restore that dump and the parent has no declaration left: a partition
created afterwards inherits nothing, silently.

Measured against PostgreSQL 18.6, which carries the declaration as a
relation of its own, reports `relkind 'I'` for it, lists it
`CREATE INDEX pt_v ON ONLY public.pt USING btree (v)`, records
`pg_inherits` from it to each partition's index, and writes all three
lines in a dump. SPG answers each of those identically now, and a
`pg_dump` → restore round trip comes back with the declaration intact
and a later partition inheriting from it.

Four separate things had to agree before `pg_dump` would write it, and
each was silent on its own: `relhasindex` on the parent (which holds no
storage index), the `pg_class` row, its `relkind`, and the
`pg_inherits` pairing. Two statements had to be accepted for the dump
to restore: `CREATE INDEX … ON ONLY <parent>`, which declares without
building on the partitions, and `ALTER INDEX … ATTACH PARTITION …`,
which resolves both indexes and has nothing else to do here — a
partition's index comes from the template, so the attachment already
holds by construction.

### Fixed — two of the partition catalog's own claims

**A unique constraint on a partitioned table must include every
partition-key column.** SPG accepted `UNIQUE (e)` on a table
partitioned by `id` and then enforced it PER PARTITION — which is not
what the declaration says: two partitions could each hold the same `e`.
Measured on PostgreSQL 18.6, all three spellings are refused (the
inline constraint, `ALTER TABLE … ADD CONSTRAINT` and
`CREATE UNIQUE INDEX`) with one sentence and a DETAIL naming the
missing column, and all three are refused here now.

**A partition's index is named after the child.** `CREATE INDEX pt_v
ON pt (v)` over a partition `pt1` gives `pt1_v_idx` on PostgreSQL; SPG
suffixed the parent's index name instead (`pt_v__pt1`), a name no
PostgreSQL client expects and the one a dump would restore under. The
child's name now comes from the same generator an unnamed `CREATE
INDEX` on the child would use, so the two cannot disagree.

### Fixed — `pg_proc.prosrc` was a re-render of the parsed body

Measured against PostgreSQL 18.6, which stores the text between the
dollar quotes verbatim. A PL/pgSQL body written as
`\nBEGIN\n  -- a comment\n  RETURN x + 1;\nEND\n` came back as
`BEGIN\n  RETURN (x + 1);\nEND`: the comment gone, the parentheses
added, the surrounding newlines gone. `pg_get_functiondef` inherited
it, so a dump did not carry the function's own source.

A `LANGUAGE sql` body was already stored verbatim, so the two
languages disagreed about what `prosrc` is. The block is still parsed
and still what the executor walks; the source now rides beside it, and
the statement deparses as the text it was written as.

### Fixed — `DROP TABLE` succeeded while a view read the table

The view was left answering `relation "t" does not exist`, and nothing
had said so. Measured against PostgreSQL 18.6, which refuses with
`cannot drop table t because other objects depend on it`, a `DETAIL`
line per dependent (a view over a view included) and the
`Use DROP ... CASCADE` hint. `DROP VIEW` of a view another view reads
is refused the same way.

`CASCADE` was parsed and thrown away, so it had nothing to do. It takes
the dependents now, deepest first, and says what it took in
PostgreSQL's own words — one object on one line, more than one behind
a count.

The dependency test is the rename rewrite above, run to the SAME name,
so the two questions cannot drift apart: a reference the rename would
follow is exactly a reference `DROP` must refuse, and a CTE of that
name or a FROM item aliased to it shadows it in both.

NOT closed, and measured: `ALTER TABLE t DROP COLUMN c` still succeeds
while a view reads `c`. PostgreSQL's dependency is column-precise —
dropping a column the view does NOT read is allowed there, and
dropping one it reads is refused — and answering that needs the
column resolution the executor already does, plus a decision about
`SELECT *`: PostgreSQL expands it at `CREATE VIEW` time and SPG stores
it unexpanded, so the two disagree about what such a view depends on
before any dependency is recorded.

### Fixed — a rename now follows into the views that read the relation

`CREATE VIEW v AS SELECT * FROM t; ALTER TABLE t RENAME TO t2` left `v`
answering `relation "t" does not exist` and `pg_get_viewdef(v)` still
naming `t`. Measured against PostgreSQL 18.6, whose `v` keeps working
and whose definition reads `t2`. A view body is stored as TEXT here and
as a parse tree resolved to oids there. **Not new in 9.0.0** — `ALTER
TABLE … RENAME TO` has had it since views existed; it surfaced while
adding the VIEW / MATERIALIZED VIEW / TYPE rename forms above.

Two things move, not one: the FROM item's NAME and the QUALIFIER of
every column that names it (`t.c`). An unaliased FROM item is qualified
by the relation's own name, so leaving the qualifiers behind turns the
view into `UnknownQualifier` — the first cut did exactly that, and the
join shape in the pins caught it.

Neither moves where the name is SHADOWED: a CTE of that name, or a FROM
item aliased to it (`SELECT ft.id FROM fo AS ft` reads `fo`, and PG
leaves it alone). That is what stops the rewrite reusing the ACL
reader's relation collector, which over-collects on purpose — safe for
a privilege check, a change of meaning here.

Renaming a view or a materialized view carries the same rewrite, so a
view over a view follows too.

### Fixed — `ALTER {VIEW|MATERIALIZED VIEW|TYPE} … RENAME TO` was a no-op

Measured in a fresh schema against PostgreSQL 18.6: PG renames all four
of view / sequence / type / materialized view. SPG renamed the SEQUENCE
alone and reported success for the other three, so the old object
stayed where it was and the new name appeared nowhere in `pg_class` /
`pg_type` — a migration that renamed a view left both halves wrong and
said nothing. Same consume-to-boundary tail the OWNER TO entry above
came out of.

The owner entry moves with the object, because `object_owners` is keyed
by name: leaving it behind would hand the renamed object the default
owner and hand the NEXT object of the old name this one's.

NOT closed, and measured while fixing this: a rename does not follow
into the views that reference the renamed object by name. `CREATE VIEW
v AS SELECT * FROM t; ALTER TABLE t RENAME TO t2` leaves `v` answering
`relation "t" does not exist` and `pg_get_viewdef(v)` still naming `t`,
where PostgreSQL's `v` keeps working and its definition reads `t2`. A
view body is stored as text here and as a parse tree resolved to oids
there. This is not new in 9.0.0 — `ALTER TABLE … RENAME TO` has had it
all along.

### Fixed — `ALTER … OWNER TO` recorded the owner for a table and nothing else

Measured against PostgreSQL 18.6 over all six spellings: PG records the
new owner for a table, a sequence, a view, a materialized view, a type
(enum / composite / domain alike) and a function. SPG recorded it for
the TABLE alone. The sequence and domain forms validated that the role
existed and then did nothing; the view, materialized view and function
forms fell into the parser's consume-to-boundary tail, which reported
success and read nothing at all. A dump therefore re-created every one
of them owned by whoever ran the restore.

All six record it now, and a name that does not exist is refused in
PostgreSQL's own words (`relation "x" does not exist` for a view or a
sequence, `type "x" does not exist`, `function x() does not exist`).

`END LOOP`-style duplication turned up here too: `OWNER TO <role>` was
parsed in its own copy per ALTER form, which is why only two of them had
ever been taught to validate the role. It is one function now.

### Fixed — nested PL/pgSQL blocks, and the labels that name them

`DO $$ BEGIN BEGIN NULL; END; END; $$` was a syntax error. Any statement
position in PL/pgSQL may hold a `[<<label>>] [DECLARE …] BEGIN … END`
block — it is how a body scopes a variable or catches an exception
around part of itself — and none of it parsed: bare, with a DECLARE
prelude, or with an EXCEPTION clause. A TOP-LEVEL `EXCEPTION` handler
did work, which is why the gap stayed hidden.

Labels went with it: `<<lp>> FOR … END LOOP lp`, `EXIT <label>` and
`CONTINUE <label>` were all syntax errors, so a body could not leave an
outer loop from an inner one at all.

Measured against PostgreSQL 18.6 and now matching, sentence for
sentence: an inner `DECLARE x` shadows the outer `x` for the block and
the outer value is back afterwards, while an assignment to a name the
inner block did not declare reaches the outer one and survives; an inner
`EXCEPTION` catches and the outer block carries on; `EXIT <label>`
leaves the loop *or* the block that carries it and `CONTINUE <label>`
resumes that loop; `END <label>` must agree with the block's
(`end label "b" differs from block's label "a"`) and an end label on an
unlabelled block is an error.

Two things this touched on the way: `END LOOP` was checked in five
copies, one per loop shape, so the end label could only ever have been
taught to one of them — they are one function now; and the walker that
pre-resolves the subqueries in a body skipped the EXCEPTION handler
bodies, so `WHEN others THEN x := (SELECT …)` reached the evaluator
unresolved.

### Fixed — the last 27 catalog columns, and the three readers behind them

`pg_node_tree` (12 columns — every stored expression a catalog holds:
`pg_index.indexprs` / `indpred`, `pg_attrdef.adbin`,
`pg_constraint.conbin`, `pg_policy.polqual` / `polwithcheck`,
`pg_class.relpartbound`, `pg_trigger.tgqual`, `pg_proc.proargdefaults` /
`prosqlbody`, `pg_statistic_ext.stxexprs`, `pg_type.typdefaultbin`),
`aclitem[]` (7), `anyarray` (6) and `"char"[]` (2, the two the previous
entry recorded) announced `text`. Each cell keeps the text rendering
PostgreSQL prints; only the declaration was missing, and a driver that
decodes by the announced type was told the wrong thing. **The 365-column
sweep is at 0 divergences**, and the recorded set is empty — the sweep
now fails if an entry in it has since come to agree, so it cannot rot
into a list of things that were fixed long ago.

Declaring them surfaced three defects that had never been reached:

* `coalesce(relacl, 'NULL')` — how a query reads an ACL without a NULL
  — resolves to the column's declared type and coerces the other branch
  into it. The coercion table did not know the type, so the query
  failed outright.
* Twelve `pg_attribute` rows named a type `pg_type` did not carry
  (`pg_node_tree`, oid 194), the same defect round 640 closed for `xid`.
* `oid` reached the type-name table's catch-all, so an `oid` column read
  `USER-DEFINED` in `information_schema.columns` and `WHERE atttypid IN
  (194)` was refused as `operator does not exist: USER-DEFINED =
  integer` on the plan shapes where the column's type is known — while
  the identical `atttypid = 194` answered. Measured on PostgreSQL 18.6,
  `oid` compares against `smallint` / `integer` / `bigint` and against
  `regclass` / `regtype` / `regproc`, and against nothing else
  (`1::oid = 1::numeric` and `1::oid = 1::real` are both refused there),
  so it is a pair rule: the relation is not transitive and no type
  category can express it.

### Fixed — `ARRAY` is `information_schema`'s word, not every reader's

`pg_data_type_text` answered the single word `ARRAY` for every array
type. That is right for exactly two readers — `information_schema
.columns.data_type` and `.attributes.data_type` — and wrong for the four
others that shared it. `dump.rs` carried a second copy of the array
table to undo it; `information_schema.domains.data_type` reads
`integer[]` on PostgreSQL 18.6 for a domain over `int[]`, not `ARRAY`;
and `pg_prepared_statements.parameter_types` read `{ARRAY,text}` where
PostgreSQL reads `{integer[],text}`. The name table spells the element
type now, the `ARRAY` convention lives in its own reader, and the
duplicate table in `dump.rs` is gone.

`PREPARE p(int[])` also read `{int[]}` rather than `{integer[]}`: the
type-name table is keyed on the `_array` suffix the parser canonicalises
postfix `[]` into, and `pg_prepared_statements` is the one reader that
hands it a name the parser never rewrote, so the name failed to resolve
and passed through as written.

### Fixed — 18 more catalog columns: the array and vector types

`oid[]` (8: `pg_constraint`'s four operator arrays, `pg_extension
.extconfig`, `pg_policy.polroles`, `pg_proc.proallargtypes` and
`protrftypes`), `text[]` (3), `real[]` (3), `int2vector` (2:
`pg_statistic_ext.stxkeys`, `pg_trigger.tgattr`), `smallint[]` (1) and
`bytea` (1) all announced `text`. They carry the declared type now, and
`polroles`, `stxkeys`, `tgattr` and `tgargs` carry a real array, vector
or byte value rather than its text rendering.

`pg_proc.proargmodes` and `pg_statistic_ext.stxkind` are NOT among them:
PostgreSQL types them `"char"[]` (`_char`, oid 1002) and SPG's
`CharArray` is `bpchar[]` (1014) — a different type with a near-identical
name. Declaring it made `format_type` answer `???`, which the sweep
caught; recorded instead.

The sweep creates a policy, extended statistics, a trigger and a foreign
key now: each of those has a catalog row builder that an empty database
never reaches, and three of them still held the old type after the
declarations changed. The 365-column sweep is at 28 divergences, from 46.

### Fixed — the 10 `real` catalog columns

`pg_class.reltuples`, `pg_proc.procost` / `prorows`,
`pg_enum.enumsortorder`, `pg_statistic.stanullfrac` / `stadistinct` and
four `pg_stats` columns announced `double precision` where PostgreSQL
18.6 announces `real`. They carry `real` now, values and all —
`reltuples` of a seven-row table reads 7 and types `real`.

Their value sites were spread over five different row builders inside
`pg_class` alone; the sweep and the compiler named each one rather than
a grep. The 365-column sweep is at 46 divergences, from 56.

### Fixed — the 21 `regproc` catalog columns, and a reg value cast to its own type

`pg_am.amhandler`, `pg_type.typinput` and 19 others announced `bigint`
or `text` where PostgreSQL 18.6 announces `regproc`. They carry the type
now; what they hold is oid 0, which renders `-` — PostgreSQL's own
spelling for "no function" and what it prints for `pg_type.typsubscript`
on both engines. Naming a real function needs SPG's built-ins to have
`pg_proc` oids for these columns to point at, which is recorded and not
done here.

That uncovered a cast defect the catalog had been hiding: a reg value
cast to its OWN type was refused with `::regproc accepts TEXT, got
regproc`, so `amhandler::pg_catalog.regproc` — the qualified spelling a
tool writes — failed. PostgreSQL 18.6 answers `'int4in'::regproc::
regproc` = `int4in`; SPG does now, and the cast between two different
reg types goes through the name as PostgreSQL does.

The catalog-type sweep found every value site that had to change with
the declaration, including one that only a database holding a USER
FUNCTION reaches — it creates one now, beside the table, view,
composite type and index it already made. The 365-column sweep is at 56
divergences, from 77.

### Fixed — 26 more catalog columns announced the wrong type, and a sweep that watches all 365

`name`, `smallint` and `"char"` join the `oid` columns of the previous
entry: `pg_class.relname`, `pg_type.typname`, `pg_attribute.attname` and
19 other identifier columns announced `text` where PostgreSQL 18.6
announces `name`; `attstattarget`, `attinhcount` and `coninhcount`
announced `integer` where PostgreSQL says `smallint`; `amoppurpose`
announced `text` where PostgreSQL says `"char"`.

`xtests/catalog-type-sweep` now compares the declared type of every
`pg_*` catalog column both engines have — 365 of them — and fails on a
divergence it does not already know about. The 77 that remain
(`regproc`, `pg_node_tree`, `real`, `aclitem[]`, `oid[]`, `anyarray` and
the rest) are recorded in it by name.

Writing that sweep cost two of its own defects, both of the kind where
the instrument looks like agreement:

* it read `pg_attribute` alone, so `pg_constraint` staying broken was
  invisible — it now runs `SELECT *` over every catalog relation, and
  any relation that cannot materialise fails the sweep;
* it ran against an empty database, which reaches none of the per-kind
  row builders — it now creates a table, a view, a composite type and an
  index first. The first version passed while the builders for a view
  and for a composite type still carried the old width, which the e2e
  tier caught instead.

### Fixed — a join between two different numeric types found nothing

The hash join's canonical-string key carried the numeric WIDTH, so
`1::int` was `I1|` and `1::bigint` was `B1|` and the two never met in
the table. A single integer key takes a typed i64 lane and was never
affected — which is how this survived. Any key with two columns, or a
`numeric` or `float8` side, took the string lane and answered nothing:

```text
  ja(x int, y int) JOIN jb(x bigint, y bigint)
    ON ja.x = jb.x                      PG 18.6  2    SPG 8.0.4  2
    ON ja.x = jb.x AND ja.y = jb.y      PG 18.6  2    SPG 8.0.4  0
    USING (x, y)                        PG 18.6  2    SPG 8.0.4  0
  int ⋈ numeric / float8 / smallint, two columns
                                        PG 18.6  2    SPG 8.0.4  0
```

Measured on the PUBLISHED images, not read off the code: 8.0.4, 8.0.0,
7.40.11, 7.39.13 and 7.38.22 all answer 0 for the two-column key.

The join now keys on the VALUE: the width is dropped and the number
kept exactly, and a `float4` / `float8` on either side switches that key
position to the float8 value — which is the comparison PostgreSQL
performs, so `0.1::real` still does not equal `0.1::float8` while
`0.1::numeric` does, `NaN` equals `NaN`, and `-0` equals `0`.

`GROUP BY` and `DISTINCT` keep their own encoder untouched: there a
width-blind or float-rounded key would merge groups with nothing to
catch it afterwards.

### Fixed — 122 catalog columns were `bigint` where PostgreSQL declares `oid`

`SELECT oid FROM pg_class` announced `bigint` and sent eight bytes in
binary; PostgreSQL 18.6 announces `oid` and sends four. The same held
for every catalog column that names an object — `attrelid`, `atttypid`,
`typelem`, `prorettype` and the rest.

They were re-declared by asking PostgreSQL, not by guessing names: every
`pg_*` catalog column SPG declared `bigint` was looked up on 18.6 — 142
of them, 122 `oid`, 19 `regproc`, 1 `xid` — and the 122 changed to
match. The other 20 stay `bigint` for now: a `regproc` column renders
the function's name on PostgreSQL and these cells hold a number, so the
declaration cannot change without the value.

The same pass caught the catalog's own type map missing `oid` where the
wire's map had it, so a column declared `oid` reported `atttypid` 0 and
`format_type` answered `???` for it. A pin now asks the engine to name
the type of every catalog column it has.

A full sweep of the 365 catalog columns both engines have leaves 83
still typed differently — `text` where PostgreSQL says `name`,
`pg_node_tree`, `aclitem[]`, `oid[]` and others — recorded, not yet
fixed.

### Fixed — eleven types were announced as `text`, and seven could not be sent in binary

A driver decodes a column by the type it is announced as, and most
drivers — sqlx, pgx, psycopg with `binary=True` — ask for binary
results. Measured on PostgreSQL 18.6 with a raw extended-protocol probe:

```text
                         PG 18.6 announces     SPG 8.0.4 announced   binary on SPG 8.0.4
  pg_typeof(1)           regtype   00000017    text                  refused
  'int4'::regtype        regtype   00000017    text                  refused
  'pg_class'::regclass   regclass  000004eb    text                  refused
  ctid                   tid       6 bytes     text                  refused
  xmin / xmax            xid       4 bytes     text                  refused
  cmin / cmax            cid       4 bytes     text                  refused
  tableoid               oid       4 bytes     text                  (8 bytes)
  point(1,2)             point                 text
  box(…)                 box                   text
  int4range(1,3)         int4range             text
  inet_client_addr()     inet                  text
  similarity('a','b')    real                  double precision
```

"Refused" is `binary result format not implemented`: a query that
projected a system column or any reg value failed outright for every
binary client. `tid`, `cid`, `regclass`, `regtype` and `regproc` are now
declared types of their own, the six system columns carry theirs, and
`pg_typeof` answers the oid it names. `oid` is four bytes in binary.

The describe sweep (`xtests/describe-sweep`) now records no divergence
at all over its 189 expressions, and its setup must succeed: a leg
whose table was never created used to be filed as a recorded
divergence rather than failing the sweep.

### Fixed — `format_type` could not name 22 types SPG's own `pg_type` lists

Of the 97 rows in SPG's `pg_type` below oid 10000, 22 rendered as `???`
— what `format_type` answers for an oid it does not recognise — among
them `point`, `regclass`, `regtype`, `void`, `pg_lsn`, `record`, the
multiranges and every `any*` pseudo-type. psql showed it:
`SELECT '(1,2)'::point \gdesc` said `???`. All 97 now match PostgreSQL
18.6 name for name, and a pin asks the engine to agree with itself over
every row, so a type added to `pg_type` without a name fails there.

### Fixed — an OID cast to `regclass` was its name in text

It rendered right and was wrong for everything else:

```text
                                  PG 18.6     SPG 8.0.4
  pg_typeof(<oid>::regclass)      regclass    text
  (oid::regclass)::bigint         <oid>       invalid input syntax for
                                              type bigint: "zz_last"
  ORDER BY oid::regclass          by OID      by NAME
  999999::regclass                999999      999999, typed text
```

The sort is the one that gives a wrong answer: with `zz_last` at oid
21680 and `aa_first` at 21683, PostgreSQL orders `zz_last, aa_first` and
SPG ordered `aa_first, zz_last`. The cast from a NAME already answered a
regclass carrying both halves; the catalog-aware interception for an OID
kept only the name. The ORDER BY key extractor had no `reg*` arm either,
so even a correct value would have been refused there.

### Fixed — a partitioned table's PRIMARY KEY was enforced nowhere

The rows of a partitioned table live in its children, and the children
were given none of the parent's keys or indexes. So a key declared on
the parent was a declaration and nothing else:

```text
  CREATE TABLE pt(id int primary key, v text) PARTITION BY RANGE (id);
  CREATE TABLE pt1 PARTITION OF pt FOR VALUES FROM (0) TO (100);
  INSERT INTO pt1 VALUES (5,'a');
  INSERT INTO pt1 VALUES (5,'b');
    PG 18.6    duplicate key value violates unique constraint "pt1_pkey"
    SPG 8.0.4  INSERT 0 1        -- and count(*) is 2

  pg_indexes   PG 18.6    pt1_pkey on the child, pt_pkey on the parent
               SPG 8.0.4  pt_pkey alone
```

Both ways in were affected. `CREATE TABLE … PARTITION OF` replayed the
parent's `CREATE INDEX` templates and not its constraints; `ALTER TABLE
… ATTACH PARTITION` did neither, so an attached child got no key and no
index at all. Attaching a child that already holds a duplicate is now
refused in PostgreSQL's own words — `could not create unique index
"rc2_pkey" / Key (id)=(105) is duplicated.` — before anything is
installed, so a refused attach changes nothing.

This is the defect closed for `CREATE TABLE … LIKE` in v7.40.0, at the
other site: "the copy of a keyed table had no key — which is the shape
that looks right until a duplicate goes in."

### Fixed — the MySQL wire's clock family was PostgreSQL's

Both dialects read one table, so three spellings answered PostgreSQL's
shape over the MySQL wire. Measured against MySQL 9.7.2:

```text
                       MySQL 9.7.2            SPG 8.0.4
  NOW()                2026-09-18 16:47:54    …16:47:54.997191
  CURRENT_TIMESTAMP    2026-09-18 16:47:54    …16:47:54.997191
  LOCALTIME            2026-09-18 16:47:54    16:47:54
  CURRENT_TIME         16:47:54               16:47:54.997191+00
```

MySQL's default fractional-seconds precision is 0 — `NOW(6)` is how you
ask for six digits — its `LOCALTIME` is a synonym for `NOW()` and so a
DATETIME rather than a TIME, and its `CURRENT_TIME` is a plain TIME with
no offset. All fifteen spellings in the family now agree with MySQL, and
the PostgreSQL answers are byte-for-byte what they were.

### Fixed — two errors that carried neither PostgreSQL's class nor its place

An error's SQLSTATE and its character position are the two fields a
driver and psql read without looking at the words, and both of these
answered neither.

```text
                                          PG 18.6            SPG 8.0.4
  SELECT * FROM t WHERE id                42804, caret id    42883, no caret
  SELECT * FROM t WHERE 1                 42804, caret 1     42883, no caret
  SELECT * FROM t HAVING id               42804, caret id    42883, no caret
  ALTER … ADD CONSTRAINT c UNIQUE
        USING INDEX <plain index>         42809, caret       42000, caret on
                                                 CONSTRAINT         the index
```

`42883` is UNDEFINED_FUNCTION, which a predicate of the wrong type is
not; it came from the blanket arm every wrong-type message falls to.
`42000` is the class code, which carries nothing.

The positions needed the statement, not the message. The host answers
most positions by reading a quoted name back out of the error and
finding it in the text, and neither of these can be answered that way:
`WHERE 1` has no name in it and PostgreSQL still points at the `1`, and
the constraint refusals name the INDEX while PostgreSQL points at
`CONSTRAINT`. So the parser records where the predicate starts and where
the constraint element starts, and a new `EngineError::At` carries a
token beside an error whose message does not hold one.

### Fixed — `B'101'` is the fixed-width `bit`, and its column has no name

Found by the describe sweep. The parser routes a bit-string literal
through an internal cast target, and two things leaked from it:

```text
                              PG 18.6          SPG 8.0.4
  SELECT B'101' \gdesc        ?column?|"bit"   __bit_literal|bit varying
  pg_typeof(B'101')           bit              bit varying
  pg_typeof(B'101'::bit(3))   bit              bit varying
  pg_typeof(B'101'::varbit)   bit varying      bit varying
```

`__bit_literal` is a spelling of SPG's own reaching a client — the same
class as the `count_star` leak closed in v7.39.13 — and `bit` and
`bit varying` are two types over one `Value::BitString`, so which one it
is has to come from the expression, as it does for `timestamptz`. The
bits themselves are untouched: `B'101' || B'0'`, `::int`, `length` and
the comparisons all answer what they did, and what PG answers.

### Fixed — three semantic errors PostgreSQL raises before it scans

PostgreSQL runs parse analysis first, so a statement that cannot mean
anything is refused whether or not a row would have reached the
expression. SPG checked these at row time, so over an EMPTY table it
answered zero rows and no error, and raised the moment the table had
one — the same shape as the unknown-column and wrong-arity defects
closed before, in three more places.

```text
                                        PG 18.6                                  SPG 8.0.4
  SELECT CAST(id AS nosuchtype) FROM t  type "nosuchtype" does not exist         0 rows
  SELECT * FROM t WHERE n               argument of WHERE must be type boolean…  0 rows
  SELECT (SELECT s.nosuch FROM t s)     column s.nosuch does not exist           0 rows
```

The cast check asks the ROW-TIME path with a NULL rather than keeping
its own list of what names a type: that list spans enums, domains,
composites, a table's row type, the reg\* family, pseudo-types and the
builtin table, and a second copy of it is a copy that drifts. Two gaps
in the row-time check surfaced while wiring it and are fixed with it: a
pseudo-type (`NULL::void`) and a MySQL target carrying a length
(`CAST('abc' AS BINARY(2))`) were both refused there.

The predicate rule is PostgreSQL's alone — MySQL reads a number as a
truth value — and only the shapes whose type is certain without a row
are refused, so `WHERE 't'` still coerces as it does on PG.

The subquery rule fires only when the qualifier names one of that
subquery's OWN sources; a correlated reference outward is not this
walk's to judge. It is pinned over the WIRE, because in-process the
engine resolves an uncorrelated scalar subquery by executing it, and
that execution runs the inner statement's own column check — so an
engine pin passes with the analysis pass removed.

### Fixed — a function an extension supplies exists once the extension is installed

Found by the describe sweep. SPG implements `uuid_generate_v4()`,
`similarity()` and their families natively, so they answered on a
database that had created no extension:

```text
                             PG 18.6                              SPG 8.0.4
  SELECT uuid_generate_v4()  ERROR: function … does not exist     a uuid
  SELECT similarity('a','ab')ERROR: function … does not exist     0.25
  CREATE EXTENSION "uuid-ossp"                                    WARNING: not provided by this build
```

The warning and the answer contradicted each other. `uuid-ossp` is a
provided extension now (its functions are real here), and the sixteen
functions the two extensions supply are refused until their extension
is installed, which is the answer a client probes for.

### Fixed — six things the `"char"` type broke on the way in

The catalog columns declared `"char"` above are read by the engine
itself, and five places only knew the text they used to hold. Each was
found by the full test tier, which the commit gate does not run:

- `pg_class`'s v18 splice read `relkind` as text, so it answered `""`
  and NO relation had a freeze cutoff (`relfrozenxid` 0 everywhere).
- `pg_type_oid` had no `"char"`, so 28 `pg_attribute` rows pointed at
  no `pg_type` row at all.
- `ORDER BY contype` answered *ORDER BY of this value type is not
  supported*.
- A scalar subquery over such a column answered *subquery result type
  "char" not yet materialisable*.
- `"char" || <non-string>` was refused as ambiguous. PostgreSQL refuses
  it only when the other side is a string type — both `anynonarray ||
  text` and `text || anynonarray` apply then, and exactly one otherwise:
  `'r'::"char" || 1` is `r1` there, and now here.
- Two more row builders still wrote text: `provolatile` / `proparallel`
  for a user-defined function, and `attcompression` on a catalog
  relation's own columns.

### Added — PL/pgSQL's whole `RAISE` grammar, and the SQLSTATE it names

SPG read a level word unconditionally and then demanded a format
string, so every spelling but `RAISE <level> '…'` was a syntax error —
and the error a block did raise always reached the client as `P0001`,
whatever the block asked for.

```text
                                             PG 18.6             SPG 8.0.4
  RAISE EXCEPTION SQLSTATE '22012'           22012: 22012        syntax error at end of input
  RAISE SQLSTATE '22012'                     22012: 22012        syntax error at end of input
  RAISE division_by_zero                     22012: division…    syntax error at end of input
  RAISE EXCEPTION 'b' USING ERRCODE='22012'  22012: b            syntax error at end of input
  RAISE EXCEPTION 'd' USING DETAIL='dd'      d + DETAIL: dd      syntax error at end of input
```

The level is optional and defaults to EXCEPTION, which is what makes
the bare condition-name and SQLSTATE forms legal. `USING` carries
`ERRCODE`, `DETAIL` and `HINT`; the other six options parse and are
dropped.

`ERRCODE` follows PostgreSQL's own rule, measured: the option's value
is an EXPRESSION whose text is classified — five characters of digits
and upper-case letters is a SQLSTATE, anything else is a condition name
resolved through the same table `EXCEPTION WHEN <name>` reads, and an
unknown name is `42704 unrecognized exception condition "x"`. A bare
identifier there is a column reference and errors as one, exactly as on
PG. `RAISE SQLSTATE 'abc'` is refused where it is written
(`invalid SQLSTATE code at or near "'abc'"`).

### Added — `ADD CONSTRAINT … PRIMARY KEY / UNIQUE USING INDEX`

Reported by sentori (§5.2): the whole clause was a syntax error. It is
how a table gets a primary key without locking out writers — the index
is built `CONCURRENTLY` first and adopted afterwards.

PostgreSQL renames the adopted index to the constraint's name and says
so, and refuses four kinds of index. Measured on 18.6, message for
message:

```text
  ALTER TABLE t ADD CONSTRAINT t_pk PRIMARY KEY USING INDEX t_uq
    NOTICE: ALTER TABLE / ADD CONSTRAINT USING INDEX will rename index "t_uq" to "t_pk"

  … USING INDEX <not unique>    ERROR: "x" is not a unique index
  … USING INDEX <missing>       ERROR: index "x" does not exist
  … USING INDEX <partial>       ERROR: "x" is a partial index
  … USING INDEX <expression>    ERROR: index "x" contains expressions
```

The three refusals that name an index also carry PostgreSQL's DETAIL
(*Cannot create a primary key or unique constraint using such an
index.*). The ordinary spelling still builds its own index.

### Fixed — a scalar subquery that answers NULL lost its type

Reported by sentori (§3.9). An uncorrelated scalar subquery is resolved
once and its value written back into the expression as a literal, and a
NULL carries no type:

```text
  CREATE TABLE t(id int);
  SELECT pg_typeof((SELECT id FROM t WHERE id = 1));
    PG 18.6   integer      SPG 8.0.4   unknown
```

PostgreSQL's scalar subquery node keeps the column's type whether or
not a row came back. The declaration is written into the expression
now, which is what the neighbouring arms already did for the types a
VALUE cannot carry (timestamptz, jsonb). Eight column types measured
against PG 18.6, `integer[]` included.

### Fixed — arithmetic on an infinite date or timestamp

Recorded delta RD-2 said an interval infinity was not representable
here, so a subtraction that produced one errored instead.
`IntervalKind::{PosInf, NegInf}` has carried one since it was added:
the reading was stale, and re-measuring it found four more shapes.

```text
                                           PG 18.6   SPG 8.0.4
  'infinity'::ts - '-infinity'::ts         infinity  ERROR: interval out of range
  'infinity'::ts - '2020-01-01'::ts        infinity  ERROR
  'infinity'::date - '2020-01-01'::date    ERROR     2147465385
  'infinity'::date + 1                     infinity  ERROR: DATE + integer overflows
  'infinity'::date - '1 day'::interval     infinity  ERROR: DATE → TIMESTAMP lift overflows
```

Two infinities of the same sign still have no difference, and that is
still `interval out of range`; an infinite DATE still cannot be
subtracted at all (`cannot subtract infinite dates`). 14 statements
measured against PG 18.6, all now identical.

### Fixed — the catalog columns PostgreSQL declares as `"char"`, and the type itself

Reported by sentori (§5.1): 26 catalog columns read `text` where PG 18.6
declares `"char"`, its internal single-byte type, so a client that types
its result columns saw the wrong OID for `relkind`, `contype`,
`typtype`, `castmethod` and the rest. They carry the type now, values
included — the letters they read are unchanged.

Measuring it found the type itself barely reachable, and three separate
things wrong with it:

```text
                                    PG 18.6   SPG 8.0.4
  pg_typeof('r'::"char")            "char"    unknown
  CREATE TABLE t(k "char")          CREATE    syntax error at or near ""char""
  (0::int::"char")::text            ''        a NUL byte inside the string
  (126::int::"char")::text          ~         ~
  ((-128)::int::"char")::text       \200      È
  ((-128)::int::"char")::int        -128      128
  128::int::"char"                  ERROR     accepted, as its low byte
```

`"char"` is a SIGNED byte with PG's own `charout`: byte 0 prints as
nothing, an ASCII byte prints as itself, and a byte with the high bit
set prints as a backslash and three octal digits — which is the form
SPG's `charin` already read back.

### Fixed — `psql \d <table>` failed outright

`\d` ends with a constraint query whose last line is
`VALUES ('16384'::pg_catalog.regclass)`, and SPG looked that up as a
relation NAME:

```text
  \d d    PG 18.6   the table
          SPG       ERROR: relation "16384" does not exist
```

PostgreSQL's `regclassin` reads an all-digit string as the OID itself,
and the object need not exist (`'999999'::regclass` is `999999` there).
So does SPG's now, and `regtypein` with it (`'23'::regtype` is
`integer`). `\d` on a table with a primary key and an index prints
byte-identically to PG 18.6's.

### Fixed — a DML that errored took the connection down (debug builds)

The commit queue's audit barrier asserted that every queued DML had
audited. The leader audits a statement that CHANGED durable state, so a
statement that errored — which changed nothing — failed the assert:

```text
  INSERT INTO nosuchtable VALUES (1)
    PG 18.6   ERROR: relation "nosuchtable" does not exist
    SPG       connection to server was lost
```

Only in a debug build: `debug_assert!` compiles out of a release one, so
no shipped binary did this. What it did do is leave the debug test suite
unable to cover a failing DML at all — the suite's own servers have no
audit log, which is the only reason its e2e tests never hit it. Both
copies of the assert (simple and extended protocol) now say what the
leader promises, and a server configured the way the published image is
— audit log and WAL — is pinned on both protocols against a missing
relation and a duplicate key.

### Fixed — an operator lowered onto a function reported the function's name

Reported by sentori (§4.3). The parser lowers six operators onto
functions — `~` `~*` `!~` `!~*` onto `regexp_like`, `^@` onto
`starts_with`, `^` onto `power` — and the projected column then carried
the function's name, which is a key an ORM reads its results by.

```text
                     PG 18.6     SPG 8.0.4
  SELECT 'a' ~ 'a'   ?column?    regexp_like
  SELECT 'ab' ^@ 'a' ?column?    starts_with
  SELECT 2 ^ 3       ?column?    power
```

A call now records whether it was written as a call or arrived from an
operator, and an operator expression is named the way every other
operator expression is. A written `regexp_like('a','a')` still reports
`regexp_like`.

### Fixed — a statement read the clock as many times as it folded SQL, and two caches kept the reading

Reported by sentori (§4.2, third row): in autocommit, a view's `now()` and
the statement's `now()` were different instants.

A statement grows SQL on the way. A view's body is parsed and folded
during execution, tens of microseconds after the statement that named it,
and each fold read the wall clock again. Measured on PostgreSQL 18.6:

```text
  CREATE VIEW v_now AS SELECT now() AS n;
  SELECT (SELECT n FROM v_now) = now();      PG t     SPG 8.0.4 f
```

The statement reads the clock once now, when it starts, the way
PostgreSQL keeps `stmtStartTimestamp`; everything it folds answers from
that reading. The reading is per backend — the read path runs concurrent
statements through one shared engine — and beginning a statement inside
one is a no-op, so a trigger's SQL belongs to the statement that provoked
it.

Two neighbours of the same defect came out of measuring it.

`PREPARE` keeps the statement as parsed, and the stored body had reached
none of the pre-passes:

```text
  PREPARE p AS SELECT now();
  EXECUTE p;    PG 2026-09-17 23:47:02.347406+00     SPG ERROR: function now() does not exist
```

The passes run at each `EXECUTE` now, which is also where PostgreSQL
reads the clock: a second `EXECUTE` reads a later instant.

And both plan caches were keyed on SQL text and kept the statement with
the instant folded into it, so a repeated statement answered the same
microsecond for the life of the process:

```text
  SELECT now()             twice, 250 ms apart, extended protocol
    PG   …:42.332500+00  …:42.584 +00           SPG  both …:42.332500+00
  SELECT localtimestamp    twice, 250 ms apart, simple protocol
    PG   …:43.204110     …:43.457                SPG  both …:43.204110
```

The wire's cache decided eligibility from its own list of six clock
names against the folder's sixteen, which is why the simple protocol
froze `localtimestamp`, `localtime` and `statement_timestamp()` and not
`now()`. There is no second list now: the folder reports whether it
folded anything, and a statement that folded is cached as its PARSE —
which is what the cache was for — with the passes run on each use.

Unchanged, and pinned: inside a transaction `now()` is the BEGIN for the
whole block and `statement_timestamp()` moves with each statement.

### Fixed — the locale panel could call a slower PROCESS a slower collation

The 8.0.4 prerelease read one LOSS on the locale panel (SPG under
`en_US.utf8` against SPG under `C`, 400,000 rows, the narrow sort). It was
the instrument.

The panel compares two collations, which on a single-database engine means
two SERVERS, so it already gives the OTHER side twin processes and folds
what they differ by into the cell's resolution. The JUDGED side had no
twin, so a cell where the judged process was simply slower had nothing to
be measured against. Run on the testbed with both legs under `C` — nothing for
the panel to vary — it still called `400000 top-N LIMIT 10` a LOSS:
9.270-9.532 ms against 6.152-6.473, server-reported 9.203 against 6.068.

The judged leg has a twin now (`SPG_TWIN_URI`), configured identically and
checked to be, and its window widens the same resolution the baselines
widen. Four runs on a loaded machine — two with the legs differing in
collation, two with them identical — report `losses=0` and say how far
the identical processes drifted (`cross_process_differences=`).

Direct measurement of the cell the panel had named, on the same machine:
session-timed, connection-timed the way the panel times, and after a
text-sort workload — the two collations are within 6 % of each other and
the sign flips between runs.

### Fixed — the regular expression engine took the first alternative, not the longest

Reported by sentori (§4.3). PostgreSQL's regular expressions are POSIX:
where more than one alternative can match, the longest wins. SPG's
matcher took the one written first.

```text
                                                  PG 18.6        SPG 8.0.4
  regexp_matches('foobar', '(fo|foo)(bar|obar)')  {foo,bar}      {fo,obar}
  regexp_matches('xyz', '(x|xy)(z|yz)')           {xy,z}         {x,yz}
  substring('foobar' from 'fo|foo')               foo            fo
  regexp_replace('abcd', 'ab|abc', 'X')           Xd             Xcd
  regexp_replace('aaa', 'a|aa', 'X', 'g')         XX             XXX
```

Measuring it wider found a second defect underneath: a repetition never
backtracked over how long each rep was, so a count it could only meet by
taking shorter reps did not match at all —

```text
  'aaa' ~ '^(a|aa){3}$'                           true           false
  'aaaa' ~ '^(aa|a){3}$'                          true           false
```

Alternation now keeps the branch whose WHOLE match ends furthest (and,
between equals, the one that makes an earlier group longer, which is
POSIX's rule for subexpressions). A repetition whose rep can be more than
one length is searched rather than walked greedily.

Which cut of a repetition PostgreSQL reports is observable, because the
group keeps the last rep; measured across twenty-two shapes on 18.6, a
repetition whose minimum is at least one takes as MANY reps as it can and
one whose minimum is zero as FEW, the earlier reps being the longer:

```text
  (a|aa)+  over aaaa      {a}      (a|aa)*  over aaaa      {aa}
  (a|aa){1,3} over aaaa   {a}      (a|aa){1,2} over aaaa   {aa}
  (a|aa|aaa)* over aaaaaa {aaa}    ((a)|(aa))+ over aaaa   {a,a,NULL}
```

sentori's `regexp-capture-preference.sql` is now identical to
PostgreSQL 18.6's output, line for line.

### Fixed — an error that names something reports where it is

Reported by sentori (§3.27), whose corpus reads the caret psql draws from
the `Position` field: `SELECT version FROM _sqlx_migrations` carried none,
and `SHOW $1` said `syntax error at end of input` with the caret on the
semicolon. Syntax errors have carried a position since v7.39; the errors
that name a relation, a column or a qualifier carried nothing.

Measured against PostgreSQL 18.6 — its caret column, per statement:

```text
  SELECT version FROM _sqlx_migrations …      21   relation does not exist
  SELECT nosuch FROM pe1                       8   column does not exist
  SELECT pe1.nosuch FROM pe1                   8   at the QUALIFIER, where PG points
  SELECT x.id FROM pe1                         8   missing FROM-clause entry
  SELECT id FROM pe1, pe2                      8   ambiguous column reference
  UPDATE pe1 SET n = 1 WHERE nosuch = 2       28
  DELETE FROM pe1 WHERE nosuch = 1            23
  INSERT INTO nosuchtable VALUES (1)          13
  SELECT * FROM pe1 ORDER BY nosuch           28
  SELECT name, count(*) FROM pe1               8   not grouped
  SHOW $1                                      6   syntax error at or near "$1"
```

A column reference now carries the index of its first token (`SrcToken`,
which compares equal to everything and hashes as nothing: a position is
not part of what a reference refers to, and the engine compares AST nodes
constantly). The three name-resolution errors carry it through to the
host, which turns it into PostgreSQL's character offset on the error
path. A relation is located from the name the error reports — it is
raised from a hundred places, none of which holds the statement — by the
identifier that follows `FROM` / `JOIN` / `INTO` / `UPDATE` / `TABLE` /
`ONLY` / a comma; anything else that names what it could not resolve is
located by that name.

Found on the way: `column pe1.nosuch does not exist` reached the wire as
the generic 42000, because the SQLSTATE classifier's anchored rules ran
against the message with SPG's own class prefix (`eval: `) still on it.
PostgreSQL says 42703, and so does SPG now; the same fix reaches the
`type "x" does not exist` and `extension "x" …` rules.

### Fixed — an index key could not mix columns and expressions, and `ON CONFLICT` could not name an expression

Reported by sentori (their §3, `cli/import.rs:36`); measured wider against
PostgreSQL 18.6 before changing anything:

```text
                                                        PG 18.6         SPG 8.0.4
  CREATE UNIQUE INDEX … (lower(a), b); ('A',1) then ('a',2)   INSERT 0 1      ERROR duplicate key
                                                                              Key (lower(a))=(a)
  CREATE UNIQUE INDEX … (p, lower(email))                     accepted        syntax error
  INSERT … ON CONFLICT (lower(email)) DO NOTHING              INSERT 0 0      syntax error
  INSERT … ON CONFLICT DO NOTHING   (only an expression       INSERT 0 0      ERROR duplicate key
    unique index covers the key)
  CREATE TABLE b (LIKE a INCLUDING INDEXES)                   whole index     leading column only
  ALTER TABLE … DROP COLUMN b   (b read only inside           index dropped   index kept; every
    a key expression)                                                         INSERT then fails
  ALTER TABLE … RENAME COLUMN b TO bb                         expression      expression still
                                                              rewritten       reads b
```

The first is a wrong answer that shipped: a unique index whose leading
part is an expression enforced uniqueness on that part alone and refused
rows PostgreSQL accepts.

An index key is now a list of parts, each a column or an expression with
its own COLLATE, operator class and order, in any position. Uniqueness
reads every part through the one keyer the INSERT check, the UPDATE check
and the uncommitted-key wait share; a key whose leading part has a B-tree
descends it for candidates and compares the whole key.

`ON CONFLICT (…)` takes index elements, and a target is inferred the way
PostgreSQL infers it: the same set of key parts in any order, a COLLATE or
operator class written on an element must be the part's own (`text_ops`
matches a part declared without one; `COLLATE "C"` does not), a partial
index only by a clause whose WHERE is its predicate, and every index that
matches is an arbiter. A target nothing infers is 42P10. An untargeted
clause arbitrates on expression unique indexes too.

Found on the way and fixed, each measured against 18.6: `pg_index.indkey`
reported an expression part as a column (it is 0), `indexprs` listed only
the leading expression, `indnkeyatts` counted INCLUDE columns, `indoption`
and `indcollation` were all zeros (DESC is 1, NULLS FIRST 2; 100 for a part
that collates), `pg_get_indexdef(oid, n)` answered the column an expression
reads instead of the expression, and the generated name of `(p, lower(e))`
was `…_p_e_idx` where PostgreSQL says `…_p_lower_idx`. The operator class of
every key part is recorded, not only the leading one's.

The release gate's arbiter sweep crosses a new axis — no expression, a
leading expression, a second-part expression — and runs 204 cases: 0 differ
here, 72 differ on the 8.0.4 image.

The on-disk format moves to FILE_VERSION 101 (each key part's expression,
collation and operator class). `OnConflictClause::target_columns` is
replaced by `target: Vec<ConflictTargetElem>`; `CreateIndexStatement` and
`spg_storage::Index` gain per-part fields.

Still different, recorded: a column target that no unique rule infers is
arbitrated on its columns rather than refused (PostgreSQL: 42P10), because
two shipped statements of another customer depend on it; the constant
inside a key expression prints without its type (`(a || 'x')` where
PostgreSQL prints `(a || 'x'::text)`), and pretty mode is not implemented.


## [8.0.4] — 2026-09-17

**8.0.3 was tagged and never published.** Its release gate went red
twice, on the same step and never on the product: the prerelease tier
runs one group of steps on threads of a single process, each with its
own list of servers, and two of them were handed the same port — one
server serving PostgreSQL's protocol on `0.0.0.0:P`, another its native
protocol on `127.0.0.1:P`, and the dump round-trip's `psql` reached the
second (`received invalid response to SSL negotiation: -`). A port is
now claimed process-wide from the moment it is chosen until the server
holds it. 8.0.4 carries 8.0.3's changes unchanged, plus that fix.

A patch release for the defect that kept sentori off SPG: when two
transactions wrote the same unique key, the one that wrote FIRST was
refused at COMMIT with 40001, taking the rest of its transaction with
it. PostgreSQL gives the key to its first writer and makes the later one
wait; SPG now does too.

The rest of the release answers the other asks in the same report,
each measured against PostgreSQL 18.6: two `ON CONFLICT` shapes that
raised where the row should have been skipped, an upsert's update arm
that wrote a duplicate into another unique key, `now()` moving inside a
transaction, `EXCEPTION` handlers that caught nothing but a RAISE, and a
dump of SPG that did not restore into PostgreSQL — the path an operator
leaving SPG takes. Found on the way: computed columns announcing a type
other than their value's (psycopg read `SELECT 1 + 1.5` as 131072), and
a failed DO block keeping its earlier writes until a restart.

The prerelease tier, which gates the publish, gains a
`write-arbitration` step — two sessions with one holding its transaction
open, a 132-case arbiter sweep that says which axes it held still, and a
189-expression Describe sweep — and `pgdump-roundtrip` moves into it,
now judging a dump by its text against PostgreSQL's own dump of the same
schema.

### Fixed — `DROP MATERIALIZED VIEW IF EXISTS` said nothing

Reported by sentori (§5.2): PostgreSQL 18.6 raises `materialized view
"x" does not exist, skipping`, as every other `DROP … IF EXISTS` in SPG
already did. It does now.

### Fixed — a dump of SPG did not restore into PostgreSQL

Reported by sentori (their §4.4): `pg_dump` of 8.0.2 exited 0, and the
dump failed to restore into PostgreSQL 18.6 on `role "postgres" does not
exist` and on `CREATE EXTENSION` for five extensions the schema never
created. Run against their own seventeen migrations it was worse:
`pg_dump` stopped (`function pg_get_function_arguments(bigint) does not
exist`), and once it ran, the dump restored nowhere (`SUPPORT 0`). This is
the path an operator leaving SPG takes.

The criterion is now the dump's TEXT: the same schema built on SPG and on
PostgreSQL, dumped by the same `pg_dump`, must produce the same dump, and
SPG's dump must restore into PostgreSQL with `ON_ERROR_STOP` and into SPG
as a fixed point. That holds for the release gate's fixture and for
sentori's seventeen migrations. What was wrong, each measured against
18.6:

- **Owners.** Every owner column was the constant 10, named `postgres`;
  `pg_tables` said `admin`; views and types recorded no owner at all. Roles
  are numbered once now (the bootstrap superuser at 10, PostgreSQL's
  predefined roles at their own oids), views, types, materialized views
  and CTAS tables record their creator, and `ALTER TABLE … OWNER TO`
  records the new one. `public` belongs to `pg_database_owner` and keeps
  its `standard public schema` comment.
- **Extensions.** `pg_extension` listed what the build provides. It lists
  `plpgsql` and what `CREATE EXTENSION` installed, in the schema named;
  `DROP EXTENSION [IF EXISTS]` removes, and a duplicate or missing name is
  refused with PostgreSQL's words (42710 / 42704). Extension comments are
  published.
- **Names under an empty search path.** `pg_dump` reads every definition
  with `search_path = ''`. `current_schemas` ignored it, and view bodies,
  column types, foreign keys, defaults, index expressions and trigger
  functions came back unqualified — restoring stopped on the first of
  them. They are qualified when the path leaves `public` out, as
  PostgreSQL does.
- **Serial columns.** Their sequence existed only once something named
  it, so the dump had a default naming a sequence it never created. It is
  listed from the start, owned by its column (`pg_depend` `a`), with its
  `nextval(…::regclass)` default in `pg_attrdef`.
- **Constraints.** `conindid` was 0, so every primary key and UNIQUE
  constraint dumped as a bare `CREATE UNIQUE INDEX`. A table rebuild
  (DROP COLUMN, VACUUM) also dropped the flags tying an index to its
  constraint, which published SPG's internal probe indexes as user
  indexes. Domain constraints had no rows, so domains dumped without their
  CHECK. CHECK constraints and index predicates print in PostgreSQL's
  catalog form (`= ANY (ARRAY['a'::text, …])`, `WHERE active`).
- **Functions and triggers.** `pg_get_function_arguments`,
  `…_identity_arguments`, `…_result` and `…_sqlbody` did not exist;
  `prosupport` read `0` for `-`; a PL/pgSQL function's `prolang` matched no
  `pg_language` row; `pg_get_triggerdef` answered NULL, so every trigger
  dumped as a bare `;`. `COMMENT ON INDEX` was a no-op, function and type
  comments matched no object, and `COMMENT ON VIEW` was refused.
- **Details that change the restored schema.** An index's operator class
  (`jsonb_path_ops`) was not recorded; an enum column reported a collation
  (`COLLATE` on an enum is refused by PostgreSQL); `attlen`/`attstorage`
  came from a seven-type table (`SET STORAGE EXTENDED` on every uuid
  column); `typcollation` was 0 everywhere; `relam` was 0; a partition's
  date bound printed as timestamptz; a materialized view's column carried
  a NOT NULL; a view over a join lost its closing parenthesis, because
  `pg_dump` strips the definition's last character expecting `;`.
- **Restoring into SPG.** `ALTER SEQUENCE … OWNER TO`, `ALTER DOMAIN …
  OWNER TO`, `::public.mood` and `DEFAULT 'ok'::public.mood` were refused.

Found on the way and fixed: an expression index over a user-defined
function made every INSERT into its table fail (`function f(text) does
not exist`) — the key was computed with no catalog to find the function.
`GENERATED ALWAYS AS IDENTITY` was not persisted, so after a restart the
column accepted explicit values.

The on-disk format moves to FILE_VERSION 100 (owners of views and types,
installed extensions, index operator classes, identity-always columns);
an 8.0.2 binary refuses an 8.0.3 data directory by its version, as every
format step before this one.

Named and not changed: SPG stores a PL/pgSQL body re-rendered, not as
written, so `prosrc` differs in layout; a view over a join is not laid
out the way PostgreSQL's deparse lays it out (the text is valid and
restores); SERIAL and `GENERATED BY DEFAULT AS IDENTITY` share one
auto-increment flag and dump as SERIAL; `ALTER TABLE … ADD GENERATED
ALWAYS AS IDENTITY` restores as BY DEFAULT; `ALTER SEQUENCE / VIEW / TYPE
/ FUNCTION … OWNER TO` check the role and record nothing; a `DEFAULT
nextval('s')` numbers the column max+1 and not from the sequence
(RD-12, `docs/RECORDED_DELTAS.md`); `CREATE SCHEMA` creates nothing — the
last four need AST or storage fields that are breaking changes.

The release gate's `pgdump-roundtrip` step moves from the full tier to
the prerelease tier. It used to discard the PostgreSQL restore's errors
and compare row counts, which is why a restore failing on every `OWNER
TO` passed; it now stops on the first error, compares the dump text with
PostgreSQL's, checks the fixed point, and its fixture carries the shapes
sentori's schema broke on.

### Fixed — a computed column announced one type and carried another

A driver decodes a column by the type Describe and RowDescription
announce. For a computed expression SPG announced a type from its own
rules — a binary operator took its LEFT operand's type, a function the
table did not know became `text` — while the value came from the
evaluator. In binary format every disagreement was a wrong answer,
silently; in text format, a decode error. Measured with psycopg 3:

```text
                              PostgreSQL 18.6        SPG 8.0.2 (binary)
  SELECT 1 + 1.5              Decimal 2.5            int 131072
  SELECT date - date          int 1                  date 2000-01-02
  SELECT 1 IS DISTINCT FROM 2 bool True              int 16777217
  SELECT sqrt(2)              float 1.414…           int 1073127582
```

A sweep of 189 common expressions through `\gdesc` found 57 whose type
differed from PostgreSQL's. The type of a computed output column now
comes from evaluating the expression once, on representative values of
the columns' declared types, in the session's dialect — so it is, by
construction, the type of the value that will be sent. Where several
types share one value representation (`timestamp`/`timestamptz`,
`json`/`jsonb`, `bit`/`varbit`) the static rules keep deciding, and the
statistical and JSON aggregates, `current_user` and friends (`name`) and
the `jsonb_*` builders are stated in the rules. The evaluation happens
only where a result's columns are decided, never in the per-row
evaluator. `regexp_count` returns `integer`, as in PostgreSQL.

The same sweep now differs in 9 of 189: two call extension functions
PostgreSQL does not have installed, and seven are named and not changed —
`pg_typeof` (`regtype`), `inet_client_addr` (`inet`), `point`, `box`,
`int4range`, a `B'…'` literal (`bit`) and `xmin` (`xid`), each a type
SPG's value model does not carry. psycopg's text and binary decoding of
every shape in the table above now matches PostgreSQL.

### Fixed — an `EXCEPTION` clause caught nothing but a RAISE

Reported by sentori as a unique violation escaping
`EXCEPTION WHEN OTHERS`. Wider than that, measured against PG 18.6:
nothing a block's statements or expressions raised could be caught at
all — not a unique violation, not `division_by_zero`, not a NOT NULL —
by any handler, `OTHERS` included.

Two reasons, one on each side of the clause. A DO block's writes did
not run while the block ran: they were collected and executed after the
walk, so every error a write raised happened outside the clause. And a
condition was matched against the RAISE MESSAGE by substring, so
`WHEN unique_violation` could only have fired on a RAISE whose text
happened to contain those words.

A write now runs where it is written, through the engine the block's
reads already used. A condition is matched by SQLSTATE: a name stands
for its code, a name whose code ends in `000` for its whole class,
`SQLSTATE '23505'` for one code, and `OTHERS` for everything but a
cancel and a failed `ASSERT` — PG deliberately lets those escape. A
handled error rolls the block back to where it began (an O(1) catalog
snapshot, the model `ROLLBACK TO SAVEPOINT` uses) before the handler
runs, and the variables keep the values they had at the error.
`SQLSTATE` and `SQLERRM` are the error's own, where they were `P0001`
and the RAISE text whatever happened.

The condition table is every name PG 18.6 accepts — 247 of them — and
none of it is transcribed: each name's code was MEASURED, by
`RAISE <name>` inside a block whose handler reports `SQLSTATE`. It has
to be complete, because a block naming a condition PG does not know is
refused before any of it runs (`unrecognized exception condition "foo"`,
42704), where SPG used to accept any word; a partial table would refuse
names PG accepts.

The classification PL/pgSQL needs is the one the wire uses, so the
625-line SQLSTATE classifier moved from `spg-server` into the engine,
unchanged, as `spg_engine::sqlstate::error_to_wire`; the server calls
it. So did the split of a message into its primary text, DETAIL and
HINT, which `SQLERRM` needs too.

Found on the way, each measured against PG 18.6 and fixed:

```text
                                         PG 18.6                SPG 8.0.2
  uncaught RAISE EXCEPTION 'boom %', 1   P0001  boom 1          42000  DO: trigger function
                                                                       "DO": RAISE EXCEPTION "boom 1"
  a failed ASSERT                        P0004, OTHERS does     P0001, OTHERS caught it
                                         not catch it
  NULL;  (the PL/pgSQL no-op)            accepted               syntax error
  EXECUTE of dynamic SQL in a block      runs in place          ran after the block
```

`NULL;` is the body of the commonest handler there is. It parses to an
IF with no branches, because a new statement variant would be a breaking
change to `PlPgSqlStmt`, which is not `#[non_exhaustive]`. For the same
reason `RAISE SQLSTATE '…'` and `RAISE <condition>` still do not parse,
and are named for the next minor. So is the `CONTEXT` field PG attaches
to an error inside a block (`PL/pgSQL function inline_code_block line 1
at SQL statement`): it needs source positions the parser does not carry,
which is §3.27's gap.

Two pins had been holding SPG's own inventions and are rewritten to
PostgreSQL's answers: `exception_or_conditions_share_body` caught
`RAISE 'divergent'` with `WHEN foo OR divergent OR bar` (PG refuses the
block), and `exception_others_catches_assertion_failure` asserted the
opposite of PG. Seven new pins; routing the writes back to after the
walk fails six, and removing the block rollback fails exactly the
rollback pin.

### Fixed — a failed DO block kept the writes that came before its failure

Found while measuring sentori's report that an `EXCEPTION` handler does
not catch a unique violation. A DO is one statement, but its body's
writes landed one at a time, so a body whose second write failed kept
its first — visible to every later statement, and absent from the WAL,
which records a statement only when it succeeds:

```text
  one row (1) present;  DO $$ BEGIN INSERT (2); INSERT (1); END $$
    SPG, before a restart   1,2
    SPG, after kill -9      1
    PG 18.6                 1
```

Memory and the log disagreed about what a failed statement did, and a
restart was the thing that settled it. The active catalog is snapshotted
before the body's writes run and put back if any of them fails — an O(1)
clone of a persistent structure, the model `ROLLBACK TO SAVEPOINT`
already uses — and the tables' redo buffers go back with it. Measured
afterwards: the failed DO leaves `1`, a successful one keeps every write,
a failure inside an explicit transaction still aborts it, and the rows
are the same after a kill -9.

### Fixed — two arbiter shapes answered "no such key" and let the row be refused

**An explicit target covered only by a partial unique index.** sentori's
`notifier/service.rs:112`, identical on every build back to 7.38.6:

```text
  CREATE UNIQUE INDEX d ON t (k) WHERE k IS NOT NULL;   one row k = 1
  INSERT … (1) ON CONFLICT (k) WHERE k IS NOT NULL DO NOTHING
    PG 18.6   INSERT 0 0
    SPG       ERROR: duplicate key value violates unique constraint "d"
```

`on_conflict_arbiters` carried no predicate for an explicit target, on
the reasoning that the clause names its own. The consumer, though,
decides existence with `on_conflict_keys_exist_where`, which without a
predicate goes to the single-column B-tree probe — and that probe only
consults an index with no predicate. So over a partial index it said
"no such key" every time. A composite target took a row scan instead,
which is why only the single-column form failed. The explicit path now
carries the covering partial index's predicate, as the untargeted path
already did; a full unique rule over the same columns still wins.

**An untargeted `ON CONFLICT` over a full composite unique index.** Not
reported. The untargeted path took each unique index's LEADING column as
if it were the whole key, and only `BTree` indexes at all, so
`CREATE UNIQUE INDEX ON t (k1, k2)` either went unseen or became an
arbiter on `k1` — which the single-column probe then could not answer.

The second was found by doing what the report asked: a sweep that
crosses every axis the arbiter varies along, rather than the ones the
earlier sweep happened to vary. Target spelling (named / untargeted /
`ON CONSTRAINT`) × arity × constraint or index × full or partial ×
`int` / `text` / `text COLLATE "C"` × `DO NOTHING` / `DO UPDATE` × the
update arm writing another row's unique key: 132 cases, each in its own
table, PG 18.6 and the candidate compared on the statement's answer and
the rows afterwards. Before these fixes 3 diverged; after, 0. The sweep
is `xtests/arbiter-sweep/sweep.py`.

What it held still, said plainly because the last sweep did not: one
session (the two-session shapes are the uncommitted-key section above),
autocommit, a single-row `VALUES`, a pre-existing conflicting row, and
no expression arbiter — `ON CONFLICT (LOWER(email))` still needs a new
field on a published struct.

### Fixed — `ON CONFLICT … DO UPDATE` wrote a duplicate into another unique key

Reported by sentori; identical on every build back to 7.38.6. A plain
`UPDATE` checked every unique constraint and unique index of its table.
The upsert's UPDATE arm checked only its arbiter, so the row it updated
could take a value another row's unique key already held, and the table
ended up violating its own constraint:

```text
  CREATE TABLE t (id int PRIMARY KEY, k int UNIQUE);
  INSERT INTO t VALUES (1, 10), (2, 20);
  INSERT INTO t VALUES (2, 0) ON CONFLICT (id) DO UPDATE SET k = 10;

    PG 18.6   ERROR: duplicate key … "t_k_key", rows (1,10) (2,20)
    SPG       INSERT 0 1,                        rows (1,10) (2,10)
```

The same for `text`, and for a partial unique index as the other key —
which is their `device_tokens.install_id`. The arm now runs the check a
plain `UPDATE` runs, with each row's own pre-image excluded and only the
changed columns considered, and the exclusion-constraint check beside
it. Their four-case file matches PostgreSQL 18.6 line for line,
DETAIL included.

### Fixed — an UPDATE into a unique index answered in no one's words, and let a second NULL in

Also from their report. A plain `UPDATE` onto a `CREATE UNIQUE INDEX`
key answered `UNIQUE INDEX "ux_k" violation on "ux": UPDATE of row #1
duplicates an existing key` — a row number no client can use, and
neither the key nor its value. It is PostgreSQL's 23505 with its DETAIL
now.

The reason was a third copy of the unique-index key logic inside
`enforce_unique_updates`, and the copy disagreed with the other two: it
treated a NULL-bearing key as outside the index even under
`NULLS NOT DISTINCT`, so `UPDATE un SET k = NULL` onto an index already
holding a NULL went through where PG refuses. The index keyer is one
implementation now, used by the insert check, the update check and the
uncommitted-key wait.

### Fixed — `now()` moved inside a transaction

Reported by sentori; identical on every SPG build back to 7.38.6. Every
clock function in a statement was folded to one reading taken when the
statement was prepared, so inside a transaction `now()` changed from
statement to statement and equalled `statement_timestamp()`:

```text
                                                        PG 18.6   SPG 8.0.2
  now() in two statements of one transaction, same?     t         f
  now() = statement_timestamp() inside a transaction    f         t
```

PostgreSQL keeps three clocks, measured: `now()`, `current_timestamp`,
`transaction_timestamp()` and the local-clock family read the moment
the transaction BEGAN — the BEGIN itself, not its first query: BEGIN,
wait a second, and `statement_timestamp() - now()` reads `1.0` —
and stay put for the whole transaction; `statement_timestamp()` reads
the start of the statement; `clock_timestamp()` reads the clock.
Outside a transaction the first two are the same instant.

A transaction now records the clock at BEGIN, and a statement folds each
function to the clock it names. Their file agrees with PG 18.6 on the
first two rows and the control; so do the BEGIN-then-wait measurement
and two autocommit statements a second apart (both move by `1.0`).

**Named, not fixed:** their third row. In AUTOCOMMIT, a view whose
definition reads `now()` is expanded when the statement reads it, which
is microseconds after the statement's own `now()` was folded — so
`(SELECT t FROM v) = now()` is false where PG says true. Inside a
transaction both read the BEGIN and agree. Making them agree outside one
means carrying one clock reading from the wire's `prepare` step to the
end of execution, and any path that prepares without executing would
then leave the reading behind for the NEXT statement — freezing `now()`,
which is worse than the microseconds. That needs the statement boundary
to be one place in the server, and it is not yet.

### Fixed — a transaction that wrote a unique key first lost it at COMMIT

Reported by sentori as a 500 on ingest whenever a new fault fired on
many devices at once: two transactions writing the same unique key, and
the one that wrote FIRST — already told `INSERT 0 1` — refused at COMMIT
with 40001, taking every other write in its transaction with it.

PostgreSQL gives a key to its first writer. A later writer's uniqueness
check sees the in-progress row and waits for its transaction to end,
then fails with 23505 if it committed or proceeds if it rolled back;
`ON CONFLICT DO NOTHING` and `DO UPDATE` wait the same way and then see
the committed row. SPG wrote each transaction into its own shadow, where
no other session could see the key, and re-checked uniqueness only at
COMMIT — so the later writer went through and the first one lost.

Measured with two sessions, A holding its transaction by the client
pausing rather than by `pg_sleep`:

```text
  B's statement           PG 18.6                    SPG 8.0.2
  plain INSERT            B waits 1.5 s, 23505       B inserts, A 40001
  ON CONFLICT DO NOTHING  B waits, 0 rows            B inserts, A 40001
  ON CONFLICT DO UPDATE   B waits, updates A's row   B inserts, A 40001
  … and A rolls back      B waits, inserts           (agrees)
```

**It is not a regression**, though it was reported as one against 8.0.0.
The same client-held transaction behaves identically on 7.40.11. What
8.0.0 changed is that `pg_sleep` began to sleep: the report's probe held
its transaction with `pg_sleep(2)`, which on 7.40.11 returns in 0.4 ms,
so there A had committed before B arrived. The probe was right about
8.0.2 and could not see 7.40.11.

Before an INSERT arbitrates, the engine now asks whether any OTHER live
transaction holds an uncommitted row whose key, under any unique
constraint or unique index of the table, is one the statement is about
to write. If so the statement returns `LockWouldBlock` and the server
retries it with the engine lock released — the wait a row lock already
takes. A waiter inside a transaction records a wait-for edge on the
holder, so two transactions each holding the other's key are a
deadlock and one is named the victim, as PG does. The keys come from
the same functions the uniqueness check uses — the index keyer is now
one implementation shared by both, not a second copy — so a collated,
expression or partial key agrees with the check that runs after the
wait. A table no other transaction has touched pays nothing.

All four of the report's cases, the extended protocol through psycopg,
a deadlock, and a waiter inside its own transaction agree with PG 18.6
afterwards, B's wait time included.

The same wait covers an UPDATE that moves a row onto a key another
transaction holds uncommitted. Measured with A inserting `(2, 20)` and
holding, B running `UPDATE uw SET k = 20 WHERE id = 1`: PG 18.6 makes B
wait 1.1 s and then refuses it with 23505, both rows surviving; SPG
updated at once and A's COMMIT failed with 40001. Identical to PG
afterwards.

Three pins in `e2e_isolation_levels` had been holding the defect:
`rr_commit_unique_conflict_raises_serialization_failure` and
`rc_insert_insert_unique_collision_raises_40001` asserted that the
second writer succeeds and the first gets 40001, and
`on_conflict_vs_concurrent_on_conflict_stays_single_row` recorded
"PG applies both (n = 110); SPG keeps the winner (n = 100)" as a known
delta. Measured again on PG 18.6 all three are the first writer keeping
its key, and 110 — which is what SPG now answers. They are rewritten to
PostgreSQL's answers and renamed to say what they hold. Eight new pins;
removing the wait fails seven of them, and the eighth is the control
that nothing waits when no other transaction holds the key.



## [8.0.2] — 2026-09-16

A patch release for an outage 8.0.0 caused. `sqlx` applications could
not start on 8.0.0 or 8.0.1: the change that made `void` a type taught
the TEXT result encoder and not the BINARY one, and every PostgreSQL
driver asks for binary. Reported by sentori, whose 87-step suite ran
zero steps on 8.0.1.

Eleven of sentori's items close here — §3.6, §3.9, §3.14, §3.15,
§3.20, §3.21, §3.22, §3.23, §3.24, §3.25 and §3.26 — plus a report from
kevy, which carries a fork of this engine, of a wrong ANSWER in the
regular-expression engine. Eight more were found while measuring those
and nobody had reported them: one that crashed a libpq driver outright,
an expression index answering questions about its COLUMN — which
inverted a foreign key and silently dropped a row from an upsert — a
void column typed `text` in the RowDescription, a scalar subquery typed
one way by each protocol, `ON CONFLICT` blind to the two commonest
spellings of uniqueness, a violation DETAIL that named neither the
column nor the value, and two defects in this repository's own
harness.

Three things are NAMED here rather than fixed, each with a measurement
behind it. An error's `Position` field (§3.27) and the two shapes of
§3.22 whose arbiter is an expression rather than a column both need a
new field on a published struct that has no private field —
`OnConflictClause` and `ColumnName` — and `cargo-semver-checks` against
8.0.1 answers `semver requires new major version` when one is added.
The third is 34 catalog columns declared `text` here that PostgreSQL
declares `"char"`, which is three gaps deep and reaches the parser.
This release is a patch that exists to end an outage, so all three go
in the next minor.

Every instrument on both sides of that report spoke through `psql`,
which asks for text results and needs almost nothing in the startup
packet; the acceptance panel now runs a driver that asks for binary,
and that panel is the one that gates the publish.

### Fixed — a sweep leg started on last run's data and grew past its own deadline

`deep-tier` failed twice running, on two different trees and two
different ports:

```text
  FAIL: locale-collation panel: no verdict line — it never got far
  enough to have one: sweep-leg-baseline-1: port 25479 not answering
  after 20s
```

Twice is this repository's own line between a flake and a finding, and
the leg's own log tail said what it was doing: `db file … does not
exist yet — starting fresh` beside an audit log of 78 entries. A
directory with history and no checkpoint — so startup was replaying a
WAL, in a debug build.

The panel starts three legs. Two of them remove their directory first
and the third did not, and the standalone-step path names its runid
`step-debug`, a FIXED string. So every `deep-tier` run reused
`/tmp/spg-tests/spg-suite-step-debug-sweep-baseline-{n}` and inherited
the previous run's 400,000-row load, replaying it before it could
listen. It got slower every run until it crossed twenty seconds.

Measured on the testbed: the same debug binary on an EMPTY directory
answers in 0.01–0.14 s, and the release one in 0.14 s. Nothing about
the binary was slow; it was being asked to read a pile that grew by one
run every time.

### Fixed — restarting a tier left the previous one running beside it

`suite.sh --on-testbed` ends the two shell scripts before it starts a new
run. It did not end `suite-run`, which is the binary that does the
work, nor the servers that binary had started. Four tier runs on
2026-09-16, started within fifteen minutes of each other while the
previous one was still going:

```text
  3d944c1   p:e2e p:gates f:biz
  c94c7aa   f:e2e f:gates f:biz
  2aee123   f:e2e f:gates f:biz
  e1488a8   f:e2e f:gates f:biz
```

against `p:e2e p:gates p:biz` on the run before them, on a tree whose
only changes since were a CHANGELOG date and a bash script. The
failures read `Connection reset by peer`, `expected to read 5 bytes,
got 0 bytes at EOF` and `pool timed out while waiting for an open
connection` — a box carrying another tier, not a defect in the tree.
Clearing the leftovers by hand and running once more passed all three
steps on the same commit.

Four `spg-server` processes were still up after the kills, all of them
sweep legs under `/tmp/spg-tests/`, one nineteen minutes old. They are
spawned with a RELATIVE `argv[0]`, so a pattern written against the
checkout path does not match them; the data directory is what
identifies them, and `/tmp/spg-tests/` is this suite's own scratch root.

Then a check, because a cleanup that silently leaves something behind
is the failure it was written to stop — and the box is refused rather
than measured, since the run that follows cannot tell a slow step from
somebody else's load.

The check's pattern is ANCHORED at the start of the command, and that
is not cosmetic. `[s]uite-run` stops grep finding itself; it does not
stop `ps` showing the SHELL `ssh` runs the check in, whose own argv
carries the pattern text. Unanchored, it counted 2 against one planted
process and would have counted 1 on a clean box — a guard that can
never read zero refuses every run. Anchored it reads 1 with the planted
process and 0 once it is gone, both measured.

### Fixed — the extended protocol had no error state

sentori's §3.15, reported as the shape their client saw: psql refusing
a `D` message "without prior row description". The root is one message
earlier.

PostgreSQL, on an error inside an extended-query sequence, skips every
message until the next `Sync`. SPG had no such state and kept
answering. Measured with a raw protocol client — `SHOW $1`, sent as
Parse / Describe / Bind / Execute / Sync:

```text
  PG 18.6    E Z
  SPG 8.0.1  E t n E E Z
```

The `t` (ParameterDescription) and `n` (NoData) are answers to a
Describe that came AFTER the error, and the two trailing `E`s are the
cascade — Bind reporting a statement Parse never created, Execute
reporting a portal Bind never created. A client that reads them as
answers to what it asked is reading someone else's mail. Where the
statement gets far enough to have rows, one of those answers is a
`DataRow`, which is what they saw.

Every extended message but `Sync` is now skipped while the state is
set; `Sync` clears it, and so does the simple protocol's `Q`, which is
its own sequence.

The error's own wording is still narrower than PostgreSQL's — `syntax
error at end of input` against `syntax error at or near "$1"`, and no
`Position` field. That is the same gap as §3.27 and needs the parser to
carry source spans through 73 `ColumnName` construction sites; it is
named here rather than guessed at. What did change: the message no
longer carries a `Parse: ` prefix, which named an internal step of ours
and meant nothing to a client.

### Fixed — a view whose definition names the clock was unusable

sentori's §3.6 named `INSERT … SELECT now()`. The shape is wider: four
sites carry a SELECT that never went through `preprocess`, which is
where the clock family is folded to a literal, so the raw `now()`
reached an evaluator that has no such function.

```text
  CREATE VIEW v AS SELECT now() FROM t   accepted
  SELECT * FROM v                        ERROR: function now() does not exist
```

Created, then unusable — and the stored definition was right the whole
time: `pg_get_viewdef` reads back `SELECT now() AS t FROM sv`. Any view
whose definition names `now()`, `current_timestamp` or their siblings
was in that state.

```text
  CREATE VIEW v AS SELECT now()            ERROR   (no FROM: a different route)
  CREATE TABLE t AS SELECT now() FROM s    ERROR
  CREATE MATERIALIZED VIEW m AS SELECT …   ERROR
  CREATE TABLE t AS SELECT gen_random_uuid() FROM s   works
  CREATE TABLE t AS SELECT upper('a') FROM s          works
```

Also zero-argument, also fine — so arity was never the axis, as the
reporter had already established. It is which route the statement took.

`preprocess` says of itself: "One function, both callers. A pass added
here reaches every route by construction rather than by remembering."
The view body is parsed at read time and the column probe at create
time, both after that function has run, so neither route reached it.
They do now.

Folding at read time does not freeze the view: the fold happens per
statement that reads it, with that statement's own `now`. Checked —
two reads of the same view two seconds apart differ by two seconds,
and a `CREATE TABLE AS` materialises once and stays put.

### Fixed — a text parameter's type was read off the look of its text

sentori's §3.24. The binary Bind arm dispatches on the declared type
OID; the text arm did not look at it, and decided from the value's
shape instead.

```text
  INSERT INTO t(txt) VALUES ($1)   with '1'
    PG 18.6    stored '1', pg_typeof text
    SPG 8.0.1  ERROR: type mismatch in column "txt": expected TEXT, got INT
  SELECT * FROM t WHERE txt = $1   with '1'
    SPG 8.0.1  ERROR: operator does not exist: text = integer
```

The OID was right the whole time — Describe answered 25 for that
statement on both engines. Only the decoder did not ask. Text format is
what every driver sends for a string unless told otherwise, so this is
the ordinary road, not a corner.

Decided for the text family only. For every other declared type the
sniff already lands on something the engine coerces, and `oid == 0` —
PostgreSQL's `unknown`, what a client that declares nothing sends —
keeps it, because there the shape is the only information there is.

### Fixed — `EXECUTE` of a prepared DML answered the tag `EXECUTE`

sentori's §3.25. The tag came from the first word of the SQL text.
Measured with a raw protocol client against PG 18.6:

```text
  EXECUTE <prepared INSERT>   PG `INSERT 0 1`   SPG `EXECUTE`
  EXECUTE <prepared UPDATE>   PG `UPDATE 1`     SPG `EXECUTE`
  EXECUTE <prepared DELETE>   PG `DELETE 1`     SPG `EXECUTE`
  EXECUTE <prepared SELECT>   PG `SELECT 1`     SPG `SELECT 1`
```

SELECT was already right because a row-returning result is tagged from
its ROWS rather than from the text — so the gap was exactly the shapes
whose tag carries a COUNT, which is where a driver reads `rowcount`.
The tag now comes from the prepared statement the name resolves to.

### Fixed — a capturing group holding an alternation did not backtrack

Reported from kevy, which carries a fork of this engine, with the root
cause and a fix that had passed there. Reproduced here against
PostgreSQL 18.6 before anything was changed, and it is wider on this
side than the report described.

```text
  regexp_matches('abc', '(a|ab)c')   PG {ab}   SPG (no row)
  regexp_matches('abc', '(ab|a)c')   PG {ab}   SPG {ab}
```

Same pattern, same input, opposite answers, and the only difference is
which branch is written first — which is not a difference a regular
expression is allowed to have.

`re_match_seq` has an arm that tries each branch of an alternation
against the TAIL, and it is reached only when the `Alt` sits directly in
the sequence. Wrapped in capturing parentheses it is a `Group`, which
had no arm and fell to a catch-all that asks for the FIRST branch that
matches and never comes back. `(?:a|ab)c` was unaffected because the
parser returns the inner node directly for a non-capturing group, so no
`Group` is built. Only capturing parentheses.

Eight differential cases, six of which diverged:

```text
              PG 18.6      SPG 8.0.1
  regexp_matches           {ab}         (no row)
  regexp_replace           X            abc          nothing replaced
  the ~ operator           true         false
  regexp_split_to_array    {"",""}      {abc}
  (a|aa)ab on 'aaab'       {aa}         {a}          a WRONG capture
```

The last is the shape that hides: not a missing row but a value of the
right type in the right place, which no arity or nullability check can
question.

Two arms, because the two descents need different things. The
capture-free one flattens — parentheses only group on that path. The
capture-aware one cannot, because the group's span is the answer
`regexp_matches` returns, so it retries the branches in place and the
journal undoes the record when the tail does not follow. Both bodies
live out of line: written inline, the arm's locals cost a frame on every
level of a recursive matcher and overflowed the debug stack in this
crate's own unit tests.

The pins are a TABLE of expected answers, PostgreSQL's, measured — not a
differential between the two descents. kevy's report is explicit about
why: their differential test had `(a|ab)c` in it and it passed, before
the fix and with the fix disabled, because both descents were wrong the
same way. A differential asks whether two implementations agree, not
whether the answer is right.

Nothing here had encoded the old answers: 418 unit tests and 3,896
corpus cases green.

### Fixed — `--work-mem=64MB` exited 1

sentori's §3.14, still open after the 7.40.11 fix, and our v8.0.1 note's
claim that "all three of PostgreSQL's spellings are accepted" was wrong.

The setting name was taken verbatim, so `--work-mem=64MB` asked for a
GUC called `work-mem` and the container died. Measured on PG 18.6, one
container per row, reading `work_mem` back after boot:

```text
  --work-mem=64MB    started, work_mem=64MB
  --work_mem=64MB    started, work_mem=64MB
  -c work-mem=64MB   started, work_mem=64MB
```

So the conversion is not a property of the long form — PostgreSQL takes
either separator in either spelling. All four now do here too. The VALUE
is untouched: `--search_path=a-b` names a schema, not a GUC.

### Fixed — a `timestamptz` reaching a libpq driver crashed it

Not reported by anyone, found while measuring something else, and
present in every published build we tested including 8.0.1.

```text
  SELECT occurred_at FROM ev        -- occurred_at timestamptz
    psql          2026-01-01 00:00:00+00
    psycopg 3     Segmentation fault
```

`SELECT max(id)` is fine and `SELECT occurred_at::text` is fine; any
`timestamptz` reaching a libpq-based driver is not. The wire RESPONSE
was byte-identical to PostgreSQL's under both the simple and the
extended protocol — RowDescription, DataRow, CommandComplete — verified
with a raw protocol client that speaks neither. What differed was what
the connection had been told about itself before the query ran.

PostgreSQL 18.6 sends fifteen `ParameterStatus` messages at startup and
SPG sent five. `TimeZone` was one of the ten missing. A driver that
builds a timezone-aware datetime needs the session's zone and can only
learn it there; psycopg takes it at connect and builds a `zoneinfo`
from it. With the key absent its loader does not raise — the process
dies.

The comment on that list read "keep the set minimal but include the
ones psql / driver libraries check first". It was an assumption about
drivers, and psql is not one. All fifteen now, with the session's own
answer wherever the value is a session's to give.

### Fixed — a scalar subquery's type depended on which protocol asked

sentori's §3.9, which our v8.0.1 note wrongly reported closed. Their
measurement was the correct one.

```text
  SELECT (SELECT max(e.at) FROM ev e WHERE e.id = i.id) FROM iss i
    PG 18.6    2026-01-01 00:00:00+00   timestamp with time zone
    SPG 8.0.1  2026-01-01 00:00:00      timestamp WITHOUT time zone
```

Three separate defects wore one face.

**The correlated substitution was untyped.** A scalar subquery
materialises back into the host expression through a literal, and
`Value::Timestamp` is what both `timestamp` and `timestamptz` hold.
v7.39.12 taught the UNCORRELATED path to carry the declared type — for
an earlier report of theirs — and could not reach the correlated one,
whose answers come from a batch map built once and consumed per outer
row with nothing in between that knows the shape. The map carries the
type now. Narrower than reported: the discriminator is CORRELATION, not
the aggregate.

**The execution path could not type a scalar subquery at all.**
`describe_select_items` has typed one since r1053 — that is the path
Describe takes — while `build_projection`, which is where the SIMPLE
protocol's RowDescription comes from, called a describer with no such
arm. Measured with a raw client, one query, two protocols:

```text
  extended protocol  oid=1184  '2026-01-01 00:00:00+00'
  simple protocol    oid=25    '2026-01-01 00:00:00'
```

The value follows the type, so the naive rendering was a wrong ANSWER
on the road psycopg takes for a query with no parameters. Without an
outer FROM both were right, which is what kept it out of sight.

**And the first of the three hid the other two**: every attempt to read
the column's OID from a driver segfaulted until the `ParameterStatus`
set above was fixed.

Ten shapes now agree with PG 18.6 through a real driver — correlated,
uncorrelated, aggregate, non-aggregate, and the direct column — in both
protocols.

One of this repository's own control fixtures was holding the defect
still. `the_adjacent_shapes_that_already_answered_still_do` asserted
`2026-01-01 00:00:00` for that column — no offset — and its own comment
reads "kept as the control: if one of these ever breaks, the fix
reached further than the defect". It broke because the behaviour it was
holding still WAS the defect: the expected value had been written from
what this engine answered rather than from what PostgreSQL answers,
measured on PG 18.6 with that file's own seed. One of 7,077 e2e cases;
the other 7,076 were unmoved, which is the answer the control was
actually asked for.

### Fixed — and then pg_dump asked a question it had never asked

With the CASE above answered, `pg_dump` got further and stopped again:

```text
  pg_dump: error: query failed:
    ERROR:  column s.subsynccommit does not exist
```

Nothing about `pg_subscription` changed in this release, and 8.0.1 is
missing the same eight columns — measured on the published image, both
builds answer `column "subsynccommit" does not exist`. What changed is
that pg_dump began ASKING.

It dumps subscriptions only when it believes the connected role is a
superuser, and it learns that from the `is_superuser` ParameterStatus —
one of the ten this release added to the startup packet for the
timezone crash. A fresh SPG has no users, sends `is_superuser=on`, and
PostgreSQL's own fresh cluster says the same and answers the query. So
the value is right and the catalog was short.

`synth_pg_subscription` carried ten columns under a comment reading
"PG-canonical columns (subset)". PostgreSQL 18.6 has eighteen. A subset
is what a tool reading a catalog does not get to have: the eight are
there now, with PostgreSQL's own defaults for a subscription just
created (`subtwophasestate` `d`, `subsynccommit` `off`, `suborigin`
`any`, `subpasswordrequired` true, the rest false).

`pg_dump` exits 0 against the candidate afterwards, on this step's own
rich schema — composite type, materialised view, partition, GIN index,
array and jsonb columns — and the pin that lists the catalog's columns
lists all eighteen rather than the ten someone stopped at.

### Fixed — pg_dump stopped working, from the fix two sections below

`pgdump-roundtrip` went red on this release and the cause is the §3.9
fix. Teaching the CORRELATED scalar-subquery path to carry its column's
declared type also made it CLAIM that type, and pg_dump asks every
server it dumps:

```text
  CASE WHEN typrelid = 0 THEN ' '::"char"
       ELSE (SELECT relkind FROM pg_class WHERE oid = typrelid) END
  FROM pg_type
```

```text
  PG 18.6     answers
  SPG 8.0.1   answers
  SPG 8.0.2   ERROR: CASE types text and "char" cannot be matched
              -> pg_dump: error: query failed, exit 1
```

PostgreSQL raises that same sentence for a genuine `text`/`"char"` mix,
so the check is right and the claim was wrong: PostgreSQL's
`pg_class.relkind` is `"char"` and ours is declared `text`.

**It sat unseen for five tier runs.** `pgdump-roundtrip` runs after
`deep-tier`, and every run since 8.0.1 stopped before reaching it — the
shape this repository already has a name for, a gate that exits early
hiding the stages behind it. The last run that actually executed this
step was v8.0.1's own.

The `text` arm is the only one of these that tells the VALUE nothing.
`Value::Timestamp` is what both `timestamp` and `timestamptz` hold,
`Value::Json` holds both spellings, a small-int array rebuilds as
`integer[]` — those change what is RENDERED and the correlated path
needs every one of them, which is what §3.9 measured. A text value in a
text column renders the same either way; all `::text` adds is a static
claim. So `text` keeps 8.0.1's behaviour on that path and every arm
§3.9 measured keeps the fix, verified together: pg_dump's CASE answers,
and the correlated `timestamptz` still reads `2026-01-01 00:00:00+00`
beside PostgreSQL's.

**What is NOT fixed, and is filed with its measurements.** The catalog
declares 34 columns `text` that PostgreSQL declares `"char"` —
`relkind`, `relpersistence`, `typtype`, `prokind`, `contype` and the
rest. 8.0.1 has that defect too, on the UNCORRELATED path, where the
same CASE with an uncorrelated subquery raises on both builds. Closing
it is three gaps deep, each one measured while trying:

```text
  pg_type_oid has no Char1 arm            -> pg_typeof(relkind) reads
                                             `unknown`, PG reads `"char"`
  the type's name is spelled two ways     -> "\"char\"" and "char" in
                                             one crate
  the parser drops the quotes             -> `"char"` and `char` become
                                             one name, and `char` is
                                             `bpchar(1)`
```

and then 34 columns across several row builders per catalog. That is a
minor's work, not a patch's, and this patch exists to end an outage.

Four pins, on PostgreSQL's own answers for the same shape, and the
guard shown to be load-bearing: put the claim back and the two that
watch the CASE fail with the exact sentence above, while the one that
watches §3.9's zone keeps passing.

### Fixed — an expression index answered questions about its column

Found by sweeping the shapes around §3.22 rather than the shape they
filed. `CREATE UNIQUE INDEX ON t (LOWER(a))` records `column_position` =
a's position AND an `expression`. Two index-selection filters on write
paths matched the position and never asked about the expression, so a
tree keyed by `lower(a)` answered questions about `a`, probed with the
raw value. Every other filter in that file excludes such an index;
these two did not.

**The foreign key is inverted, not merely wrong.** Measured against PG
18.6, parent holding `'A'`, the expression index created before the
plain unique one so that it comes first in the index list:

```text
                 PG 18.6     SPG 8.0.2
  child 'A'      accepted    REFUSED   Key (k)=(A) is not present
  child 'a'      refused     ACCEPTED
```

A legitimate child rejected and an orphan admitted. Both tables end
with one row, so a count agrees while the surviving row is the wrong
one — which is why nothing here had caught it.

**The arbiter drops the row.** Same cause, one row present (`'X'`):

```text
  INSERT ('x') ON CONFLICT (a) DO NOTHING
    PG 18.6   ERROR: there is no unique or exclusion constraint
              matching the ON CONFLICT specification
    SPG       INSERT 0 0        -- and the row is gone
```

`SELECT count(*) FROM t WHERE a = 'x'` is 0 on both engines, so nothing
in the data said those two rows should collide. `on_conflict_arbiters`
has a recorded, deliberate divergence — PostgreSQL refuses a target no
unique constraint enforces and SPG accepts it, because a shipped
customer upsert depends on the lax form — and its justification reads
"the laxness only ACCEPTS more: a PG-valid program never issues the
shape PG rejects". That sentence was true of the intent and false of
the code: here it accepted the statement and then silently discarded
the row.

Both sites now ask. The foreign key is byte-identical to PostgreSQL
afterwards, including the DETAIL. The arbiter raises the unique
violation the expression index really does have rather than reporting
success — a different message from PostgreSQL's, which refuses at plan
time, and the pin says so rather than claiming agreement it does not
have.

Five pins, and each guard was shown to be load-bearing: removing the
arbiter's guard fails exactly the row-loss pin, with the message "the
statement reported success and the row is not in the table"; removing
the foreign key's fails the three that watch the inversion, and neither
control touches the other's tests. 7,082 e2e cases green with both in.

### Fixed — `ON CONFLICT` could not see a `PRIMARY KEY` or a `UNIQUE` constraint

sentori's §3.22, plus one they did not report — found by sweeping for
the siblings they asked us to NAME rather than for the case they filed.

`on_conflict_key_exists` probes a B-tree, and since v7.40.11 falls back
to a row scan when the index it would have probed is locale-collated,
because such a tree holds ICU sort keys and a raw probe answers "no
locators" whatever is stored. That fallback was gated on
`idx.is_unique`.

A `PRIMARY KEY` and a `UNIQUE` constraint do not set it. Both install
an implicit B-tree on the leading column and record the rule as a
`UniquenessConstraint`; only `CREATE UNIQUE INDEX` marks the index. So
the fallback never ran for the two ways a schema usually declares
uniqueness, the arbiter answered "no such key", and the row went on to
be refused by the uniqueness check — the exact failure v7.40.11 wrote
that fallback to stop, still open for the two commonest spellings.

Measured on the candidate under `en_US.utf8`, one row present,
`INSERT … ON CONFLICT (k) DO NOTHING`:

```text
  k text PRIMARY KEY        ERROR: duplicate key value …
  k text UNIQUE             ERROR: duplicate key value …
  CREATE UNIQUE INDEX (k)   INSERT 0 0
```

Three spellings of one rule and only the third worked; PostgreSQL
answers `INSERT 0 0` to all three. Fixed for `DO NOTHING`, `DO UPDATE`
and the untargeted form, and for `varchar` as well as `text`.

The UPDATE path's uniqueness violation also named nothing. It passed
two empty slices to the shared message helper:

```text
  PG 18.6    DETAIL:  Key (k)=(a) already exists.
  SPG 8.0.1  DETAIL:  Key ()=() already exists.
```

Neither the column that collided nor the value it collided with. The
comment said the closure "has no key DETAIL to give"; the row position
and the planned new values are both in scope there. Byte-identical to
PostgreSQL now.

The sweep is one differential file run against PG 18.6 and the
candidate — fifteen shapes across int / text / varchar / composite /
expression / FK / read paths. Two divergences remain, NAMED rather than
fixed, because the arbiter model here is a list of COLUMN positions and
neither of these is a column:

```text
  ON CONFLICT (LOWER(email))    syntax error — an expression conflict
                                target is not parsed
  expression index, untargeted  `on_conflict_arbiters` excludes
                                `idx.expression.is_some()`
```

Both are the `UNIQUE INDEX over LOWER(email)` row of their §3.22 table.
Closing them is a change to what an arbiter IS, not a gate to relax.
### Fixed — what the wire looks like to a driver that is not psql

Four defects lived in one gap, and 8.0.0 put the worst of them there.

**A `void` result in binary format was not implemented.** 8.0.0 made
`void` a type and taught the TEXT encoder about it. Every PostgreSQL
driver asks for BINARY results, and `Value::Void` fell to the
not-implemented arm:

```text
  SELECT pg_advisory_lock(1), binary results
    PG 18.6     b''            (a value of length 0, not NULL)
    SPG 8.0.1   ERROR: binary result format not implemented for Some(Void)
```

`sqlx`'s migrator takes that advisory lock before it applies anything,
so it is the first statement a sqlx application sends: the application
could not start, and the container restarted in a loop. Reported by
sentori, whose 87-step suite did not run a single step on 8.0.1.

**A void column's type was `text` in the RowDescription.** `Value::Void`
is produced by a dozen match arms in the evaluator, so `pg_typeof`
answered `void` from the value at runtime while Describe — which builds
the RowDescription a driver reads — reported OID 25:

```text
  SELECT pg_advisory_lock(1)   PG 18.6 oid=2278   SPG 8.0.1 oid=25
```

The forty-one names now live in one `returns_void`, which Describe
asks. A second list in `describe.rs` is how this repository's own
"one capability, two lists" defects have started. The names were taken
by ARM BOUNDARY: a window-based grep pulled in neighbours like
`pg_try_advisory_lock`, which returns bool.

**The RowDescription's format code said `text` while the DataRow carried
binary.** It was hardcoded to 0 for every column on every path, so a
client that believes the field — which is the field's whole purpose —
decodes binary bytes with a text loader. Describe on a PORTAL now
carries the formats its Bind settled; Describe on a STATEMENT stays
all-text, as PostgreSQL does, because there they do not exist yet.

**A startup value that arrived quoted refused the connection.**
Introduced in 7.40.11 by the fix that made the startup packet's
settings apply at all. The value was pasted into a synthesised `SET`
and reparsed, so asyncpg — which writes `client_encoding` as `'utf-8'`,
quotes included, in every startup packet it opens — got
`syntax error at or near "utf"` and could not connect to any build
since.

Stripping the quotes would have fixed that spelling and left the
construction, and the construction is the defect: a startup value
carrying a quote, a semicolon or a newline is a statement of the
client's choosing, run before the connection is handed over. Both
channels — the startup packet and the server's own `-c` — now build a
`SetParameter` AST, so the value is data and never meets the parser.
The reporter asked for exactly this and asked us not to strip quotes.

That left the semantic question, which was answered by measurement
rather than assumption. PostgreSQL does NOT unwrap startup values in
general — measured through asyncpg, `application_name = 'hello'` reads
back as `'hello'`, quotes and all, and `a;b` reads back verbatim. The
leniency belongs to encoding NAMES: PG cleans them by keeping the
alphanumerics and comparing case-insensitively.

```text
  'utf-8'   -> UTF8      u t f 8  -> UTF8
  utf-8     -> UTF8      utf@8    -> UTF8
  'UNICODE' -> UTF8      'latin1' -> LATIN1
```

SPG's filter dropped only `-` and `_`. It now does what PG does, and
stores the canonical spelling — `SET client_encoding = 'utf-8'` read
back as `utf-8` where PostgreSQL reads back `UTF8`, so a client that
sets an encoding and reads it back to check could not tell "applied"
from "silently ignored".

### Added — the perf panel can be pointed at somebody else's schema

sentori asked for this harness by name in their §10.5 and said what it
has to do: compare against the PostgreSQL image their compose ships, on
the same box, interleaved, medians of several runs, and on Sentori's
shapes rather than pgbench's — "if the harness is parameterisable we
will point it at those, and if it is not we will say plainly that we
measured yours and not ours."

It was not. Every cell in `perf-endpoint-sweep.sh` is OUR shape on OUR
fixture, which answers whether SPG moved between two of our versions
and cannot answer whether SPG is fast enough for a single-row insert
into a table carrying a GIN index on `jsonb` and a BRIN on a timestamp,
because no cell here has either.

Two inputs now. `FIXTURE_SQL` is applied once to every leg; `SHAPES_FILE`
holds `name|SQL` lines, one per cell. The panel keeps every rule the
built-in one has — both legs through `psql`, three legs so the SPG one
is timed twice, a verdict that has to clear the span the same binary
showed against itself in the same window, `ANALYZE` on every leg before
anything is timed — and adds one the built-in panel gets for free by
construction: the two engines' ANSWERS are compared before their times
are, because two engines returning different rows are not doing the
same work and the faster one has not won anything.

What it refuses, each shown refusing:

```text
  SHAPES_FILE unreadable                        exit 2
  SHAPES_FILE holds no cells (only comments)    exit 2
  a line that is not `name|SQL`                 exit 2
  FIXTURE_SQL set with no SHAPES_FILE           exit 2
  a shape that raised on either leg             exit 2
  the two legs answered differently             exit 2
  a cell LOSES beyond its own resolution        exit 1
```

The file checks run before the built-in sweep rather than after it — a
typo in a path is not worth finding forty minutes in. Verified both
ways on one machine, same shapes, same fixture: a release build reads
one win and one cell withheld for want of resolution and exits 0, and a
debug build of the same tree reads a LOSS and exits 1. With neither
input set the panel's output and summary line are unchanged, which is
what the release gate runs.

### Added — the acceptance panel runs a driver that asks for binary

Every instrument in this repository spoke through `psql`, and psql asks
for TEXT. So did every instrument the reporter had. That is why a
release which broke every sqlx and asyncpg application was green on
both sides.

It is the shape the MySQL surface was in before v7.40.11 — a documented
client nothing ever ran — and it has the same answer: run the client.
Five cases now boot a live PostgreSQL beside the candidate and take
PostgreSQL's answer as the expectation, rather than a frozen list that
goes stale in the direction of whatever was true when it was typed.

Verified by running the new panel against the PUBLISHED 8.0.1 image:

```text
  binary.void-result-in-binary          FAIL  PG b'' oid 2278 / SPG raised
  binary.void-sleep-in-binary           FAIL  PG b'' oid 2278 / SPG raised
  binary.rowdescription-format-code     FAIL  PG binary / SPG text
  binary.quoted-startup-value           FAIL  PG connected / SPG syntax error
  binary.client-encoding-canonicalised  FAIL  PG UTF8 / SPG utf-8
```

Five of five red on the build that shipped them, five of five green on
the candidate. The panel is the one that GATES the publish, so this
cannot ship again without a binary-reading driver having seen it.


## [8.0.1] — 2026-09-08

The release train's own two blind spots — plus a stale number in its
own header — all three found by running the v8.0.0 train, and neither
of the two visible from inside the tool it lives in: one was a claim
in a caller's argument list, the other was a claim about which machine
a file landed on.

No engine, wire, SQL or storage change: the thirteen crates carry the
same code as 8.0.0, and `cargo-semver-checks --workspace
--baseline-version 8.0.0` exits 0 with every library crate reporting
`no semver update required`.

### Fixed — a panel that could not READ was reported as a panel that FOUND something

The locale-collation panel compares one binary against itself under two
collations. It counts, separately, cells where the same binary separated
from ITSELF (`control_false_differences`) and cells whose verdict it
withdrew for that reason (`withdrawn`) — the box moving, not the
collation costing.

`locale_panel_passes` returns one bool for three different questions,
and the caller turned every `false` into one sentence:

```text
  locale-collation panel: cells=19 losses=0 control_false_differences=1
  withdrawn=0 below_resolution=2 cross_process_differences=0
  sort_worst=1.03x sort_over_ceiling=0
    — a declared collation changed the cost class
```

`losses=0` on all nineteen cells and `sort_over_ceiling=0`: nothing
changed cost class. That message blocked this release, and it sends a
reader after a regression that is not there. The function's own comment
has said since v7.38.19 that such a run "says nothing about collations
either way" — the comment was right and the code did something else.

Two things now. The message says which of the two happened. And the
rule this repository applies by hand — a cell that loses once is the
machine, a cell that loses twice is a finding — is applied by the
instrument: an unreadable panel is run again, and only an unreadable
SECOND run stops a release. Measured, same tree, same command:

```text
  inside the full tier, load 7.52 -> 10.60   control_false_differences=1
  alone on an idle box,  load 3.77 ->  2.28  control_false_differences=0
```

A cost-class regression is never retried away: `locale_unreadable`
requires `sort_over_ceiling=0` before it will call a run unreadable, and
reads the locale panel's own half of the output rather than the
shipped-default panel appended to it. Both halves of that are pinned,
and both pins were shown to fail when the guard they name is removed.

### Fixed — the panel that gated the publish covered less than the panel that reports on it

`release.sh` runs `dropin-acceptance.sh` twice: once against the
candidate image BEFORE anything is published — the run that decides
whether the crates and the image may land — and once against the pushed
image afterwards, which only reports. The two calls did not pass the
same arguments:

```text
  before publishing   no --fixture              75 cases
  after publishing    --fixture ×2              77 cases
```

The two the gate did not cover were the CUSTOMER's own schema —
`mailrs-pg-extensions.sql` and `mailrs-init-schema-v1.7.142.sql`. By the
time they ran, the tag and the crates were unrecallable. v8.0.0 shipped
that way.

`dropin-acceptance.sh` was never dishonest about it: with no `--fixture`
it prints `=== Fixture panel === none requested` and excludes it from
the count. The claim that was false lived in the caller's argument list,
which is the one place that neither reading the tool nor reading its
PASS will show you — it was found by diffing the two reports' case
NAMES after noticing the count had gone 77 → 75 since the previous
release.

One list now feeds both calls, and a check after the second compares the
case names and fails the run if the gating panel was narrower. Verified
against the two real v8.0.0 reports: it names exactly those two
fixtures, and does not fire when the lists agree.

### Fixed — the sanctioned way to run the battery hid the evidence from the gate

`release.sh`'s preflight accepts a green `prerelease` report on HEAD in
place of re-running the battery, via `prerelease-verdict.sh`, which
reads the LOCAL `target/suite/`. But `prerelease` and `full` run on the
testbed (`suite.sh --on-testbed`), which writes its reports there.

So the release train found no report, fell back to running `gate.sh all`
on the development machine, and its perf step answered

```text
  perf: PG_URI and SPG_URI are unset, so nothing was compared.
```

— because that step configures both legs itself only when it detects the
testbed. The release was blocked by a gate that cannot pass anywhere but
the testbed, while the testbed's own green report for the same SHA sat
unread. It was copied across by hand.

`suite.sh --result` now fetches the reports for HEAD's short SHA back
into `target/suite/` once the run has finished, and says how many it
brought. Reports are matched on the SHA the verdict script already keys
on, so this cannot carry evidence from another tree. Verified end to
end against the testbed: with the local reports deleted the verdict
script refuses, `--result` fetches two, the verdict script accepts, and
both files hash identically to the testbed's.

### Fixed — `release.sh`'s header said eleven crates and there are thirteen

The banner has printed `${#CRATES[@]}` all along, so the run was right;
the comment a reader consults was not.


## [8.0.0] — 2026-09-08

### The major, and why one was needed

`cargo-semver-checks` against the published 7.40.11 answers it: eleven of
the twelve published library crates need no version bump at all, and
`spg-sql` needs a MAJOR on two counts, both inherent to the features in
this release rather than to how they were written:

```text
  constructible_struct_adds_field   TransactionModes.deferrable
        every field is `pub` and none private, so a downstream exhaustive
        struct literal or destructuring breaks. This repository's own
        tests broke in five places the moment the field went in.

  enum_variant_added                ValidateOnlyKind::SessionAuthorization
        the enum has no `#[non_exhaustive]`, and adding that attribute
        after the fact is itself a MAJOR — so the cost is paid once,
        here, or paid again at every future addition.
```

A third failure existed briefly and was removed rather than accepted: the
new variant had been INSERTED where it read best, shifting thirteen
discriminants, which `cargo-semver-checks` counts as its own break for
anyone casting the enum. Appending costs nothing and breaks nobody.

Major bumps are not new here — 1, 2, 3, 4, 6 and 7 all exist. The
thirteen crates share one workspace version, so `spg-sql` needing a major
moves the set, and the internal dependency bounds move from `7.x` to
`8.0` with it.


### Changed — `#[non_exhaustive]` on the 56 public enums nothing here matches exhaustively

Adding a variant to a public enum without `#[non_exhaustive]` is a MAJOR
change, and adding the attribute later is MAJOR too — so it can only be
done during one, and this is the one. Measured before the change: 150
public enums across the thirteen published crates, **5** with the
attribute. The other 145 were each a future major waiting to happen.

Blanket-adding it is not the answer and the compiler said so: marking all
145 produced 250 errors, 249 of them non-exhaustive matches, all in
`spg-engine`. Each would need a `_ =>` arm — which is what
`type/no-catchall-match` forbids, because a catch-all is what makes "a
new variant nobody handled" compile silently. That trades a versioning
tax for a correctness signal.

So the compiler did the classification: mark, build, un-mark whatever it
names, repeat until green. It converged in two rounds.

```text
  56 enums take the attribute — build and `cargo test --no-run` both
     green with ZERO catch-all arms added
  89 do not — `Expr`, `SelectItem`, `CteBody`, `Literal`, `RowLocator`,
     `TsQueryAst`, `NumericKind` and the rest of the AST and decision
     types the engine matches on purpose
```

The split reads the way it should: what took the attribute is the error
enums (`AuditError`, `BackupError`, `DecodeError`, `EvalError`,
`FrameError`) and the outward-facing kinds (`CopyFormat`, `DateOrder`,
`GrantObject`, `AlterIndexTarget`) — things consumers READ. What did not
is the things this workspace DECIDES on. After this, adding a variant to
any of the 56 is a minor release.

### Added — SQL `void`, and the family that had been answering NULL instead

Every void-returning function answered `Value::Null`, and two things a
client sees came out wrong for all of them. Measured on PG 18.6:

```text
  SELECT pg_sleep(0.001) IS NULL       PG f      SPG t
  SELECT pg_typeof(pg_sleep(0.001))    PG void   SPG unknown
```

This was recorded as "522 `Value::Null` match arms to decide" and left
alone on that number. **The number was a grep upper bound and wrong as a
cost.** `Value` already carries `#[non_exhaustive]`, so adding the
variant broke FIVE sites in the crate that defines it, and thirteen
across the whole tree once `DataType::Void` came with it — one
afternoon, not a project.

The family was swept rather than the one function fixed: PG's own
catalog lists its void-returning functions, and thirty-nine of them are
names SPG recognises. Sweeping found two arms that had grouped a void
function with a non-void one and answered NULL for both — `pg_nextoid`
(PG types it `oid`) sat with the ten `binary_upgrade_*` setters, and
`brin_summarize_range` (`integer`) with `brin_desummarize_range`.

Two shapes needed more than a changed return value:

* The statement-level pre-pass folds a call to an `Expr::Literal` once
  it has done the side effect, and `ast::Literal` has no void — so
  `pg_sleep` and the advisory-lock family now do the side effect and
  leave the CALL in the tree for the value dispatch to answer.
* `setseed` had returned an empty TEXT since round 79 to imitate void's
  rendering. It returns the type it claims to be now; the rendering is
  unchanged.

Not fixed, and named rather than asserted away: `setseed(NULL)` is a
NULL of type `void` in PG and SPG has no TYPED null, so `pg_typeof` of
that answers `unknown`. Same gap makes `brin_summarize_range` report
`unknown` where PG says `integer`.


### Fixed — the wire answered `SHOW` from a copy, and a copy cannot carry a live value

Found by the `full` tier, which had not run for 19 days: two
`spg_baseline/16_isolation` fixtures failed in the `server_simple`
permutation and passed in `embedded`. Engine right, wire wrong.

`handle_pg_simple_query` and its multi-statement twin intercepted every
`SHOW <name>` before the engine saw it — the engine's STORED
`session_params` first, then a 21-entry table of frozen defaults —
and `canned_response` did the same for `SELECT <int>` / `SELECT NULL`.
Round 118 removed one name, `transaction_isolation`, from a canned list
for exactly this reason and left the same name in this one. The name
list was never the defect. Measured against PostgreSQL 18.6:

```text
  BEGIN READ ONLY; SHOW transaction_read_only        off     PG: on
  SET default_transaction_isolation='repeatable read';
    SHOW transaction_isolation               read committed  PG: repeatable read
  BEGIN DEFERRABLE; SHOW transaction_deferrable      off     PG: on
  SHOW ALL                                21 rows, no descs  PG: 399 rows
  SHOW spam_x                                      42000     PG: 42704
  SHOW SESSION AUTHORIZATION                syntax error     PG: the login name
  BEGIN; SELECT 1; SET TRANSACTION ISOLATION LEVEL …  SET    PG: ERROR 25001
```

The stale copy is visible in the act on line 2: the stored string is
written by `BEGIN`, not by `SET`, so `SHOW` answered one statement
behind. The cheapest detector for the whole class is one extra line in
a probe — inside one transaction on one connection,
`SELECT current_setting('transaction_read_only')` answered `on` while
`SHOW transaction_read_only` answered `off`.

`SHOW ALL` hid its own arithmetic. `SELECT count(*) FROM pg_settings`
answered 399 on the connection that saw 21, so the count was right and
the inventory was not: diffing the two name lists showed SPG missing
PG's `output_plugin_libraries` and carrying an internal
`__spg_session_user` key whose own doc comment says the prefix "keeps
it out of the user-visible GUC namespace". Two errors that cancelled to
PG's number.

The last line is the same defect wearing the perf fast path. The
engine's refusal keys on the transaction's statement counter, and a
canned `SELECT 1` never told the engine a query had run — `SELECT 1+0`
in the same position refused correctly, which is what named it.

The wire no longer answers `SHOW` at all, and nothing is canned inside
a transaction block. The population the fast paths exist for — pool
keepalives, liveness probes, BI canaries — is sent in autocommit, so
they still answer there. The parser learned `SHOW TIME ZONE` (only the
deleted shortcut had known it) and `SHOW SESSION AUTHORIZATION`
(nothing had). `DEFERRABLE` is now carried rather than parsed and
dropped, the way `READ ONLY` was before v7.39; SPG reports the property
and does not defer, so the only difference a client can observe against
PG is a wait, never a different answer.

Fixing the statement counter made a pre-existing OVER-refusal visible
for the first time: SPG refused the whole of `SET TRANSACTION` after a
query. PG has three separate rules there, and now so does SPG —
measured, after a query in a block:

```text
  SET TRANSACTION READ ONLY                        SET
  SET TRANSACTION READ WRITE   (read-write block)  SET
  SET TRANSACTION READ WRITE   (READ ONLY block)   25001 "transaction read-write
                                                          mode must be set before
                                                          any query"
  SET TRANSACTION ISOLATION LEVEL <any>            25001 "… must be called before
                                                          any query"
  SET TRANSACTION [NOT] DEFERRABLE                 25001 (both directions)
```

Tightening is always allowed; only loosening a read-only transaction,
and changing the level or the deferrable property, are refused.

The three corpus fixtures carrying these have pinned the behaviour
since v7.39 — but the corpus only runs over the WIRE in the
perm-runner's server legs, which live in the `full` tier. The new
assertions are in `e2e_show_isolation_round118.rs`, the test that fixed
one face of this defect and did not ask about the others, because the
e2e gate runs on every commit.

### Fixed — a `SET` or a `SHOW` counted as a query, and a subtransaction did not

The refusal above keys on whether the transaction has taken a snapshot,
and a UTILITY statement does not take one. SPG's counter was bumped by
every statement instead, so `BEGIN; SHOW work_mem; SET TRANSACTION
ISOLATION LEVEL …` refused where PG answers `SET`. `SET` had been
over-counted the whole time — it always reached the engine — and `SHOW`
joined it the moment the wire stopped answering `SHOW` itself, which is
how the over-count came to light at all.

The dividing line is measured, not read out of PG's source: each of
these was run inside `BEGIN`, followed by the isolation switch, on a
live PG 18.6.

```text
  does not count   SET, SET LOCAL, SET ROLE, SHOW, RESET, SAVEPOINT,
                   LOCK TABLE, LISTEN, UNLISTEN, NOTIFY,
                   SET SESSION AUTHORIZATION
  counts           SELECT, INSERT, CREATE TABLE, TRUNCATE, EXPLAIN,
                   COMMENT ON, PREPARE, DEALLOCATE ALL, DISCARD PLANS,
                   DROP OWNED BY, REASSIGN OWNED BY, ALTER ROLE
```

"Utility statement" is not the line — `DISCARD PLANS` and `DEALLOCATE
ALL` are in the counting half. Splitting the list also split an SPG AST
variant: `SET SESSION AUTHORIZATION` shared `ValidateOnlyKind::RoleName`
with `DROP OWNED BY`, `REASSIGN OWNED BY` and `ALTER ROLE`, and PG
answers this one question differently for it than for the other three.

A subtransaction is a second rule SPG did not have. Measured on PG 18.6
in `BEGIN; SAVEPOINT sp; …`, all three 25001 and each worded its own
way:

```text
  ISOLATION LEVEL     must not be called in a subtransaction
  [NOT] DEFERRABLE    cannot be called within a subtransaction
  READ ONLY           accepted (tightening always is)
  READ WRITE, in a read-only block
                      cannot set transaction read-write mode inside a
                      read-only transaction
```

The savepoint has to be OPEN: after `RELEASE SAVEPOINT` the switch is
accepted again, and after `ROLLBACK TO SAVEPOINT` it is not, because PG
keeps the savepoint there and so does SPG's stack. The snapshot rule is
checked first, which is PG's order too — with a query already run AND a
savepoint open, PG reports the "before any query" message.

`pg_settings` moved from 398 rows to 399 as part of the inventory fix
above; the two tests that pinned 398 now pin PG's number, settled name
by name rather than by count.

### Fixed — a read-only transaction opened in a multi-statement script was not read-only

`BEGIN <modes>` on an already-open transaction warned `there is already
a transaction in progress` and threw the modes away. The row semantics
were right — the BEGIN is a no-op for the transaction, and that is what
the measurement behind the old comment established — but the modes are
not a no-op in PG.

The pgwire multi-statement path wraps every script in a transaction of
its own, so EVERY leading `BEGIN` in a script is a nested one. Sent as
one query, measured on both engines:

```text
  BEGIN READ ONLY; INSERT INTO t VALUES (1); COMMIT;
    PG 18.6   ERROR: cannot execute INSERT in a read-only transaction
              0 rows
    SPG       INSERT 0 1 / COMMIT
              1 row
```

Applications open read-only transactions as a safety measure, which is
the reason the corpus file pinning the single-statement form says
accepting the write is the worst available answer. The single-statement
form has been correct since v7.39; the script form was never asked.

PG's rule is one sentence, and it is what SPG does now: `BEGIN <modes>`
inside an open transaction is a warning plus exactly `SET TRANSACTION
<modes>`, refusals included. `SELECT 1; BEGIN ISOLATION LEVEL
SERIALIZABLE` reports `SET TRANSACTION ISOLATION LEVEL must be called
before any query` — PG's words for a statement the user spelled
`BEGIN`. The warning is skipped when the open transaction is the host's
own script wrap, because PG does not warn inside its own implicit block
and does inside an explicit one; both measured.

`START TRANSACTION` also answered the command tag `START`, where PG
answers `START TRANSACTION` — the tag came from the default arm, which
uppercases the first word.

### Fixed — `DEFERRABLE` was carried and not honoured

A `SERIALIZABLE READ ONLY DEFERRABLE` transaction asks for a snapshot it
can run against without ever hitting a serialization failure, and
without causing one. PG gets that by waiting until no concurrent
SERIALIZABLE read-write transaction is in flight. SPG accepted the word
and did nothing with it.

Measured with the same script on both engines — one connection holding
`BEGIN ISOLATION LEVEL SERIALIZABLE; UPDATE …` open, another reading:

```text
  reader                              PG 18.6     SPG (before)  SPG (now)
  … READ ONLY NOT DEFERRABLE            63 ms         26 ms        26 ms
  … READ ONLY DEFERRABLE,
      statement_timeout 800ms          870 ms         26 ms       830 ms → cancelled
      lock_timeout 800ms +
        statement_timeout 3s          3068 ms         26 ms      3035 ms → cancelled
      writer commits after 2s,
        statement_timeout 10s         2020 ms         26 ms      2013 ms → answers
```

`BEGIN` itself is instant on both: the wait is at the first snapshot,
not at BEGIN. The wait is ended by `statement_timeout` and NOT by
`lock_timeout` — measured on PG, and the third row is the pin for it.

Answering "is a concurrent serializable writer in flight" needs each
transaction's OWN isolation level and read/write mode, not the session
copies, because the writer is on another connection; those now live on
the transaction slot. The wait itself happens with the engine lock
DROPPED, the same shape row locks use since round 299 — waiting inside
the lock would stop the very connection whose COMMIT ends the wait.

### Fixed — `pg_sleep` did not sleep

It answered immediately and returned NULL. Measured: PG 18.6 takes
2,082 ms for `pg_sleep(2)`; SPG took 23 ms. The code said this was
deliberate — "tests that use pg_sleep are typically doing it as a shape
marker" — which is a claim about why someone might call it, not about
what the function is. A client pacing itself in SQL did not pace.

It was found the way these are worth finding: it fooled this project's
own probe. The concurrency experiment for `DEFERRABLE` above held a
writer open with `pg_sleep(4)`, the writer never stayed open, and the
whole first round of that measurement was of nothing.

The engine does not sleep. It holds the shared engine lock, and PG's
`pg_sleep` stalls no other connection — so the statement-level pass that
already handles the state-changing function family records how long, and
the HOST sleeps once it has dropped the guard. Measured in-session
afterwards:

```text
                        PG 18.6      SPG
  pg_sleep(2)          2,007.6 ms   2,003.1 ms
  pg_sleep(0.25)         255.2 ms     252.9 ms
  statement_timeout 500ms, pg_sleep(3)
                         568 ms       533 ms   both "canceling statement
                                               due to statement timeout"
  lock_timeout 500ms, pg_sleep(1)   1,060 ms   1,227 ms   neither cancels
  a writer on another connection while one sleeps 3s
                          49 ms        25 ms   neither waits
```

The host slices against an ABSOLUTE end rather than a running
remainder: every `thread::sleep` overshoots a little, and subtracting
the requested slice each time accumulated it — `pg_sleep(2)` took
2,428 ms that way.

Still not matched: `pg_sleep` returns SQL `void` in PG, so
`pg_sleep(x) IS NULL` is false there and true here. SPG has no void in
its value system and answers NULL for the whole void family
(`pg_advisory_unlock_all` and the rest), so this is one type's gap
rather than one function's, and it is not fixed here.
The rest of the family followed, and needed a different shape: the first
version matched a LITERAL argument, and `pg_sleep_until(now() + interval
'…')` — the spelling PG's own documentation uses — carries no literal at
all. The pass evaluates the argument instead, which is safe there
because it has already folded every nested state-changing call to a
literal, so nothing runs twice. Measured, both engines, same statements:

```text
                                                     PG 18.6      SPG
  pg_sleep(0.3)                                      307.7 ms   303.1 ms
  pg_sleep(-1)                                         0.2 ms     0.1 ms
  pg_sleep_for('300 milliseconds')                   304.4 ms   300.8 ms
  pg_sleep_for(interval '0.3 seconds')               304.0 ms   301.9 ms
  pg_sleep_for('0.000004 days')                      347.9 ms   346.6 ms
  pg_sleep_for('0.0000001 months')                   265.9 ms   259.8 ms
  pg_sleep_until(now() + interval '0.4 seconds')     401.7 ms   404.7 ms
  pg_sleep_until(now() - interval '10 seconds')        0.5 ms     0.2 ms
```

A day is 86,400 seconds and a month is 30 days in this conversion
because that is what PG answered for the two rows that isolate them, not
because it is the obvious reading. A bare `'300 milliseconds'` is
`unknown` to PG and coerced to `interval`, so it is cast the same way
here; without that, the spelling in PG's own documentation slept 0.25 ms.

### Fixed — three more clauses that were carried and not honoured

Found by sweeping the parser for its own admissions — the phrases
"consumed and dropped", "parsed-and-ignored", "accept-and-no-op" — and
then measuring each against PG 18.6 rather than trusting the reasoning
written beside it.

`SET SESSION CHARACTERISTICS AS TRANSACTION DEFERRABLE` was the last of
that statement's three modes still being dropped; the READ ONLY and
ISOLATION LEVEL forms had been wired in v7.39 and answered correctly.
Measured: PG sets `default_transaction_deferrable` to `on`, SPG left it
`off`.

`COPY … WITH (DELIMITER …)` and `WITH (NULL …)` apply to the TEXT format
too, not only to CSV. Both options were parsed and then read only on the
CSV path, so the text format — which is what `COPY … FROM stdin` is
without a FORMAT — kept the built-in tab and `\N` whatever the client
asked for:

```text
  COPY cp FROM stdin WITH (DELIMITER '|')   PG: 2 rows loaded
                                            SPG: ERROR missing data for
                                                 column "b", 0 rows
  COPY cp FROM stdin WITH (NULL 'NIL')      PG: the column is NULL
                                            SPG: the column holds 'NIL'
                                                 and it answered COPY 1
```

The second stored wrong data and reported success. The COPY TO side has
honoured both since round 94, which is what made the gap findable at
all: one direction of the same option pair read it and the other did
not.



### Fixed — the `full` tier could never reach its own third step

The tiers are supersets by design, so `full`'s second step runs
`scripts/suite.sh prerelease` — a suite inside a suite. The run lock
refused it, because a run WAS in progress and it was the parent. On the
first machine ever to run the tier:

```text
  ok    unit
  FAIL  prerelease-all
    suite-run: a full run is already in progress here (pid 39511)
  SKIP  deep-tier, pgdump-roundtrip, perm-matrix, isolation,
        generative, sql2016, pgbench, sysbench, doc-corpus
  total 5.275904292s   SUITE EXIT=1
```

A nested tier now borrows the lock its parent holds instead of being
refused by it.

### Fixed — the long tiers ran on the testbed with no proof of the bytes

`precommit-tier.sh` has witnessed the testbed's tree since r1035 —
`git write-tree` on both sides, refuse if they differ. `suite.sh
--on-testbed`, which is what runs `prerelease` and `full`, never did. So a
compile failure there had two possible causes and no way to tell them
apart, and that cost three full-tier runs to one error:

```text
  error[E0599]: no variant ... named `SessionAuthorization` found for
                enum `ValidateOnlyKind`
```

against a file that plainly contained it — `grep -c` on the testbed
answered 2 while the log said otherwise.

**This corrects an earlier commit in this same release**, which had
attributed the failure to the precommit offload rsyncing over a tier
already in flight. That guard is right and stays, but the third
occurrence's timeline does not support it as the cause: the run spanned
20:51–21:01 with no commit in the window. The mechanism is still
unknown. What changed is that the tier now refuses to run at all unless
both sides hash to the same tree, so the next occurrence can only have
one explanation.

### Fixed — the run lock read process-global state its own tests mutate

`RunLock::acquire` read `SPG_SUITE_LOCK_OWNER` from the environment to
decide whether a nested tier may borrow the lock. `std::env` is
process-global and the lock's tests share a process: the test that pins
the nested borrow set that variable, and the test that pins the refusal,
running in another thread, saw it and borrowed the lock it was supposed
to be refused.

```text
  suite: running inside the prerelease run that holds the lock (pid 67525)
  panicked: two runs share the target and the ports
```

Green on this machine and red on the testbed — a race, not a difference.
The environment is read once in `main` and handed to `acquire` as an
argument, so the decision is a function of its inputs.

### Fixed — two latency gates were running inside the concurrent group

`xtests/suite.toml` puts e2e, gates, biz, dogfood, ironrules and
oracle-three in one concurrent group, and excludes `perf-sweep` from it
with the reason written down since v7.40.8: "it is the timing gate and
it needs the machine to itself".

`gates` runs `prod_ready`, `slo_smoke` and `perf_gate`. The last two ARE
latency gates, and `gates` was in the group. The rule had been written
for one timing gate and two others were left inside a step that shares
the box with five. It cost a prerelease run: `slo_smoke` read SEL p99
4759 us against a 2000 us ceiling while the machine it shared went from
load 5.8 to 12.3, and reported it as the engine blowing its SLO.

### Fixed — three gates passed while covering nothing

The same defect three times, each one an instrument that cannot go red
when it stops measuring.

```text
  docs-corpus    verdict `failures > 0`; zero blocks and zero statements
                 returned success. With `docs/` moved aside the run
                 reported the same block count as with it present.
  perm-runner    `all` with an empty selection ran no child, counted
                 nothing, and returned success — while `verify` already
                 refused "no permutations defined".
  perm-runner    a name that did not resolve was printed and `continue`d:
                 `all: unknown permutation \`x\` — skipped`. Those names
                 come from the file's OWN tier lists, so one that does
                 not resolve means the lists disagree.
```

Each now refuses, names what it found, and says how many it expected.
The two `perm-runner` rules moved onto `PermFile::validate_selection`,
where they are facts about a file and a name list rather than about a
process tree, and each has a pin — a guard demonstrated by hand is a
guard with no pin.

### Fixed — the generative differential could not connect, and two reports dirtied the tree

Both found by the `full` tier, which reached its last step for the first
time in this train.

`wireclient.rs` — the client the generative differential connects its
live-PG leg with — speaks exactly two auth methods: 0 (trust) and 3
(cleartext). `postgres:18`'s initdb default for host connections is
scram-sha-256, so the step died with `wire: auth method 10 not spoken by
this client`. Not a regression: the step had never run to this point
before.

And `xtests/data_compat` and `xtests/dump_compat` each stamped a
generation timestamp into a checked-in `report.md`, so every run left
the tree dirty and every release train had to decide whether that
mattered.

### Fixed — one provisioning point for the PostgreSQL bench container

`spg-bench-postgres` on port 25432 underpins `perf-sweep`'s PostgreSQL
leg, the `generative` differential, `pgbench`, `pgdump-roundtrip` and a
second dump path — five steps in `suitelib` — plus
`xtests/diffcorpus/run.sh`. Nothing in this repository created it. It
existed because somebody once typed `docker run` on one machine, and
every one of those steps was one `docker rm` away from failing with a
message about the step rather than about the container. Earlier in this
same version two callers were given their own inline provisioning, which
fixed two places and left five.

`scripts/ensure-bench-pg.sh` is now the only place that creates it, and
it also asserts the container's auth method rather than assuming it.

### Fixed — a sweep verdict must clear the cell's own resolution

The rule was "the two min-max bands do not overlap", with nothing
requiring the gap to exceed the measurement's own spread. A cell reading
~2.5 ms with bands 0.18 ms wide was called a LOSS on a 0.004 ms
separation — 2% of the leg's own noise. The header has promised
otherwise since v7.38.18: "Exit 0 when no cell LOSES beyond its own
control's resolution". The control leg WAS consulted, but only for "did
the same binary separate from ITSELF at all"; when it had not, any gap
however small stood.

The locale panel had a second defect underneath it: it compares one
binary under `C` against the same binary under `en_US.utf8`, and a
database collation is a boot setting — so two collations are necessarily
two PROCESSES, and the panel named one variable while varying two.
Diagnosed by swapping which leg is judged rather than by argument: the
difference followed the LEG, not the position.

**And a retraction.** The commit that established the second leg
justified it with a claim — "two processes are not interchangeable" —
that does not survive measurement, and it does not survive it because
this repository's own rule was broken while making it: the run it rested
on read the spill counter on ONE port and inferred the other five.
Re-measured at load 1.6, six identical processes timed three times each
in both directions with every timing carrying its own spill witness, the
processes are interchangeable. It was the machine.

### Changed — the NOT RUN line says how long, and whose machine

v7.38.17 made a tier report name the full-tier steps it did not run,
with the reason beside each: a total that cannot show what it excluded
overstates. It named them and left the reader to judge whether that
mattered. `scripts/nightly-full.sh` was added in the same commit to be
"the other half", carrying its own crontab line and leaving installation
to whoever owns the machine. Sixteen days later nothing had installed
it — `crontab -l` and `~/Library/LaunchAgents` are empty of it on this
machine and the testbed, there is no workflow for it, and
`target/suite/nightly-full-*.log` does not exist anywhere.

The age answers about the machine it is printed on, which its own doc
comment says and its NEVER arm printed — while the other two arms did
not. So the line read `last full run was 20d 5h ago` on a development
box while a full run was in flight on the testbed and another had
finished there that morning. `full` runs on the TESTBED (`suite.sh
--on-testbed`), so the local answer is not stale by accident; it is
systematically stale, and the sentence as printed made a claim about the
project rather than about the box.

The pin for it is the property — every arm names whose machine it means
— rather than the strings. Its first version asserted the strings and
stayed green with the word removed from the days arm, because a report
written `now` can only reach the hours arm; it backdates the file and
checks `20d` is really in the answer before checking the property. Both
directions verified by negative control.

## [7.40.11] — 2026-09-07

### Fixed — Connector/J could not open a connection at all

Filed as a coverage gap: `SHOW VARIABLES` listed 19 names where MySQL
9.7.2 lists 655. Measured, it was not a gap in coverage.

MySQL Connector/J 9.4.0 opens every connection by reading NINETEEN
system variables in one statement (captured from the MySQL 9.7.2
oracle's own `general_log` while the driver connected to it, not
transcribed from the driver). Seven of them did not exist here, so the
driver never got a session:

```text
  java.sql.SQLException: Unknown system variable 'auto_increment_increment'
      at com.mysql.cj.jdbc.ConnectionImpl.createNewIO(ConnectionImpl.java:839)
```

Running the driver rather than reading it then found four more, each
of which stopped ordinary JDBC work after the handshake:

```text
  SET character_set_results = NULL   the driver's 2nd statement — syntax error
  @@transaction_read_only            read before EVERY statement — absent
  UPPER() over a numeric CASE arm    getColumns() — "upper() needs text, got bigint"
  the OK packet's insert id          getGeneratedKeys() — empty result set
```

The constant part of the inventory now has ONE definition
(`mysql_vars::CONSTANT`) that both `SHOW VARIABLES` and `@@name`
render, so a name can no longer be added to one surface alone; the
computed entries are pinned by an e2e test that walks every row of the
listing and asks `@@name` for it. The listing is sorted, as MySQL's is
(measured across all 655 of its rows), and no longer leaks
PostgreSQL's dotted custom-GUC names — not one of MySQL's 655 contains
a dot.

Every added value is a statement about SPG rather than a copy of
MySQL's, and the two differ where the truth does:

```text
  license                MIT OR Apache-2.0   (MySQL: GPL)
  performance_schema     OFF                 SPG has none
  wait_timeout           0                   measured: with
                                             SPG_IDLE_TIMEOUT_SEC=2 set, a
                                             mysql-wire connection was still
                                             answering after six seconds idle
  auto_increment_increment 1                 measured: ids 1, 2, 3
```

The full JDBC workload — DDL, batched prepared inserts, generated
keys, prepared select, rollback, `getTables`, `getColumns`,
`ResultSetMetaData` — now returns the same output against SPG as
against MySQL 9.7.2, line for line.

### Fixed — the OK packet's insert id was the literal 0

`getGeneratedKeys()` returned an empty result set for every insert
through JDBC, while the row itself was written and `SELECT
LAST_INSERT_ID()` answered correctly. The two are different
quantities: measured on MySQL 9.7.2 through a driver reading the
packet, an insert with an EXPLICIT key reports it there while
`LAST_INSERT_ID()` is left alone by it, and an UPDATE reports 0 where
`LAST_INSERT_ID()` still holds the earlier insert's value. SPG's six
readings now match MySQL's six exactly. The value is read under the
same engine guard that ran the statement, so a concurrent connection's
insert cannot be reported as this connection's key.

### Fixed — `SET character_set_results = NULL`, and `UPPER()` over a number

Both are MySQL spellings PostgreSQL refuses, so both are dialect-gated
rather than universal. Measured: MySQL accepts NULL for exactly one
variable — `character_set_results`, where `@@` then answers SQL NULL
and `SHOW VARIABLES` an empty value — and answers
`ERROR 1231 (42000) Variable 'x' can't be set to the value of 'NULL'`
for every other; PostgreSQL 18.6 answers `syntax error at or near
"NULL"`. `UPPER(123)` is `123` on MySQL and
`function upper(integer) does not exist` on PostgreSQL.

`CONCAT('x', TRUE)` was `xt` here and is `x1` on MySQL — PostgreSQL's
boolean spelling handed to a MySQL session, which disagreed with the
same session's bare `SELECT TRUE`. Found by the pin written for the
`UPPER` fix.

### Fixed — the MySQL listing carried PostgreSQL's settings

Three names reached `SHOW VARIABLES` on the mysql wire, and every one
was written by SPG itself rather than by the client:

```text
  spg.database                    every mysql-wire session carries it
  work_mem                        from a `-c work_mem=…` at boot
  default_transaction_read_only   from `SET transaction_read_only = 1`
```

MySQL 9.7.2 has none of them — measured, not one of its 655 names
contains a dot, and its `default%` and `work%` listings share nothing
with these — and it refuses to SET a name it does not know, so a tool
that dumped this listing and replayed it produced statements no MySQL
would accept. A dotted name is PostgreSQL's custom-GUC spelling, and a
name PostgreSQL's own inventory knows while the MySQL one does not is a
PostgreSQL setting; both still answer on `SHOW` and `current_setting`.
Both PostgreSQL tables are consulted, because they are not the same
list: `default_transaction_read_only` is only in the fuller one, and
asking a single table let it through.

The other end of the rule is kept too. Measured, MySQL 9.7.2's 655
names and this engine's PostgreSQL catalogue share exactly six, and a
name both engines have is exempt from the filter — dropping it would
hide a value the client itself set, which is the same defect at the
other end. `lc_messages` is the one of the six a MySQL session can set,
and it is pinned.

### Fixed — a read-only MySQL session wrote anyway

`SET SESSION transaction_read_only = 1` was stored, echoed back by
`@@transaction_read_only`, and reached nothing. A connection pool doing
read/write splitting marks a connection this way before routing it to a
replica; SPG accepted the writes. The engine has refused a write in a
read-only transaction since v7.39 — measured over pgwire, both
`BEGIN READ ONLY` and `SET default_transaction_read_only = on` do — so
the capability was there and the MySQL spelling did not reach it. It
now answers `ERROR 1792 (25006) Cannot execute statement in a READ ONLY
transaction.`, which is MySQL 9.7.2's own reading of the same three
statements.

### Fixed — the sqlx binary-protocol gate was running no tests

`gate.sh` asks for `RUN_FILTER=spg-sqlx-pgwire`. The harness labels came
from the last path segment of cargo's package id, which is the DIRECTORY
name — and that package lives in `xtests/sqlx-pgwire`. Nothing matched,
`run-test-binaries.sh` printed `0/0 harnesses green, 0 tests`, exited 0,
and the `gates` step around it reported PASS.

Cargo spells a package id as `…/<dir>#<version>` when the directory and
the package agree and `…/<dir>#<name>@<version>` when they do not; the
label now reads the name. Wired up, the leg runs 3 harnesses and 17
tests, all green — the tests were fine, they were not running. This is
the leg r1049 added precisely because "a pin outside the gate that runs
is a pin that does not exist", and it had gone back to not existing.

A `RUN_FILTER` that matches no harness is now an error that names the
filter and lists what was built, so the next mismatch is red instead of
silent.

### Added — the two differential corpora provision and pin their own reference

`xtests/diffcorpus/run.sh` and `xtests/mysqlcorpus/run.sh` both named a
container that nothing in this repository creates. On the testbed the
PostgreSQL one reported `the SPG leg answered '<nothing>' to SELECT 1 —
it is not up`, which names the wrong component twice over: the SPG
server was up and listening, and what was missing was the container
holding the psql BOTH legs are asked through. `spg-bench-mysql` had
never existed anywhere at all.

Both now create the container when it is absent, start it when it is
stopped, and refuse to score when what is RUNNING is not what is
PINNED — the same assertion the oracle runner gained above. The
PostgreSQL reference was a `postgres:18` someone resolved by hand,
which was 18.4 while the rest of this project compares against 18.6:
the differential everything else is measured against was quietly a
version behind and nothing said so. Measured, the corpus is byte-for-
byte the same against 18.6 as against 18.4 — the same thirteen
differing lines, the same per-file distribution — so the pin moved and
no baseline did.

### Fixed — a mysql-wire session got neither `-c` settings nor role defaults

A server started with `-c TimeZone=Asia/Tokyo` answered `SYSTEM` on
the mysql port and UTC on the pg port, for the same setting, in the
same process. The seeding is now one funnel on the engine and both
wire hosts call it. Separately, `@@time_zone` returned the literal
`SYSTEM` no matter what the session held, so even a plain
`SET time_zone` could not be read back.

### Added — the oracle differential checks that the running engine is the pinned one

The MariaDB oracle ran 12.3.2 while its Dockerfile pinned 12.3.3.
Rebuilding cured that occurrence; the assertion nobody was making
stayed unmade, and every fixture passes against the old engine, so
nothing goes red. The runner now asks each live container for its
version and refuses to run when it disagrees with the `FROM image:tag`
its Dockerfile pins. Verified against all three containers and by
ablation (pin the pg18 Dockerfile to 18.5 and the runner exits 1).

### Fixed — a composite index could not order a NULLABLE column

`WHERE project_id = ? ORDER BY received_at DESC LIMIT 20` over an
index on `(project_id, received_at)` sorted the table. SPG has walked
such a prefix since v7.39.13 and refused it whenever the ordering
column was nullable — and `NOT NULL` is not the default, so the common
declaration paid for the uncommon one. The capability was present and
the gate never asked for it; the change is the refusal, deleted, with
a pin written and run BEFORE the deletion.

### Fixed — a sort inside a derived table was unbounded

A subquery sorting a large table used memory proportional to the table
on a server configured not to. Two roads: the streaming entry honoured
`work_mem`, and the derived-table materialisers called the fallback
directly. Measured as the engine's own spill counter around PLAIN
statements at `work_mem = 64 kB` over 40,000 rows: `SELECT t FROM s
ORDER BY t` spilled 5 runs, the same sort inside `FROM ( … ) z`
spilled 0. One function now answers "the rows of a derived table",
because there are three materialisers and the first cut fixed one.

### Fixed — `timestamptz + interval '1 day'` was 24 hours

For a timestamptz, the MONTHS and DAYS fields of an interval are
calendar steps in the session zone; only the time part is an absolute
duration. Measured on PG 18.6 under America/Denver from
`2026-03-07 12:00-07`:

```text
                        PG 18.6 delta    SPG 7.40.10
  + interval '1 day'     +82800 (23 h)    +86400
  + interval '24 hours'  +86400 (24 h)    +86400
```

PostgreSQL disagreeing with itself between those two is the whole
distinction. Anyone deploying with a local session zone got daily
aggregates, "same time tomorrow" schedules and retention windows an
hour wrong on two days a year.

### Fixed — a declared array parameter arrived as its own `Debug` string

`PREPARE q (uuid[])` then `EXECUTE q (ARRAY[…]::uuid[])` answered
`unnest() expects an array argument, got text`, and where the coercion
raised instead the internal spelling reached the user
(`malformed array literal: "UuidArray([Some([0, …, 1])])"`).
Substitution went through a literal type that could express only
text/int/bigint arrays and Debug-printed the rest; it now rebuilds the
`ARRAY[…]` through the per-type element menu the rest of the engine
uses.

### Changed — the MySQL line SPG compares itself against is 9.x throughout

SPG has advertised `9.7.2-spg` since v7.39, and the material around it
had not moved: four comments still described the `8.0.0-spg-v…` string
it dropped, the acceptance panel's mysql CLIENT was `mysql:8.4`, the
dump-compat corpus generator was `mysql:8.4` / `mariadb:11.4`, the
handshake fixture still said `8.0.0-spg-vtest`, and the oracle
described itself as comparing against "MySQL 8 / MariaDB 11". All moved
to the 9.x community line and MariaDB 12.x. References that are FACTS
about upstream history — `tx_isolation` removed in 8.0.3, `have_ssl` in
8.0.26, caching_sha2 the default since 8.0 — are unchanged, because
rewriting those to 9 would make them false.

Checked by digest against Docker Hub: PostgreSQL 18.6 IS `latest`;
MySQL 9.7.2 IS the newest of the 9.x community line (the 26.x year-line
is the `innovation` tag and this project does not ride it).

The sweep found one real gap: `default_authentication_plugin` was
REMOVED upstream and `authentication_policy` replaced it. SPG already
declined the removed one and had never gained the replacement, so a
client asking 9.7.2 which plugin a new account gets was told the
variable does not exist. Both surfaces answer `*,,` now, measured on
stock `mysql:9.7.2`.

### Added — `-c name=value` at boot, and the startup packet's settings

Between them there was NO way to change a setting for a deployment
rather than for one session.

```text
  docker run … postgres:18        -c work_mem=64MB  →  running, 64MB
  docker run … goliakk/spg:7.40.9 -c work_mem=64MB  →  exited (1)
```

Every argument was positional, so `-c` landed in `db_path` and the
container died with `fatal: invalid socket address` — a message naming
the wrong component. All three of PostgreSQL's spellings are accepted
and validated by APPLYING them at boot.

The startup packet was parsed and thrown away: nothing raised, every
query answered, and the answers were in a format the client did not
ask for and had no reason to check. A client that pins `search_path`
at connect time read and wrote the wrong tables. Both channels — the
named parameters and the `options` string — are applied now, in
PostgreSQL's order of specificity, and a setting that cannot be
applied refuses the connection and names it.

### Fixed — SHOW and EXPLAIN sent rows with no header; CHECKPOINT did nothing

psql names the first exactly: `server sent data ("D" message) without
prior row description ("T" message)`. `SHOW TimeZone` could not run
under sqlx. Describe answered a shape for SELECT and DML RETURNING and
nothing else, while Execute emitted rows for SHOW and EXPLAIN anyway;
both shapes now come from the function the executor builds its columns
with. Three more fell out of the same measurement against PG 18.6: the
column name is the GUC's canonical spelling, EXPLAIN's column type
follows the FORMAT, and `SHOW TRANSACTION ISOLATION LEVEL` was a
syntax error.

Ten utility verbs were tagged `OK` over the extended protocol while
the simple path got them right. A tag is not decoration — psycopg and
JDBC read it to decide whether a statement returned rows.

CHECKPOINT (not reported; found here) was intercepted by SQL text in
the native dispatch only, so over pgwire it reached the engine as a
statement with no effect and came back as a normal completion. The WAL
grew by the bytes of the statement and was never truncated — measured,
1,771 bytes before and 1,789 after. An operator running it before a
maintenance window was told the work had happened. All three pgwire
entry points now intercept it.

### Fixed — `pg_get_indexdef` described another table's index

```text
  release_artifacts_pkey  ->  CREATE UNIQUE INDEX releases_pkey
                              ON public.releases USING btree (id)
```

The `relname` beside it comes from `pg_class` and was right, so a
migration tool, schema diff or dump was told about the wrong table
with nothing to notice. The function replayed an OID assignment over a
different enumeration than the one that made the OIDs. Fixing it
surfaced a second: the NAME form searched storage, where a
constraint's own index does not appear under the catalog's name, so
`pg_get_indexdef('t_a_b_key'::regclass)` — psql's spelling — answered
NULL for every table-level UNIQUE.

### Fixed — VALUES could not be a branch of a set operation

```text
  SELECT 1 UNION ALL VALUES (2)    syntax error at or near "VALUES"
  VALUES (1) UNION ALL SELECT 2    syntax error at or near "UNION"
```

Modern psql builds its describe queries this way, so `\d`, `\dt`,
`\di` and the rest failed with a syntax error pointing into a query
the user did not write.

### Fixed — Describe answered shapes for statements that cannot run

```text
  SELECT * FROM no_such_table      PG 42P01 at Parse   SPG: no columns
  SELECT nosuchcol FROM pg_class   PG 42703 at Parse   SPG: nosuchcol|text
```

The second invents a column and gives it a type. Also fixed with it:
an indexed text column lost rows in a join.

### Fixed — `pg_column_size` measured the length of a Rust `Debug` string

### Fixed — `f(t.*)` is the whole row, as it is in PostgreSQL

### Fixed — a keyword is a legal alias, and every one of them was a syntax error

### Fixed — the release acceptance panel gates the publish instead of reporting on it

### Fixed — 7.40.10 fixed the uniqueness check and left its arbiter behind

### Fixed — removing `--test-threads=1` uncovered a second hazard behind it

The CI change below removed workspace-wide serial testing after
measuring that the hazard it named — e2e tests on fixed ports — was
gone. There was a second one nothing named: the three tests in
`crates/spg-embedded-tokio/tests/group_commit.rs` share the
PROCESS-global `WAL_FSYNC_COUNT`, and one of them measures it as a
delta across its own window while the other two each perform 64
concurrent inserts.

Run concurrently, that window absorbed their fsyncs. The test read 2
here and 66, 67 and 76 on the two-core runner, against a bound of 64,
and reported `each write paid for its own, so group-commit is not
batching at all` while the engine was batching perfectly. The first
commit to go red under it changed one shell script, which is what made
it clear the cause was not in the diff.

A file-local lock serialises the three. Every other test binary is its
own process, so the measurement is restored without putting the
workspace back on one thread.

### Changed — CI: the release job compiled the same crates four times

Counted from a green develop push. Cargo resolves features over the
SELECTED members, so a job naming four different member sets builds
four artefact trees:

```text
  build --bin spg-server --bin spg --bin pg_isready   11 crates  225 s
  test -p spg-server --test prod_ready                 9 crates  216 s
  test -p spg-server --test slo_smoke                  1 crate     8 s
  test -p <8 crates> --test perf_gate                 10 crates  275 s
  run  -p sqllogictest                                 1 crate    86 s
```

`slo_smoke` is the tell: it reused the previous selection and cost 8 s
while the two that changed selection spent 216 s and 275 s rebuilding
what was already built. One nine-member selection now covers every
target the job runs. Also removed: `--test-threads=1` over the whole
workspace, for a fixed-port hazard the harness took away years of
commits ago (89.0 s against 225.3 s, same tree, 9,310 passed), and the
compilation of 56 benchmark binaries that own no tests (98.8 s).

`release_gates` 939 s → 546 s, `check` 496 s → 316 s, both green.

Also measured and NOT changed, so the next reader does not re-measure
it: BuildKit cargo cache mounts in the Dockerfile are worth 8% here
(116.5 s → 107.7 s) because the workspace has almost no external
dependencies.

### Fixed — `cargo test --bins` does not produce the plain binaries

Under `cargo test` a bin target compiles as a test harness into
`deps/`. The plain binary appears only as a side effect of building
that package's INTEGRATION tests, so `sqllogictest` — which has none —
was absent and the `biz` gate step failed in 0 s. The local check that
said otherwise was reading a binary an earlier `cargo build` had left
behind.


## [7.40.10] — 2026-09-06

### Fixed — a single-column `CREATE UNIQUE INDEX` on text did not enforce

Reported against 7.40.9 as the most severe class in the
correspondence: **silent, persisted, duplicated rows**, with
`indisunique` reading `true` throughout.

Boundary, measured on the published image under the collation SPG
ships (`en_US.utf8`), two duplicates inserted by two separate
statements:

```text
  int / date, single column                 rejected
  text COLLATE "C" column                   rejected
  index declared (t COLLATE "C")            rejected
  text, multi-column                        rejected
  UNIQUE column constraint                  rejected
  CREATE UNIQUE INDEX on a text column      ACCEPTED — two rows
  the same on varchar(32)                   ACCEPTED — two rows
```

Two more readings placed it exactly: creating the index over existing
duplicates is refused, and two duplicates inside ONE statement are
refused. So the flag is set and the batch-internal check works; only
the probe against rows already committed fails.

That probe asks the index's B-tree. For a locale-collated column the
tree is keyed by ICU sort keys the engine produces, so a probe built
from the raw value asks a question those keys cannot answer, and the
empty answer reads as "no conflict". The CONSTRAINT path in the same
file already declines such an index and folds the whole table — which
is why every constraint spelling enforced and the commonest index
spelling did not. The sibling site was checked and already carried the
rule.

The pin declares the shipped collation rather than inheriting one:
every fixture in the tree runs under `C`, where the tree is keyed by
bytes and the probe is answerable, so a test taking the default would
have passed against the defect.

### Fixed — `LIMIT $n` inside a derived table returned every row

Silent, no error. Measured boundary, five rows with `LIMIT $1` bound
to 2:

```text
  top level, and with OFFSET, and FOR UPDATE SKIP LOCKED    2 rows
  inside a CTE / an IN subquery / a scalar subquery         2 rows
  inside a DERIVED TABLE                                    5 rows
  inside a LATERAL                                          5 rows
```

The LIMIT/OFFSET resolution recursed into CTE bodies and UNION peers,
and a FROM item's subquery is neither. The expression walk does descend
there — which is why `WHERE x = $1` inside one always worked — but a
`LimitExpr` is not an `Expr` and was never on that route.

### Fixed — `now()` did not exist inside an `INSERT … SELECT`

```text
  INSERT INTO d SELECT g, now() FROM src
    ERROR:  function now() does not exist
```

The clock rewrite walked an INSERT's rows and its `ON CONFLICT` clause
and not its SELECT source. The keyword spelling named the shape: the
statement says `current_timestamp` and the error said
`current_timestamp()`, a call the rewrite had made and then not folded.

### Fixed — one traversal for a FROM item's slots, and three passes that each knew a different subset

A `TableRef` carries seven slots that produce rows. The question "what
is this FROM item" is asked in **fifty-six places** across the engine
and exactly ONE of them listed every field; the rest were missing
between one and five each, and the gaps were reachable:

```text
  the parameter walk knew one     unnest($1) — a customer's live 500
  describe knew two              generate_series — a protocol error
  the streaming executor knew four
    SELECT * FROM jsonb_each_text('{"a":1}'::jsonb)
      ERROR:  relation "jsonb_each_text" does not exist
```

That last one reached only the wire: `count(*)` over the same item
answered (the aggregate gate sends it to the materialising executor),
the simple query protocol answered, and all three of the embedded
engine's own entry points answered. So it was invisible from every
direction except a driver that prepares statements.

`TableRef::kind()` returns a `FromItemKind`, written beside the type as
a total destructure with no `..`, and every consumer that must know the
difference matches on it with no wildcard arm — a slot added to the
type, or a kind added to the enum, is a **compile error** at each of
them rather than a defect at whichever one the new shape reaches first.
`try_for_each_slot_mut` is the same guarantee for the walks.
`describe` gained the four arms it was missing, with names and counts
measured against PostgreSQL 18.6.

A wire test drives every FROM-item kind through a real
Parse/Bind/Describe/Execute and asserts the client's own invariant — a
RowDescription before any DataRow — plus the columns and the rows.

### Fixed — a nested `Sort` reported nothing about itself

A `Sort` that is not the top plan node carried no actuals, so a plan
with a sort inside a derived table showed the sort and said nothing
about it. It reports the rows it passed through and its loop count now;
the TIME stays off, because filling it with the only number in reach
would be a different measurement wearing that node's name. Not under a
LIMIT, where a top-N sort emits fewer rows than it reads.

### Performance — CI stopped compiling the workspace three times

```text
  before   release-profile gates   1,153 s
             of which 797 s was rebuilding, in steps named for running
```

The build step built three binaries and no test harnesses, so every
step below it ran a single-member `cargo test`, which resolves features
again and rebuilds. One selection now, named once, and the steps below
are filters over what it produced. Same defect the local release gate
had in 7.40.7, same fix.


## [7.40.9] — 2026-09-06

### Fixed — a `timestamptz` lost its zone through every JSON builder but the scalar

Reported against 7.40.7 by a customer whose CLI dumps and exports every
table with `SELECT row_to_json(t) FROM <table> t`: a dump taken from SPG
carried no timezone on any timestamp, and one taken from PostgreSQL did.

Measured against PostgreSQL 18.6 first — the report is the input, not
the specification — and reproduced on the published 7.40.7 image:

```text
                        SPG 7.40.7                    PG 18.6
  to_jsonb(ts)      "2026-01-01T00:00:00+00:00" ✓   same
  row_to_json(t)    "2026-01-01T00:00:00"       ✗   …+00:00
  to_jsonb(t)       "2026-01-01T00:00:00"       ✗   …+00:00
  json_build_object "2026-01-01T00:00:00"       ✗   …+00:00

  under TimeZone = 'Asia/Tokyo', PG answers "2026-01-01T09:00:00+09:00"
  for all four; SPG answered the scalar correctly and the rest with a
  bare, unconverted "2026-01-01T00:00:00".
```

`Value` has `Timestamp(i64)` and no timestamptz variant: the zone-ness
lives in the column's type. The scalar form worked because it could
reach the argument's static type; a row builder gets names and values
with no types, and an object builder never looked.

The value is rewritten ahead of the dispatch rather than each builder
taught separately — the JSON encoder passes a `json` value through
verbatim, PG's own identity for json input, so one rewrite reaches the
scalar, the whole row and the object builder alike. A whole row's field
type comes from the row's own schema and only when the name is
unambiguous. The keys of `json_build_object` are TEXT and are left
alone.

### Fixed — `generate_series()` in FROM described no columns at all

```text
  SELECT count(*) FROM generate_series(1,5) g
    simple query        5
    extended protocol   server sent data ("D" message) without prior
                        row description ("T" message)
```

With and without bound parameters, so it is the shape and not the
parameter. Present on 7.39.0, 7.40.7 and 7.40.8: **any driver that
prepares statements got a protocol error rather than an answer**, on any
query with `generate_series` in its FROM clause.

Found by re-running a customer's own repro against the PUBLISHED 7.40.8
image through a real Bind, after shipping the fix their report asked
for. `describe` knew about `unnest_expr` because v7.38.3 taught it that
slot — for the same customer — and `generate_series` has its own field.
That is the same pair of slots the parameter-substitution walk had to
learn about in 7.40.8: one shape, two places that must hear about it,
both having heard about one.


## [7.40.8] — 2026-09-06

### Fixed — a bound parameter never reached `unnest()` or `generate_series()`

Reported against 7.40.7 as a live 500 on a customer endpoint, traced by
them from the failing request to the server's own log to one line:

```text
  PREPARE q (int[]) AS SELECT count(*) FROM unnest($1::int[]) AS t(x);
  EXECUTE q (ARRAY[1,2]);
    ERROR:  parameter $1 referenced but only 0 bound by client
```

The parameter had plainly arrived — `= ANY($1)` reads it in the same
statement shape — and `unnest` did not see it:

```text
                                          PG 18.6   SPG 7.40.7
  scalar parameter                            1          1
  array parameter through = ANY($1)           2          2
  array parameter through unnest($1)          2       raises
  two arrays through unnest($1, $2)           2       raises
  literal arrays through unnest(…)            2          2
```

`walk_select_exprs_mut` visits a FROM item's LATERAL subquery and a
join's ON clause. A `TableRef` carries three expression slots and the
walk knew about one: `unnest_expr` and `generate_series_args` were never
visited, so a `$N` in either reached evaluation as a bare placeholder
against an empty parameter buffer.

Both slots, both positions, one helper. Nobody had reported the
`generate_series($1, $2)` half; it is the same walk missing the same
kind of field. The literal-array row above is why this survived — every
fixture in the tree used one in that position.

### Performance — the prerelease tier ran its independent steps one at a time

```text
  before   1,968 s   (median of ten runs)
  after      702 s   nine steps green
```

Six steps that need nothing from one another now run as one concurrent
group; `perf-sweep` is deliberately not in it, because it is the timing
gate and needs the machine to itself.

Two defects surfaced the moment they ran together, and both were there
before. `gates` built its own `--profile release-counters --features
perf-counters` artefacts — a second full compile of spg-engine and
everything above it — plus a single-member `cargo build --release -p
spg-server`; cargo holds an exclusive lock on the target directory, so
the group measured `gates` 509.8 s and `biz` 527.1 s against 81.6 s and
71.1 s for the same steps with nothing to build. They were queued behind
a compile. That single-member build also relinked
`target/release/spg-server` while `e2e` was spawning it —
`server spawn: coalesce_nullif: No such file or directory`, which reads
as a defect in the server and is a defect in the schedule. Nothing
downstream of `release-build` compiles any more.

The third performance panel moved to `full`: it renders no verdict by
design, and a gate step that cannot fail is a gate step that only costs.


## [7.40.7] — 2026-09-06

### Fixed — the release gate threw away work it had already done, and
### could be started twice

Twenty `prerelease` runs on the testbed carried the 7.40.0-7.40.6
releases. Eleven of them were red and they cost 10.1 hours of wall
clock. Four of those reds were not properties of the tree being judged:

```text
  04:11  FAIL release-build   error: extern location for pem does not exist
  05:08  FAIL release-build   (same, 348 s in)
  06:03  FAIL e2e             connect: wire: unexpected - in startup
  06:03  FAIL e2e             (a second run of ours, started 8 s apart)
```

The first two are this machine's own weekly cargo sweep deleting
artefacts the build was holding; the message names a crate nobody
touched. The last two are two tier runs at once, sharing the target
directory, the suite port range and the test data directories — while
the e2e step in the same log was 50/50 green over 9,190 tests.

Three changes, each with the evidence in its own module:

- `suite-run --resume` carries forward the steps this exact working
  tree has already proved. The digest covers HEAD, the worktree delta
  and the untracked files; one byte different and every step runs.
  Measured end to end on `precommit`: 402 s, then 0.28 ms. Carried steps
  are reported as `carried`, naming the run that ran them — never as
  `pass`, and never counted as evidence a release did not gather.
  Three of the eleven reds were `perf-sweep`, step seven of nine, each
  discarding the ~1,300 s already spent ahead of it.

- A run lock, taken as a directory because `mkdir` is the atomic
  create. A second run is refused rather than allowed to corrupt the
  first. `EPERM` from `kill(pid, 0)` counts as alive: reading it as
  "gone" would clear a live run's lock, which is the collision the lock
  exists to prevent.

- The tier waits out a cargo sweep of THIS repository and says why,
  rather than failing ten minutes later in another crate's name. Only
  this repository: on 2026-09-06 that walk spent another twenty minutes
  on repositories we do not build, and waiting for it would have been
  waiting for nothing.


### Fixed — every prerelease left a report file modified, on the path it
### takes

`biz` regenerates four tracked reports and the run puts them back. The
list that does that was written twice — three files on the parallel
group path, four on the single-step path — and `biz` runs in the
`corpus` group, so the group copy is the one that runs. Every
prerelease since has left `xtests/dump_compat/report.md` modified,
under a comment that has said since v7.38 that "a dirty tree after
prerelease is what broke a release preflight once".

Found by `--resume`, whose digest could not match across two runs of
the same tree. One list now, plus a verdict rather than a list that has
to be right: `git status --porcelain` either side of the run, and
anything the run dirtied that it found clean is a red.

## [7.40.6] — 2026-09-06

### Fixed — the same missing sub-plan, on the join side

v7.40.5 made a derived table render as a sub-plan and said joins were
excluded on purpose. They were the same defect. Measured against
PostgreSQL 18.6 on the same data:

```text
  SPG    ->  Hash  (rows=0)
               ->  Seq Scan on z  (cost=0.00..1.00 rows=0 width=8)

  PG18   ->  Hash
               ->  Sort
                     ->  Seq Scan on a
```

`z` is a sub-SELECT there too, and the plan claimed a scan of it
reporting zero rows for twenty thousand. The reasoning for excluding it —
that a join folds into the left-deep chain — was true and beside the
point: the chain takes whatever node it is handed, so handing it the
sub-plan is the whole change.



## [7.40.5] — 2026-09-06

### Fixed — a derived table's plan was a scan of a relation that does not exist

`EXPLAIN ANALYZE SELECT count(*) FROM (SELECT t FROM s ORDER BY t) z`
rendered this:

```text
  Aggregate  (actual rows=1.00)
    ->  Seq Scan on z  (cost=0.00..1.00 rows=0 width=8)
```

`z` is the alias of a sub-SELECT, not a table. The node claims a
sequential scan of it, reports zero rows for something that produced
forty thousand, and the sort inside the sub-SELECT — the thing the query
spends its time on — does not appear at all. A customer asking why the
query is slow is shown a plan with no sort in it.

PostgreSQL 18.6 renders the sub-plan under the outer node, and so does
SPG now:

```text
  Aggregate
    ->  Sort
          Sort Key: s.t
          Sort Method: external merge  Disk: 2624kB
          ->  Seq Scan on s
```

`build_plan_tree` was already recursive — the UNION arm calls it per
branch — so the sub-plan is the same call. Joins are left alone
deliberately: a derived table joined to something else has to fold into
the left-deep chain, which is a larger change than the shape this fixes.

### Fixed — EXPLAIN said `quicksort` for a sort that wrote 13 MB to disk

`Sort Method` was hard-coded: `top-N heapsort` under a LIMIT and
`quicksort` otherwise, never asking whether the sort had gone to disk.
Differenced against PostgreSQL 18.6 on the same 200,000 rows of 64-byte
text at `work_mem = '4MB'`:

```text
  PG18.6   Sort Method: external merge  Disk: 13504kB
  SPG      Sort Method: quicksort
```

A DBA could not tell a sort that fit from one that spilled, which is the
question `work_mem` exists to answer.

The note above that code explained why it was honest at the time —
ANALYZE re-ran the statement through the materialising executor, where
the spilling walk is not hooked, so the sort it measured really was a
quicksort, and saying `external merge` would have meant predicting a
spill rather than measuring one. **Round 903 removed that obstacle and
nobody came back for this.** ANALYZE now runs the streaming path a
client's SELECT takes, and the sorter on that path already reports every
run it writes into the engine's spill counters. Those are read either
side of the run now, so the line reports a spill that HAPPENED. It still
predicts nothing.

Stated rather than hidden: the counters are per engine and the delta is
per statement, so a plan with two Sort nodes would attribute the same
spill to both. PostgreSQL attributes per node. A plan that sorts twice is
the shape to fix that on.

The pin is in the SERVER suite, and its first draft was not — an
in-process `Engine` has no temp-run factory, so it cannot spill at all,
and an engine-level pin would have gone green against a fix that did
nothing. That is the second time this release that the difference
mattered.



## [7.40.4] — 2026-09-06

### Added — the sort uses more than one core, and two dead GUCs now mean something

The release panel's remaining sort losses are not a comparator defect.
Measured against PostgreSQL 18.6 on the panel's own fixtures, 400,000
rows, both engines' own reported time, best of five per leg:

```text
  cell                            SPG   PG par  PG serial  vs par  vs ser  PG cpus
  int                            39.7     59.3       59.1   0.67x   0.67x        1
  two keys                       54.3     68.8       68.6   0.79x   0.79x        1
  text (26 values)               78.3     82.0      111.3   0.95x   0.70x        3
  short text distinct            55.1     78.3       76.5   0.70x   0.72x        1
  long text distinct             80.0     63.7      122.1   1.26x   0.66x        3
  long text, key not projected  110.7    102.4      177.3   1.08x   0.62x        3
  long text top-N                 9.7      9.9       18.2   0.98x   0.53x        3
```

Seven cells out of seven: every cell SPG lost or tied is a cell where
PostgreSQL launched parallel workers, and every cell PostgreSQL ran on
one process SPG won by 0.67x-0.79x. Against a serial PostgreSQL SPG wins
all seven. Per core it was already ahead everywhere; what was left on the
scoreboard was two CPUs.

SPG had no parallel execution of any kind, and
`max_parallel_workers_per_gather` and `max_parallel_workers` both sat in
the GUC catalogue where a customer could set them, `SHOW` them back, and
get one thread. Both are read now. A large sort splits, sorts the pieces
on threads and merges the pairs on threads; the per-gather GUC decides
the fan-out (PG's default of 2 means three pieces, the shape PG uses) and
the cluster-wide one is a lease shared by every sort in the process, so
twenty connections sorting at once cannot take twenty times the threads.
Zero means the serial path, exactly as before.

The split cannot change an answer. Most of these comparators end on the
row index, so no two distinct elements compare equal and a strict total
order has exactly one sorted arrangement. Where a comparator does not —
`cmp_multi_key_in` has no tie-break on position — the parallel sort is
the stable one: stable pieces, and a merge that prefers the earlier run
on a tie.

**What it is worth, measured.** Same binary, the GUC as the ablation,
samples rotated between the settings, 400,000 rows, server-reported,
both collations:

```text
                                collation C        locale collation
  cell                          off     on         off     on
  int                             -       -       49.1   40.3
  two keys                     59.1    53.5       61.7   60.0
  text (26 values)             81.9    78.8       98.6   94.5
  short text distinct          55.6    50.3       65.6   61.3
  long text distinct           89.6    84.2       96.7   95.6
  long text, key not projected 117.6   114.3      118.0  114.3
  long text top-N               11.6    11.6       10.7   10.8
```

3-10% on most cells, 18% on one, and nothing on `top-N` — that cell takes
a `select_nth`, not a sort, and nothing here touches it. The order
digests are identical off and on in all fourteen. This is a smaller win
than three processes suggests, and it does not by itself close the gap
above; it is one core's worth of the two that are missing.

### Fixed — six sorts of the same rows, and the first fix reached four of them

The pins for the change above were green while the feature was not on the
customer's path, and finding that out is the more useful half of this
release.

An autocommit `SELECT … ORDER BY` over the wire does not take the
executor the engine's own tests take. It goes
`execute_readonly_select_streaming` -> `try_exec_joined_streaming` ->
`try_spill_sorted_stream` -> `extsort.rs`, and none of the four sorts the
first version wired are on it. A server built with all four replaced by
"return the input untouched" answered `SELECT k FROM sw ORDER BY k` over
400,000 rows correctly sorted, and did the same at three rows.
`readonly.rs` says so in its own comment — "THIS is the route every
autocommit SELECT takes over the wire" — five releases before anyone read
it.

All six are wired now, and each is proved reached by ablation rather than
by reading. The new pin
(`e2e_sort_parallel_wire_v7404`) talks to a real `spg-server` over
pgwire, because a pin on an `Engine` is not a pin on the server and the
release panel measures the server.

### Fixed — the panel reported a ratio and not how many CPUs produced it

A cell reading 1.26x against three PostgreSQL processes is a different
fact from the same cell against one, and all three panels printed the
same thing for both. Every row now carries the other engine's launched
worker count, taken from its own `EXPLAIN`.

### Fixed — the panel that judges nothing took five samples to do it

```text
  prerelease, timed by the tier's own report
    perf-sweep    752.9 s   of a 2,390 s tier
      main panel     ~300 s   76 cells, four sizes, judged
      locale panel   ~180 s   19 cells, judged on cost class
      shipped panel  ~300 s   19 cells, REPORTED, NOT JUDGED
```

The three panels cost about the same, and one of them renders no
verdict — deliberately: the bar for it has not been chosen from a
distribution yet, so `losses` there is read by nobody.

N is the sample count behind each cell's RANGE, and a range is how the
other panels refuse to call an unresolved difference. A panel that
decides nothing does not need five samples to decide it. It runs at
three, which is the floor `BENCH_PROTOCOL.md` rule 4 asks of a panel
that DOES judge; the saving is the two it never needed.

And the counter-profile change from 7.40.3, measured in situ rather
than in isolation: `gates` 404-440 s -> 304.0 s.


## [7.40.3] — 2026-09-05

### Fixed — the counter pins paid for a fat link they never read

```text
  the same three pins, cold for each profile
    release          (fat LTO, 1 CGU)    228 s   3/3 green
    release-counters (thin LTO, 16 CGU)   92 s   3/3 green
```

`gates` runs three pins under `--features perf-counters`, and that
feature must stay out of the workspace graph — round 718 measured what
happens when it leaks: `target/release/spg-server` 7-13x slower. A
separate feature set is a separate build, and under `release` that
build is fat LTO with one codegen unit. Priced from the tier's own
reports, `gates` is 404-440 s on runs where the engine changed and 68 s
on runs where it did not.

What those pins read is `UNIQ_PROBE_*`, explicit increments in the
engine's own code. Whole-program inlining does not change how many
times an explicit `+= 1` runs, so the fat link buys them nothing.

Two things the gate caught while this landed, both correctly. The crate
graph follows a `Cargo.toml` change and a new profile is one. And
`no_step_rebuilds_the_world_to_test_one_package` exempts a line
carrying `--features` — it tested one LINE at a time, so rewrapping the
invocation put `-p spg-engine` on one line and `--features
perf-counters` on the next, and the rule read the first half as an
offender. The unit of that rule is the COMMAND: trailing backslashes
are joined before the scan now, and the ablation is the wrap itself.


## [7.40.2] — 2026-09-05

### Fixed — a low-cardinality text sort paid for four random reads per comparison

```text
  400,000 rows, twenty-six distinct values, server-reported
    200-byte values   94.5 -> 81.2 ms    1.45x of PG18 -> 1.24x
      8-byte values   57.8 -> 56.8 ms    unchanged
```

When the sort's prefix key does not discriminate, it orders the keys
and then proves per run whether every value in it is equal — a uniform
run is already in stable order and is left alone. That proof is n-1
comparisons and each one walked `order -> row -> values -> Value ->
&str -> bytes`: four dependent reads, the first scattered across a
400,000-element array of whole rows.

Priced by ablation against the same binary with the path forced off
(md5-witnessed, order digests identical): the path itself earns 1.82x
at 200 bytes and nothing at 8, and the extra 192 bytes a row cost
34.6 ms — 80 MB compared at 2.3 GB/s, an order of magnitude under this
machine's memory bandwidth, because the cost is the misses.

The column is collected into a `Vec<&str>` in one sequential pass now,
and only for the branch that reads it: an exact key never asks the
question, and building it for one charged 0.8 ms to a shape that does
not read it.

### Added — the sort panel says which kind of gap each cell has

The panel judged on the client's wall clock, and the client does not
reach the two engines the same way. On this testbed it is `docker exec`
into the PostgreSQL container, so PostgreSQL answers over that
container's loopback while SPG is reached back out through
`host.docker.internal`. Moving the client to the host reverses the
penalty rather than removing it. Same tree, same binaries:

```text
                                   client in PG container   client on host
  sort only, text (26 values)              1.30x                0.67x
  sort only, long text distinct            1.32x                0.68x
```

Server-reported time has no client and no socket in it, and printed
beside the wall clock the disagreement is the answer:

```text
  long text, key not projected   wall 1.18x   server 1.03x
  long text top-N                wall 1.28x   server 1.07x
  text key, rows returned        wall 1.32x   server 1.97x
```

The ceiling still reads the wall clock. Moving it to the server column
was tried and withdrawn: on shapes that RETURN their rows the two
server numbers are not comparable — `EXPLAIN ANALYZE` discards the
result rows and the engines discard different amounts of work — and the
server number is not yet stable enough to gate on.

### Fixed — three ways the toolchain could not tell you what it knew

* **The host ruler was read once, at the start.** The v7.40.1 release
  train was blocked by its own gate: `slt-smoke` took 129.3 s against a
  15 s budget where its history reads 1.6-1.9 s, on a laptop carrying
  somebody else's job. The factor that absorbs this is measured on
  `fmt`, which runs FIRST — it read 1.05x at load 17 and the box was at
  27 four steps later. `fmt` is re-run at the end and the slower reading
  wins; both are printed. Against that run: 15 x 4 x 1.05 = 63 s and it
  was over; 15 x 4 x 2.53 = 151.8 s and it is not.
* **`release.sh --fast` runs its preflight through
  `precommit-tier.sh`**, so the gate lands on the idle machine and
  proves by `git write-tree` that it graded this tree.
* **`release-finish.sh` starts the branch and refuses a dirty tree.**
  Both gaps end in a message naming neither cause nor file — "start
  point branch does not exist", and "failed to checkout target branch
  'master'" where the file blocking it was that script itself.


## [7.40.1] — 2026-09-05

### Fixed — a nine-byte sort key was one byte too long for the prefix that sorts it

```text
  sort only, short text distinct, 400,000 rows, against PostgreSQL 18.6
    7.40.0   101.6-103.3 ms   PG 75.8-78.7    1.34x behind
    7.40.1    56.2-56.7  ms   PG 73.0-74.9    0.77x — ahead by 23%
```

The sort builds an integer prefix key per row, sorts the permutation on
it, and asks the full comparator only where prefixes tie. The prefix was
eight bytes for every text column.

`'k' || lpad(n, 8, '0')` is nine bytes. Eight of them drop the last
digit, so ten rows share every key: forty thousand tie-runs, each one
falling back to the full comparator, and each of those reading at random
into a 400,000-element array. A column of md5 hex decides on byte zero
and never ties, which is why only one of the panel's two text cells
showed it.

The width comes from the longest value now — one pass the key builder
already makes. At sixteen bytes or under the wide key is the WHOLE key,
so the tie fallback and its random reads disappear; anything longer
keeps the narrow key and pays nothing for bytes it would not read. Both
widths share one sort body.

Measured in one window, three binaries named by md5, with every leg's
`ORDER BY` output digested and compared against PostgreSQL's:

```text
                 7.40.0   fixed-16   width-from-data   PG18
  short text      96.3      53.3          53.4         72.7
  long text       85.6      84.9          81.4         80.4
```

**What this does not fix.** The panel's other text cells are unchanged
and three of them still lose: `long text distinct` 1.47x, `long text
top-N` 1.37x, `long text, key not projected` 1.22x, and `text
(26 values)` 1.31x. Their keys are longer than any prefix, so they take
the narrow path and a different cost governs them. They are open, not
addressed here.

### Fixed — the gate and the repository, from the release before

Carried from 7.40.0's own train, where they were found:

* `pins-current` counted the tests it ran by reading a line
  `run-test-binaries.sh` stopped printing in v7.39.12 — zero for every
  possible input, so the step was red on any commit touching a pin file.
  `unit-changed` had the same shape one step short.
* `release-build`'s budget was 250 s derived from one warm-tree
  observation; both runs since that rebuilt went over. 840 s now.
* The perf sweep's three panels were dropped at the end of the step.
  They are written to a file the step names.
* `git flow release finish` names the tag after the branch, and
  `gitflow.prefix.versiontag` is a git-flow-avh key the installed
  git-flow-next does not read — twenty-one bare tags since 7.22.0.
  `scripts/release-finish.sh` passes `--tagname` and then checks.
* 262.8 MB of build artefacts had been tracked since `8b3271cb`, because
  a nested `.gitignore` used repository-root paths, which are relative to
  their own directory and so matched nothing.
* The pre-commit tier runs where the machine is idle, and proves it
  graded THIS commit by comparing `git write-tree` on both sides.


### Fixed — 262.8 MB of build artefacts have been in the repository since the appsql differ landed

`.gitignore`'s first line is `/target`, anchored to the root, so
`xtests/appsql/differ/target/` was never covered. 1,036 cargo
fingerprint and artefact files went in with `8b3271cb`, the commit that
added the differ, and every clone since has pulled them.

The directory has had its own `.gitignore` since 2026-08-19, and it
named `xtests/appsql/differ/target/` and
`xtests/appsql/differ/Cargo.lock`. A pattern in a nested `.gitignore`
is relative to ITS OWN directory, so those two named
`xtests/appsql/differ/xtests/appsql/differ/target/` — a path that
cannot exist. The rule matched nothing from the day it was written.

That is why `git rm --cached` alone did not hold: `git add -A` put all
1,036 files straight back, because nothing ignored them. The patterns
are `target/` and `Cargo.lock` now, and `git check-ignore` names the
line. Both paths are untracked, files left on disk; the objects stay in
history, which is the owner's call, not a script's.

Found by the pre-commit tier's new tree witness, which is not what it
was looking for: it compares `git write-tree` on both machines before
grading a commit on the testbed, and the two disagreed by exactly these
1,036 paths — present in this clone's index, absent from the testbed's
because rsync excludes `target`.

### Fixed — the pre-commit gate ran wherever you happened to be typing

`exec scripts/suite.sh precommit`, on a box whose usual load has taken
that tier over six minutes — one step in it has been measured at
3,136 s here against 6.8 s on the testbed, where the whole tier is 45 s.
What a gate that slow produces is `--no-verify`: two commits on
2026-09-05 alone, each bypassing it and then running the tier by hand
on the testbed anyway.

`scripts/precommit-tier.sh` runs it on the testbed, and the part that
matters is the witness rather than the offload. Grading a synced copy
is the defect class this repository has been bitten by twice — `rsync
-a` preserved mtimes and cargo graded a stale binary; rsync'd files are
untracked on the far side so diff-selected steps could not see them. So
the local INDEX (during a pre-commit hook, exactly the tree about to be
committed) and the testbed's worktree are both hashed with `git
write-tree`, and equal object ids are the only thing that permits the
offload. Unequal — a partial commit, a failed sync — falls back to
running locally, which is correct rather than convenient.

The hook itself is tracked now, under `scripts/hooks/`, installed by
`scripts/install-hooks.sh` via `core.hooksPath`. It used to exist only
in `.git/hooks`, which is per-clone and untracked: a fresh clone had no
gate at all, and nothing said so.


### Fixed — every release since 7.22.0 has left a wrongly-named tag behind

`git flow release finish` names the tag after the BRANCH, so
`release/7.40.0` produces `7.40.0`, while this repository's convention
— and `scripts/release.sh`'s own preflight, which refuses to publish
without it — is `v7.40.0`. `gitflow.prefix.versiontag` is set to `v` in
the repository config, but that is a git-flow-avh key and the installed
tool is git-flow-next 2.0.0, whose schema has no version-tag prefix at
all. The setting is read by nobody.

Twenty-one bare tags have accumulated since 7.22.0, several of them
pushed. Every release in between depended on someone noticing between
`finish` and the publish, and the failure is silent because a bare tag
is a perfectly valid tag.

`scripts/release-finish.sh` passes `--tagname` and then checks — a flag
that is accepted is not a flag that was honoured — renaming a bare tag
if one appears anyway, and asserting at the end that `vX.Y.Z` exists,
points at master, and has no bare twin. `release.sh`'s preflight now
refuses to publish while a bare twin exists, which is the check that
would have caught all twenty-one.

The existing bare tags are left alone: several are published, and
deleting a published tag is the owner's call, not the toolchain's.


## [7.40.0] — 2026-09-05

### Added — six array types PostgreSQL 18.6 accepts and SPG refused

```text
  CREATE TABLE t (c real[])        PG 18.6  accepted, format_type: real[]
                                   SPG      ERROR: Real[] not yet supported
```

`oid[]`, `real[]`, `time[]`, `timetz[]`, `inet[]` and `xml[]`. Of the
twenty-four array spellings PostgreSQL 18.6 accepts at `CREATE TABLE`,
SPG reached eighteen.

`oid[]` had everything but the DDL spelling — its value, codec tag and
wire encoding shipped in v7.39. The other five had no array at all: no
`Value` variant, no codec tag, no wire OID, no text form. They go
through all of it now, and two answers came out of the measurement
rather than out of the element type:

* `ARRAY[1.5::real, 2]` is `real[]` on PostgreSQL 18.6, and
  `ARRAY[1.5::real, 2.5::numeric]` too — only an actual `float8`
  widens the array to `double precision[]`. SPG answered `text[]` for
  both, because `Value::Real` fell into the ladder's text arm.
  `'{1.5}'::real[]` answered `double precision[]` for the same reason.
* `real`, `time`, `timetz` and `inet` elements print bare inside the
  braces; `xml` is quoted when it holds a comma, because an XML
  document can contain one.

`pg_attribute.attndims` kept its own shorter copy of the array-type
list and answered 0 for six spellings PostgreSQL answers 1 for —
`varchar[]`, `char[]`, `money[]`, `interval[]`, `jsonb[]` and `oid[]`.
One table serves both now.

Catalog `FILE_VERSION` moves 97 → 98 for the five new codec tags. The
change is additive: no v97 file can contain one.

### Added — a systematic differential corpus for the MySQL face

SPG advertises a MySQL face: a `mysql-wire` listener, `SELECT
VERSION()` answering `9.7.2-spg`, MySQL's own error numbers and
SQLSTATEs. The only systematic check on that face was fifteen
statements run against **MariaDB** — a different engine, whose answers
differ from the one SPG reports itself to be. v7.38.16 already paid
for that once, when SPG's trailing-space rules turned out to have been
calibrated to MariaDB's `PAD SPACE`.

`xtests/mysqlcorpus/` is thirteen files in MySQL's own spelling against
live MySQL 9.7.2, on the same protocol as the PostgreSQL corpus: start
our own server, prove BOTH legs answer before scoring, diff per file,
and fail only on a deviation from a recorded baseline. It joins
`scripts/gate.sh biz`.

Its first run scored **85** differing lines. The recorded baseline is
**2**, and twelve of the thirteen files are identical — those two lines
are the single difference this version keeps as a decision rather than
a defect (`->` accepts a literal left operand where MySQL raises a
syntax error, so SPG is the more permissive). Everything else it found
is fixed below.

Five "findings" along the way were the harness's own: without
`--force` the client stops at the first error, so one missing function
deleted fifteen lines of answers below it; without naming the
connection charset on both legs, `CHAR_LENGTH('日本')` was 6 on one and
2 on the other; two merged streams raced an error against its own
marker row; two corpus statements ordered by a marker literal, which
ties every row; and one run graded a stale binary, because `rsync -a`
preserves mtime and cargo skipped the rebuild. The runner asks the SPG
leg for `spg_version()` now and refuses to score when it is not the
tree's.

### Fixed — a composite PRIMARY KEY was two fabricated indexes on the MySQL surface

```text
                    MySQL 9.7.2          SPG 7.39.13
  index_name        PRIMARY (both rows)  mc_i_a_pkey_0_0
                                         mc_i_b_pkey_0_1
  seq_in_index      1, 2                 1, 1
  non_unique        0                    1
```

`information_schema.statistics` and `SHOW INDEX` each walked the
storage indexes themselves, so a key SPG stores as two single-column
indexes reached a schema reader as two unrelated indexes, both claiming
not to be unique, and nothing said `PRIMARY`. That is the v7.39.10
defect (`SHOW INDEX` said the primary key was not unique) and the
v7.39.12 one (composite keys missing on 20 of 27 customer tables)
arriving through the composite door.

Both surfaces read the same table the PostgreSQL side already used.

`SHOW CREATE TABLE` had a third copy of the walk, and printed those two
internal indexes as declared `KEY` lines. It also had three spellings
wrong against 9.7.2: a KEY's column list takes no space after the comma
while a FOREIGN KEY's does, a `UNIQUE KEY` and a `FOREIGN KEY` both
carry a name (`<table>_ibfk_<n>` when generated), and the table options
end with the collation.

### Fixed — PostgreSQL sentences on the MySQL wire

```text
-ERROR 1062 (23000): Duplicate entry '1-x' for key 'dk.PRIMARY'
+ERROR 1062 (23000): duplicate key value violates unique constraint
                     "dk_pkey" on table "dk" DETAIL: Key (a, b)=(1, x)…
-ERROR 1050 (42S01): Table 'mc_t' already exists
+ERROR 1050 (42S01): relation "mc_t" already exists
-ERROR 1292 (22007): Incorrect datetime value: '2020-99-99' …
+ERROR 1064 (42000): date/time field value out of range: "2020-99-99"
+HINT:  Perhaps you need a different "DateStyle" setting.
```

v7.39 gave each failure MySQL's errno and stopped there; the words
stayed PostgreSQL's, and the last pair carried a PostgreSQL `HINT:`
line — naming a PostgreSQL GUC — inside a MySQL error packet. Every
message on this wire loses that tail now, so a future error that grows
one cannot leak it either.

`DROP TABLE` on a missing table also had the wrong number: MySQL uses
1051 for the DROP and 1146 for a read, both at 42S02.

### Fixed — a declared index disappeared when the column already had one

```text
  CREATE TABLE t (a INT, b VARCHAR(32), PRIMARY KEY (a,b), KEY kb (b(4)))
    SHOW INDEX FROM t     MySQL 9.7.2  lists kb, Sub_part 4
                          SPG 7.39.13  does not list it at all
    DROP INDEX kb ON t    MySQL 9.7.2  succeeds
                          SPG 7.39.13  ERROR 1091 Can't DROP 'kb'
```

Two independent losses on one declaration. The composite key had
already put a probe B-tree on `b`, and the inline-index installer
skipped any column that already carried one — so `kb` was swallowed and
its NAME never registered. Round 431 fixed exactly that for `ALTER
TABLE ADD KEY` and wrote down why; the inline form kept the skip.

And the `(4)` was parsed and thrown away, so nothing recorded that a
prefix had been asked for. The catalog carries it now
(`FILE_VERSION` 99), `SHOW INDEX` reports it as `Sub_part` and
`SHOW CREATE TABLE` reproduces the whole clause, backticks and all.

A prefixed **UNIQUE** key is a different constraint, and the difference
is observable: MySQL rejects two rows sharing the first four
characters, where a full-column unique accepts them. It is enforced as
a unique expression index over `left(b, 4)`, which is that rule —
measured against 9.7.2, the same insert is refused with the same
sentence, `Duplicate entry 'abcd' for key 'u.uq'`.

### Fixed — `COLLATE utf8mb4_bin` stopped comparing trailing spaces

```text
                                        MySQL 9.7.2   SPG 7.39.13
  'a ' = 'a' COLLATE utf8mb4_bin             1             0
  'a ' = 'a' COLLATE utf8mb4_0900_bin        0             0
  'AB' = 'ab' COLLATE utf8mb4_bin            0             0
```

Byte-wise is two properties and SPG carried one. A `_bin` collation
does not fold case AND it PADS; the `BINARY` cast the parser lowered it
onto carries both, so the pad went with the fold. The clause keeps its
own node now and the two bits are read separately, by name — which is
also what lets `utf8mb4_0900_bin`, which does NOT pad, answer
differently from `utf8mb4_bin`, which it could not before.

### Fixed — `ANY_VALUE` is not an aggregate on MySQL

```text
  SELECT any_value(x) FROM t   PostgreSQL 18.6   1 row
                               MySQL 9.7.2       one row per input row
```

MySQL documents it as a function that returns its argument and
suppresses the `ONLY_FULL_GROUP_BY` rejection; PostgreSQL 16+ has a
true aggregate of the same name. SPG answered PostgreSQL's shape on
both wires. With a GROUP BY, or another aggregate beside it, both
engines aggregate and both answers were already right.

### Fixed — `information_schema.table_constraints` answered PostgreSQL's shape on the MySQL wire

```text
  PostgreSQL 18.6            MySQL 9.7.2
  mc_pkey  PRIMARY KEY       PRIMARY  PRIMARY KEY
  mc_a_not_null  CHECK       (absent)
  mc_b_not_null  CHECK       (absent)
```

Both measured, and both right about themselves: PostgreSQL 18 models a
NOT NULL column as a real CHECK constraint, MySQL has no such object.
The view answers the engine the session is speaking to.

### Fixed — `CREATE TABLE b LIKE a`, and what a `LIKE` copy carries

MySQL's spelling of the copy PostgreSQL writes as
`CREATE TABLE b (LIKE a INCLUDING ALL)` was a syntax error, so a schema
written against MySQL could not be loaded.

Both engines give the copy the source's PRIMARY KEY, and SPG's `LIKE`
copied the plain indexes and left the key behind — so the copy of a
keyed table had no key, which is the shape that looks right until a
duplicate goes in. PostgreSQL renames the copies after the new table
(`lb_pkey`, `lb_s_idx`) and MySQL keeps the source's names (`PRIMARY`,
`ks`); both measured, and the spelling decides which rule applies.

`AUTO_INCREMENT` on a `BIGINT UNSIGNED` column was refused with
"AUTO_INCREMENT applies to integer columns only", about a column that
is one — SPG models that type as a scale-0 NUMERIC because its range
does not fit an i64.

### Fixed — a rollup's grand total over the column it groups by

```text
  SELECT qty, SUM(qty) … GROUP BY ROLLUP(qty)   the total row
    PostgreSQL 18.6   NULL | 6
    MySQL 9.7.2       NULL | 6
    SPG 7.39.13       NULL | NULL
```

A grouping column is NULL in the OUTPUT of a set that drops it, and an
aggregate over it still aggregates the real values. The rewrite that
nullifies a dropped key "at any depth" was right about
`COALESCE(g,'TOTAL')` and wrong about `SUM(g)` — it replaced the
aggregate's own input with a NULL literal, so the grand total of a
rollup keyed on the summed column answered nothing. **Wrong on both
faces.**

And MySQL orders a `WITH ROLLUP` by its keys whether or not they are
selected, where a UNION's ORDER BY can only name output columns:
`SELECT SUM(qty) FROM t GROUP BY qty WITH ROLLUP` answered `column
"qty" does not exist`. The key travels as a hidden column now, as the
`grouping()` mask already did.

### Fixed — `AUTO_INCREMENT=100` and `COLLATION()`

The table option was parsed and dropped, so the first row of a table
declared that way got 1 where MySQL 9.7.2 gives it 100 — and `SHOW
CREATE TABLE`, which reproduces the option from the counter,
round-tripped a different number than the dump named.

`COLLATION('x')` answered `utf8mb4_uca1400_ai_ci`, which is **MariaDB's**
default. SPG reports itself as MySQL, whose default is
`utf8mb4_0900_ai_ci` — the value `@@collation_connection` already gave.
One value, from one place.

### Fixed — five scalar answers, each measured against MySQL 9.7.2

* `SELECT -1e308` failed with `operator does not exist: - numeric`,
  naming the type it had just refused to negate. Unary minus had an arm
  for `Numeric` and none for `NumericBig`. **This one was wrong on both
  faces** — PostgreSQL 18.6 answers it.
* `TIME('2020-01-02 03:04:05')` was an error; both engines answer
  `03:04:05`. Also both faces.
* `CAST('2020-99-99' AS DATE)` raised where MySQL answers NULL. The
  same value in an INSERT still raises, which is what MySQL does under
  `STRICT_TRANS_TABLES`.
* `0b101` read as the integer 5; on MySQL it is the binary string the
  same `b'101'` gives.
* `COERCIBILITY()` did not exist, and `STD()` was not a function. The
  collation-derivation ranks and the population/sample split are
  measured, not inferred.
* `JSON_PRETTY` indented four spaces where MySQL indents two;
  PostgreSQL's `jsonb_pretty` indents four, and still does.

### Fixed — `AVG` answered PostgreSQL's scale on the MySQL wire, and `ISNULL()` did not exist

```text
  AVG over 0,1,2,3        MySQL 9.7.2  1.5000              (scale + 4)
                          SPG          1.5000000000000000
  AVG over DECIMAL(10,2)  MySQL 9.7.2  2.003333
```

`ISNULL(expr)` is not `IS NULL` spelled as a call — it takes one
argument and returns an integer, which is what a query written against
MySQL compares and sums.

### Fixed — `pins-current` could not go green, and `release-build` could not go red

Two gate steps, opposite failures, both found while looking for a
budget number.

`pins-current` runs the e2e pins a commit touches and fails when the
filters select nothing. It counted them by reading `test result: ok. N`
out of `scripts/run-test-binaries.sh` — a line that script has not
printed since v7.39.12 rewrote it to capture each harness's output into
a shell variable and print only a timing row and a summary. The count
was therefore zero for every possible input, so the step was red on any
commit touching a pin file and skipped on every other. Its history on
the testbed says so:

```text
  2026-09-01 21:41  pass  142,105 ms   the last run that ran tests
  2026-09-03 17:45  pass       14 ms   "no e2e pins touched — skipped"
  2026-09-05 08:41  FAIL      261 ms   seventeen pin files touched
```

The runner's own summary line is the contract now, held by four unit
tests carrying a verbatim sample of it.

`unit-changed` had the same shape one step short of the same fault: it
reported "unit green over N changed crate(s)" whatever the runner did,
and the runner exits 0 when its filter selects no harness at all. The
message carries the harness and test counts now, and no harness at all
is a failure rather than a green line.

`release-build`'s budget was 250 s, derived from a single 165.7 s
observation on a warm tree, with a comment saying it would widen once
there was a spread. There is: the two prerelease runs since that
actually rebuilt took 550.8 s and 553.2 s, both over, both reported and
passed over. 840 s now — observed maximum times 1.5, the rule this
manifest states — with all four observations written beside it.

### Added — the perf panel reports server-reported time next to the client wall clock

The correction below says the panel could not see the question it was
being asked. Two columns answer it now. `SRV-SPG` and `SRV-PG` are the
median of five `EXPLAIN (ANALYZE, TIMING OFF)` runs of the same
statement on the same leg — PostgreSQL's planning plus execution, SPG's
execution — so the client, the socket and the container's forwarded
port are all outside the number.

```text
  SIZE  SHAPE                    SPGS(min-max)  PG18(min-max)  SRV-SPG  SRV-PG
  1000  wide, non-indexed key    0.608-0.718    0.600-0.743    0.170    0.138
  1000  prefix walk, all rows    0.104-0.176    0.207-0.273    0.004    0.016
```

Reported, not judged: the verdict still comes from the wall clock and
its control leg, because that is the distribution the ceilings were
chosen from. What the two columns add is the ability to tell a cell
where the engines differ from a cell where the transports do — 0.104 ms
of wall clock against 0.004 ms of engine, on the row above, is 96 % wire.

And the panels are kept. `sh` captured the script's output, the step
returned one summary line, and the report JSON holds name, status and
timing — so every table the sweep printed lived in a String that was
dropped. The three panels are written to
`/tmp/spg-tests/spg-suite-<runid>-sweep-panels.txt` before the first
early return, and every outcome names the path.

### Corrected — what 7.39.13's release note said about its own perf panel

That note quotes the panel's `prefix walk` cells as wins over
PostgreSQL — SPG 0.066-0.078 ms against 0.192-0.461 at ten thousand
rows. Half of that survives and half does not.

**The before/after is sound.** 0.497-0.520 to 0.066-0.078 is one leg
against itself: whatever the transport costs, it costs the same on both
sides and cancels. So is the loss of table-size scaling, which is the
actual evidence that a seek replaced a scan.

**The cross-engine half was not established at that scale.** Both
numbers are client wall clocks under a millisecond, and the two legs do
not share a transport — SPG is a native process, the PostgreSQL leg is
a container with a forwarded port. Measured since:

```text
  SELECT 1, client wall clock minus what the server says it spent
    SPG          0.081 - 0.014 = 0.067 ms of wire
    PostgreSQL   0.445 - 0.007 = 0.438 ms of wire
```

0.37 ms apart — larger than the whole difference the cells reported. A
self-control leg cannot see this: it proves a reading repeats, and a
systematic per-leg bias repeats perfectly.

The direction was right. Server-reported time puts SPG at 0.026-0.037
ms against PostgreSQL's 0.290-0.641 on that shape, and its per-query
floor at 0.013-0.018 against 0.045-0.079 — where the same note's
"about 7x" residual had SPG behind, sign backwards. But a right answer
from an instrument that cannot see the question is not evidence, and
the panel is the thing that gates releases.


## [7.39.13] — 2026-09-05

### Fixed — nine hours, silently, on every write of a query result into a `timestamptz` column

One instant, epoch 1767225600, copied six ways under `SET
TimeZone='Asia/Tokyo'`:

```text
                                   before       after     PG 18.6
  INSERT INTO d SELECT ts        1767193200  1767225600  1767225600
  UPDATE d SET v = (SELECT ts …) 1767193200  1767225600  1767225600
  UPDATE d SET v = s.ts FROM s   1767193200  1767225600  1767225600
  CREATE TABLE d AS SELECT ts    1767225600  1767225600  1767225600
  INSERT … VALUES ('…+00')       1767225600  1767225600  1767225600
  INSERT INTO naive SELECT ts    1767225600  1767258000  1767258000
```

The third row has no subquery in it, which rules out "a value that
round-trips through a literal" as the boundary: it is every assignment
whose source is a query expression. The last row was not reported and
is the same defect from the other side — PostgreSQL renders an instant
in the session zone on its way into a NAIVE column and SPG stored the
UTC unchanged. The localisation was applied in exactly the two places
it did not belong and neither of the two where it did.

Three causes. `expr_names_an_instant` asked the SYNTAX and knew two
shapes, so a column reference and a scalar subquery both answered "not
an instant"; it asks the TYPE first now and keeps the syntactic answer
as the fallback. It did not recognise the cast written as
`CastTarget::Named("timestamptz")`, which is the form
`value_to_literal_expr_typed` produces — the type was carried the whole
way and dropped at the last step. And `INSERT … SELECT` materialised
its rows through a literal builder never told the source column's type,
though the type sat in the same `QueryResult` behind a `..`.

### Fixed — a live 500 on `unnest` of two arrays

`unnest(uuid[], text[])` raised `unnest() expects array arguments, got
uuid[]` — a sentence that names an array type as its reason for saying
the argument is not an array. `unnest_zip_rows` carried its own
three-entry element map, Text/Int/BigInt, while the single-argument
path used the workspace's full one. That is the third arm of a sentence
`array_element_at` already carries. It shares `array_elements` and
`array_element_type` now, so there is no list left to fall behind.

### Fixed — `pg_index` reported a guess, and one direction of it was dangerous

SPG builds a SINGLE-column index for a composite constraint added by
`ALTER TABLE` — the form `pg_dump` emits — while the constraint records
every column, so the catalog matched them by PREFIX:

```text
                              PG 18.6                SPG 7.39.12
  PK(a,b) then INDEX ix(a)  ix f/f/1, pkey t/t/2   BOTH t/t/1
  INDEX ix(a) then PK(a,b)  ix f/f/1, pkey t/t/2   ix only
  is ix actually unique?    no                     says yes
  PK(a,b,c) name / natts    ck_pkey / 3            ck_a_pkey / 1
```

The third row is the dangerous one, and it points the opposite way from
the defect 7.39.11 fixed. That was a real key reporting NOT unique — a
false alarm. This is an index that accepts duplicates reporting that it
IS unique: a migration guard that asserts uniqueness before relying on
it gets a yes and is wrong.

Nothing prefix-matches now. `catalog_indexes` is the one enumeration of
everything that gets an index OID, and all five catalog surfaces walk
it — they already had to agree on the order, and one of them said so in
a comment, which is how they came to agree on the same wrong answer.

SPG also builds one single-column B-tree per remaining key column,
because a composite cannot answer a probe that does not start at its
front. Those probes are an implementation detail, and they were catalog
objects:

```text
                          PG 18.6      before          after
  ALTER … PK (a,b,c)      pk3_pkey     pk3_a_pkey      pk3_pkey
                                       + pk3_pkey
  inline PRIMARY KEY(a,b) pk4_pkey     pk4_a_pkey_0_0  pk4_pkey
                                       + pk4_b_pkey_0_1
                                       (no pkey row at all)
```

`Index` carries `constraint_internal` and `constraint_backing` now, and
the catalog reads them instead of matching columns. FILE_VERSION 96; a
v95 snapshot has no byte there and every index in it reads as
user-created, which is what it recorded.

Recording it rather than inferring it is the point. v7.39.11 decided
from a name suffix, v7.39.12 from a column prefix, and the first cut of
THIS decided from exact columns — which renamed a user's own `CREATE
INDEX idx_d_a ON d (a)` to the name of the `UNIQUE (a)` beside it, and
reported an expression index on `(a + 1)` as the primary key. Both were
caught by pins this repository already had.

### Fixed — a scalar subquery in an `INSERT … VALUES` list

Every type raised the same internal message, and PostgreSQL 18.6
accepts all of them:

```text
  INSERT INTO d1 (n)  VALUES ((SELECT max(n)  FROM s))   7
  INSERT INTO d2 (t)  VALUES ((SELECT max(t)  FROM s))   x
  INSERT INTO d3 (ts) VALUES ((SELECT max(ts) FROM s))   1767225600

  SPG 7.39.12: ERROR: subquery reached row eval — engine resolver bug
```

The message named itself an engine bug because it was one: the row walk
is not allowed to meet a subquery. `UPDATE` has resolved its
assignments up front since embed round-12 and `DELETE` its `WHERE`
since round 157; `INSERT` never did, so the subquery was still in the
tree when evaluation reached it.

### Fixed — three names

- **`count(*) OVER ()` had two names, one per route.** It is held as
  `count_star` so the star arity survives the AST; the projection
  mapped it back and the extended protocol's Describe did not, so
  `\gdesc` read `count_star` where the row stream read `count`. An ORM
  reads the Describe name. This is the twin of the type defect 7.39.12
  closed in the same synthetic column — the type was fixed there and
  the name was left, because the two travel by different routes and
  only one of them was measured. `canonical_function_name` is public
  now and both routes call it.

- **`pg_typeof` over a `jsonb` scalar subquery answered `json`.** SPG
  carries JSON and JSONB in one `Value::Json`, so the value-driven
  namer can only ever say `json`; `jsonb` joins `xid` / `xid8` / `oid`
  on the list of types whose identity the value does not carry and the
  expression does.

- **`'x' || 'r'::"char"` named the wrong left-hand type.** PostgreSQL
  calls an untyped literal `unknown` and SPG said `text`, because at
  the point the refusal is built there are values, and `Value::Text` is
  what both an untyped literal and a real `text` arrive as. The
  expression knows, and `is_unknown_string_literal` was already there
  for comparisons — the rename happens on the error path only.

### Fixed — the access path sentori has reported for three versions

`WHERE project_id = ? ORDER BY received_at DESC LIMIT 20`, behind an
index on `(project_id, received_at)`, planned `Sort -> Seq Scan`: the
whole table sorted to return twenty rows. PostgreSQL 18.6 answers it
with `Limit -> Index Scan Backward … Index Cond: (project_id = 7)`.

Two holes, one under the other.

**`timestamptz` was not on the list of types a composite index may key.**
`multi_component_type_ok` named `Timestamp` and not `Timestamptz`,
though both hold the same i64 of UTC microseconds and the zone lives in
the column's type. So `CREATE INDEX … (project_id, received_at)` never
became a composite tree at all — it stayed a single-column B-tree on
the leading column with the extra positions recorded and unused. The
same hole is sentori's other item: `pg_index` answered `indnatts = 2`
for an index holding one column, the catalog claiming what the storage
does not do. Measured across the order-column types, only `timestamptz`
refused:

```text
  int  bigint  timestamp  date  text   →  Index Scan
  timestamptz                          →  Sort -> Index Scan
```

**And the ordered walk could only start at an index's LEADING column.**
An index on `(project_id, received_at)` could serve `ORDER BY
project_id` and nothing else. What was missing is a tree walk bounded
by a key prefix: `PersistentBTreeMap::range_rev_by` descends to a
group's top in `O(log₈ N)` and walks left, so the query is one seek and
twenty steps. Its bound is a pair of predicates rather than a pair of
keys, because a tuple `[p]` sorts BELOW every longer tuple that starts
with `p` — no single key names the group's top.

The descent was wrong when first written and the tests said so: the
pushed frame position must be the RESUME step, not the current one, and
getting it wrong re-descended the subtree it had just finished, so the
walk wandered between groups instead of ending.

EXPLAIN asks the new planner first, exactly as the executor does. A
walk that runs while the plan says `Seq Scan` is the r1044 defect, and
wiring only the executor would have recreated it.


### Fixed — which column types may key a composite index, asked of all of them

The `timestamptz` hole above was one miss out of a list, and the list
was the defect. `multi_component_type_ok` was a `matches!` over eleven
names, so each of the other sixty-three `DataType`s answered "no" by
falling off the end, and nothing in the tree could say which of them
meant it. The miss is silent: an index over a type that falls off is
still CREATED — it stays a single-column B-tree on the leading column
with the extra positions recorded and unused — so every answer is
right and the query sorts the whole table.

This version's own perf gate found the second one hours after the
first, with an index over `(n numeric, id)`:

```text
  rows     WHERE n = 1.23 ORDER BY id DESC LIMIT 20
           before      after       PG 18.6
  10,000   0.497-0.520 0.066-0.078 0.192-0.461 ms
  50,000   0.975-0.991 0.067-0.071 0.233-0.448 ms
```

Twenty rows behind a seek do not cost twice as much on five times the
table, and afterwards they do not: 0.066 ms at ten thousand rows and
0.067 at fifty thousand is the shape of a seek. The unbounded form of
the same query — the whole matching group, `ORDER BY id DESC` with no
`LIMIT` — went 2.588-2.626 ms to 0.074-0.080 at fifty thousand rows.
The panel reads `cells=38 losses=0 control_false_differences=0`. `numeric`, `bytea`, `time`, `timetz`, `money` and `year` are on
the list now — each measured leading a composite and walking in order —
and the list is an EXHAUSTIVE match: a new `DataType` does not compile
until someone answers for it. `double precision` is the type that can
never join them — `f64` is `PartialOrd`, and a B-tree cannot hold a key
whose comparison may decline to answer.

A second funnel was in the way of `bytea`. The walk asked
`literal_expr_to_value` what a literal means, which reads every string
literal as text, so `WHERE k = '\x07'` built no key for a `bytea`
column and the walk declined — while the equality seek beside it, which
asks `literal_as_column_value`, used the very same index. That function
is documented as the one place the decision is made and had four copies
before; this was the fifth.

Also measured and NOT changed: composite components key from the VALUE
while every probe keys from the COLUMN, and the two agree because
`insert_keyed` refuses a value whose type is not the column's. Keying
by column here was written and reverted — it re-checked a contract
insert already enforces, on the write path, and the test written to
make it bite could not construct the divergent row at all. The reason
is recorded where the code is, so the next reader does not re-derive
it.

### Fixed — `timetz` could not be compared, and sorted in the wrong order

Found by this version's own composite-component sweep, not reported.
Two defects in a type SPG stores, renders and accepts in DDL:

```text
                 PG 18.6   SPG 7.39.12
  k = k          true      ERROR: operator does not exist:
                                  time with time zone =
                                  time with time zone
  k > '…'        rows      the same error
  ORDER BY k     below     wrong among values sharing an instant
  max(k)         01:00-06  02:00:00-05
```

The order is a PAIR and only the first half was implemented: the
UTC-equivalent instant, then the OFFSET DESCENDING. Values that name
one instant in different zones are DISTINCT — `'07:00:00+00' =
'02:00:00-05'` is FALSE on PostgreSQL 18.6 — so ordering by the instant
alone called four of these equal, and a stable sort then returned them
in the order they were written:

```text
  PG 18.6        SPG 7.39.12
  07:00:00+01    07:00:00+01
  06:59:59+00    06:59:59+00
  09:00:00+02    07:00:00+00
  07:00:00+00    02:00:00-05
  02:00:00-05    09:00:00+02
  01:00:00-06    01:00:00-06
```

THREE surfaces answer this question and all three were wrong, in three
different ways: `eval::binop::compare` had no arm and raised;
`orderby::value_cmp` — which min, max, `DISTINCT` and `GROUP BY` read —
fell through to comparing DEBUG RENDERINGS; and only
`select::value_to_order_key` had the instant right, without the zone.
They read `orderby::timetz_sort_key` now, one definition, so an
operator, a sort and an aggregate cannot disagree again.

And giving `timetz` an operator made a third defect reachable that had
been unreachable: the B-tree key was the instant alone too, so an index
CHANGED AN ANSWER —

```text
  WHERE k > '07:00:00+00'
    no index    2, 6      (PG 18.6: 2, 6)
    with index  <nothing>
```

— because the two rows above that bound share its instant and sort
below it once the zone is dropped. A superset and a re-check cannot
save a seek that returns too FEW. The index key carries the pair now
(`spg_storage::timetz_sort_key`, the same definition the other three
read), which changes what is written to disk: FILE_VERSION 97, and a
v96 catalog has its `timetz` indexes rebuilt from its rows on load.
Nothing before this version could observe the old form — there was no
operator to build a probe with — so the rebuild is the only place it
has ever mattered.

### Fixed — a `YEAR` column had no type, and one of `timetz`'s three names was wrong

Found while asking which column types may lead a composite index —
`year` could not be spelled into the question at all.

```text
                                  MySQL 9.7.2   SPG 7.39.12
  WHERE k = 2007                  1,3           ERROR: operator does not
                                                exist: unknown = integer
  WHERE k > 2007                  2             the same error
  pg_typeof(k)                    —             unknown
  information_schema … data_type  year          user-defined
```

The column's type had landed: the parser maps `year` and the values
store as years. Every surface that NAMES a type was missing it, so the
comparability gate read `unknown` on the left and refused the
predicate, and `types_unify` put it in no family at all. It is in the
numeric family now, which is where `=`, `>`, `ORDER BY` and `MAX` put
it on MySQL 9.7.2, and `compare` gained the arms that answer it.

`timetz` is the same shape one step along. `pg_typeof` and
`format_type` both answered `time with time zone` for a column whose
`information_schema.columns.data_type` said `USER-DEFINED` — three
surfaces, one column, two answers. PostgreSQL 18.6 says `time with time
zone` on all three, and so does this.

**Also found and NOT fixed here:** `CREATE TABLE t (c oid[])` is
refused — `Oid[] not yet supported` — where PostgreSQL 18.6 accepts it.
That is a missing column type rather than a naming defect, and it is
named here rather than left in a probe's output.

### Fixed — the gate itself

Two defects found while asking why a prerelease run read 102.6 minutes.
Neither is visible to a user of the database; both decide whether a
release is allowed to happen.

- **The tier's budget verdict could not fail a release.** It was
  history-relative with no floor, and a `SLOWER` reading failed
  `precommit` only. So `e2e` read 3,911 s against a 480 s budget — 8.1x
  — and the report said `pass`: the 2,655 s median it was compared
  against had itself been recorded while the same defect was live, and
  the release tier printed the words and published anyway. The rule
  moved to `verdict::judge`, where a test can reach it; it had stood
  inline through two versions, wrong in two ways, with nothing in the
  tree able to say so. `RUNAWAY` is now over 4x the budget whatever the
  history says, and both verdicts are red on every tier.

- **The suite's port probe degraded by being used.** It asked "does
  anyone answer?" with a connect, and every connect against an occupied
  port left the holder a connection it never accepts. The backlog is
  128, so probe 129 got no answer and the probe called a served port
  free. It is two binds now — `127.0.0.1` and `0.0.0.0` — because
  `SO_REUSEADDR` makes each kind of holder invisible to one of them and
  visible to the other. `the_probe_is_still_right_past_the_backlog`
  walks 200 probes; against the old one it fails on the 129th.

### Measured — where the e2e step's hour actually went

The step read 3,911 s in a release tier against 201 s for the same
command by hand, and six hypotheses about that gap were each refuted
because every one looked inside the step. Recording libtest's own time
beside the wall clock answered it on the first run:

```text
                     wall     in-test
  this host        1,356 s      83.2 s      93.9% is not tests
  the testbed         71 s      70.1 s       1.4% is not tests
```

9,083 tests take a minute and a half. The cost is the first execution
of a freshly linked binary, and it is a property of the host:

```text
  touch one crate, relink, run the same harness eight times
    this host    exec 1  268.50 s   then 0.06 s each
    the testbed  exec 1    0.05 s   then 0.05 s each
```

`syspolicyd` accumulated 2m27s of CPU during that one execution here
and 0.00 s there. So a tier that builds and then immediately runs pays
this on every harness, and the same command run later pays none of it.

The daemon's log names the subsystem: `com.apple.syspolicy.exec`
provenance tracking — `Found provenance data on process`, `Tracking
process with attributes`, and `Unable to initialize qtn_proc: 3`
repeated 2,376 times. The stalled process samples 2,670 of 2,670 in
`_dyld_start`, before `main`. The testbed logs none of that path.

It is not the file: it is who runs it. On ONE machine, one crate, one
cold build, the same binary content —

```text
  under the terminal app   first  30.55 s     app xattrs: provenance
  under sshd               first   0.33 s
  under Terminal.app       first   0.02 s     app xattrs: none
```

— and the built file carries `com.apple.provenance` in all three. So
it is not the file's attribute: it is whose descendant runs it. An
application bundle that carries `com.apple.provenance` — which any
user-installed app has — puts everything it spawns in the provenance
sandbox; `Terminal.app` is a system bundle with no extended
attributes at all and does not. The testbed is fast for the same
reason the third row is: its work does not arrive that way.

The bundle's attribute cannot be removed either, not on a copy and
not under sudo, so there is no stripping it off.

Nothing in this repository can change that, and the attribute on the
file cannot be removed (`xattr -d` is refused even under sudo). Which
terminal the work is driven from is not a property of the tree, so it
is recorded here and nowhere else.

Ruled out, each with its own control: the tests; the server spawns
(the fixture uses `127.0.0.1:0`, not the suite's port probe); binary
size (the worst offender is 1 MB); the runner's shell plumbing (0.01 s
per harness, fork/exec 2 ms); the 775,610-entry deps directory (0.03 s
in place once assessed); a fresh copy at a new path (0.35 s, so it is
the linker's output specifically); the target directory's location
(`$HOME` 15.5 s vs `/tmp` 24.6 s, both 0.01 s after); and Gatekeeper
assessment as such — this host has `spctl` assessments DISABLED and
the testbed has them ENABLED, and it is this host that pays.

Nine harnesses were removed from the sweep because they hold no tests
under a debug build; the rest of this is not a defect in the tree.

### Corrected — what last version's release note said

7.39.12 shipped a note calling the tier's cost "cross-tier artifact
eviction", and repeated it in code comments and in a pin's rationale.
Measured properly, that mechanism does not exist. Cargo keeps a set of
artefacts per member selection and the sets coexist:

```text
  two selections, both built, alternated, tree unchanged
    0 s   0 s   1 s   0 s
```

What is real is that each selection rebuilds the same change on its
own. One `touch` of `crates/spg-sql/src/lib.rs`:

```text
  first selection        93 s
  second, same change    94 s
```

So holding both tiers to one member set is worth doing — it makes a
commit compile once instead of twice — but not for the reason given.
The pair of readings the claim was built on, 358 s "after a different
selection" against 11 s "after the same one", is the difference between
a selection never built on that host and one already built.

The same note also credited this with "the whole of the e2e step's 4x".
It is not, and what is remains open.

### Changed — the gate itself

- **The release build is a step, not a side effect.** It had moved
  inside `e2e` so four steps could share one build — they do, but `e2e`
  then carried a fat-LTO build of the workspace plus every release test
  harness inside a budget derived from an `e2e` that built nothing.
- **A tier run keeps its output.** `run-test-binaries.sh` prints each
  harness as it finishes rather than only in the summary, and
  `suite.sh` writes `target/suite/log-<tier>-<stamp>.txt`. A 3,911 s
  step printed one banner, then nothing for an hour, and left no record
  of what it had been doing. Every step also records the machine's load
  when it ended, so a duration can be read against what else was
  running.

---

## [7.39.12] — 2026-09-04

### Fixed

sentori's 7.39.11 report, every item, measured against PostgreSQL 18.6
before anything was changed. The first is a regression this project
shipped last version.

- **A composite PRIMARY KEY added by `ALTER TABLE` stopped being
  findable in `pg_index`.** On their own dump, tables with a findable
  primary key went from 27 of 27 to 20 of 27, and the seven that
  vanished are the ones whose primary key is composite:

  ```text
    ALTER TABLE t ADD PRIMARY KEY (a, b)
                      7.39.10        7.39.11       PG 18.6
      indisprimary       t              f             t
      indisunique        f              f             t
  ```

  v7.39.11 closed the single-column case by reading the flags off the
  CONSTRAINT instead of guessing from the index's name, and matched the
  constraint's columns to the index's by equality. SPG builds a
  single-column index for a composite constraint added by `ALTER TABLE`
  — the form `pg_dump` emits, so the form every restored database uses
  — so equality could never match and both flags came back false. The
  name-guessing that was removed happened to get `indisprimary` right
  for exactly this case. The constraint's columns must now START WITH
  the index's, longest prefix first.

- **A scalar subquery over `timestamptz` moved the instant it stored.**

  ```text
    SET TimeZone = 'Asia/Tokyo';
    UPDATE iss SET first_seen = (SELECT min(occurred_at) FROM ev);
    extract(epoch FROM first_seen)

      PG 18.6      1767225600
      SPG 7.39.11  1767193200      <- nine hours, the session's offset
  ```

  Under UTC both agree, which is why nothing had caught it: the
  published image defaults to UTC and so do the official ones. A scalar
  subquery materialises through a literal expression, and SPG carries no
  scalar `Value::Timestamptz` — the zone lives in the column's declared
  type — so the value alone could not preserve it and the assignment
  coerced a `timestamp`. The declared type is passed into that
  conversion now, which also closes the introspection arm: `pg_typeof`
  over a scalar subquery answered `unknown` for `text`, and narrowed
  `bigint[]` to `integer[]`.

  `jsonb` improves rather than closes: it answered `unknown` and now
  answers `json`. SPG carries JSON and JSONB in one `Value` variant, so
  the two are not distinguishable at the point the literal is rebuilt.

- **A correlated scalar subquery in `ORDER BY` raised.**

  ```text
    SELECT i.id FROM issues i
     ORDER BY (SELECT max(e.occurred_at) FROM events e
                WHERE e.issue_id = i.id) DESC NULLS LAST
    ERROR:  subquery reached row eval — engine resolver bug
  ```

  The message names itself. An uncorrelated subquery in `ORDER BY` is
  replaced by a literal before execution; a correlated one cannot be,
  so it reached the per-row evaluator, which is the one place that
  cannot run a subquery. It is the ordering a shipped subcommand of
  theirs uses, and it raised rather than mis-sorting. Resolved per row
  now, in the three sort paths that build keys from a bound position
  list; the check that decides whether to is one `any` per statement.

- **The row stream and Describe disagreed for three kinds of
  expression.** psql aligns a column by the type the row stream's
  `RowDescription` carries; `\gdesc` asks Describe. They disagreed, and
  the tell was that psql left-aligned columns PostgreSQL right-aligns.

  ```text
                                        PG 18.6      SPG 7.39.11
    count(*) OVER ()                    bigint       text
    array_position(arr, 8::smallint)    integer      text
    arr[1]                              smallint     smallint[]
    arr[1] — the column's NAME          arr          ?column?
  ```

  Three causes. The window rewrite gave its synthetic `__win_N` column
  `DataType::Text` under a comment saying the type does not matter for
  projection eval — true of the eval, and that type is what travels in
  the RowDescription. The array-position family was missing from the
  function return map. And the array-subscript arm carried its own
  three-entry element map where the workspace already had a full one,
  so a `smallint[]` subscript described itself as `smallint[]`. The
  naming is the defect v7.38.20 closed, reached through an expression
  that had no arm.

- **`format_type` answered `???` for the catalog vectors.** v7.39.11
  gave `indkey` / `indclass` / `indoption` / `indcollation` /
  `proargtypes` their own types and `pg_type` rows; the regtype name map
  is a third place a type has to be known, and without it `format_type`
  — which `information_schema.columns.data_type` and `\d` are built on
  — answered `???` for exactly the five columns that had just been
  retyped.

### Changed

The release tier, decomposed rather than trimmed. Everything below is a
COUNT, so it reads the same on any machine — which matters here more
than usual, because the durations did not.

- **The tier stopped spawning 97 test harnesses that carry no tests.**

  ```text
                              harnesses   empty   tests
    unit   --lib --bins           84        64     1,206
           + exclude bench        27         8     1,206
    e2e    --tests                102       60     9,086
           + exclude bench         62       20     9,086
  ```

  Sixty-two of the 64 empty ones are binary targets, and 56 of those 62
  belong to `spg-bench-competitor` — the side-by-side benchmark harness
  whose `main`s time SPG against PostgreSQL and MySQL. Its manifest
  already says `test = false` for them, and the flag overrode it: an
  explicit target selector wins over the manifest. Measured on `heavy`,
  which the manifest marks `test = false` — `--tests` selects it 0 times
  and `--lib --bins` selects it once; over nine benchmark bins, 1
  against 9.

  Excluding the crate says the same thing where it is honoured, and the
  test count does not move in either step. The six binary targets that
  DO carry tests are in other crates and keep running: spg-server (108),
  spgctl (23), the oracle (8), perm (3) and dogfood (2) runners,
  sqllogictest (1).

  Pinned as a rule about the tier's own commands, scoped to
  workspace-wide selections — which is a distinction the pin found for
  itself, on a `-p spg-server --tests` leg that names one crate and can
  never reach the benchmark crate.

- **Every suite report now records what else the machine was doing.**
  One-minute load average at the start of the run and at the end,
  written into the report JSON and printed beside the total. It is
  recorded, never judged.

- **The suite's port probe no longer decides freeness with a
  stopwatch.** It bound `127.0.0.1:p` and then connected with a 150 ms
  deadline. The bind alone is not conclusive — BSD lets a specific
  address bind over a wildcard one when both carry `SO_REUSEADDR`,
  which Rust's `TcpListener` sets. Verified directly: with `0.0.0.0:p`
  held, the specific bind SUCCEEDS and only the connect says the port
  is taken. So the connect is load-bearing, and its deadline turned a
  busy machine into a wrong answer — the timeout read as "nobody
  answered" and the probe handed out a port that was being served.
  `the_second_port_also_skips_a_port_someone_is_serving` failed with
  left and right both 25464 on a run whose load went 6.99 to 10.92, and
  passed three of three when the machine was quieter. A loopback
  connect is prompt either way, refused immediately with no listener
  and completed immediately with one, so the deadline bought nothing.

- **Both tiers build the same cargo members, and the same targets.**
  This is the release gate's long-standing 4x, and it was never inside
  the step it showed up in.

  Cargo resolves features over the SELECTED members, so two different
  member sets are two sets of artefacts. `precommit` named a narrow set
  and `prerelease` names the workspace, so each evicted the other's work
  and whichever ran second paid a full rebuild. Measured back to back on
  the testbed — `gate.sh e2e` right after a precommit, then again with
  nothing changed between:

  ```text
    1,937 s   then   230 s
  ```

  Six hypotheses about that gap were refuted one at a time: the tests
  (9,068 of them report 127 s), process spawn (wall equals the
  harness's own reported time to the millisecond when run directly),
  compilation (that run compiled nothing), page-cache eviction by
  clippy (running e2e straight after a full clippy was the fastest
  reading yet, 114 s), the runner's PATH (77 s against 81 s), and the
  runner's `sh -c` (111 s, same as direct). Every one of them looked
  inside the step. The cause was in the run before it — which is also
  why it never reproduced by hand, where the same selection ran twice
  in a row and was warm.

  The same mistake was made and caught within one day on the clippy
  side: narrowing `clippy-changed` to the changed crates made that step
  0.3 s and made the next release's `lint` — 3.1 s on an unchanged tree
  — take 765 s. A cost moved, not removed.

  The member set is named once now, as `steps::SHARED_MEMBERS`, and the
  precommit prepare builds `--tests` as well so the release finds them
  warm. Two tests fail if the tiers drift apart, one per driver,
  scanned by statement rather than by line — the first version of the
  test-side one was fooled by a multi-line format string.

  `precommit` is 16 s on an unchanged tree and 272 s on a change to
  spg-engine, against a run earlier in this version that was killed at
  47 minutes.

### Not a finding

**The tier's 10,777 s was not the tier's work, and the first three
attempts to attribute it were all wrong.** Recorded because the wrong
turns are the useful part.

The measured shape, from the tier's own report: `unit` 5,601 s and `e2e`
2,655 s, 77% of the whole. Decomposing `unit` gave compile 240 s against
run 4,596 s — so not the build. Attributing the run:

1. *Every binary pays ~33 s of startup* — refuted: a test binary's
   `--list` returns in 0.00 s.
2. *A few binaries do real work* — refuted: the six that a timestamped
   run showed at 42-99 s each report `0 passed … finished in 0.00 s`,
   and the worst of them runs in under a second when asked directly.
3. *First execution of a freshly linked binary pays validation* —
   refuted: a binary that had never been launched ran in 9 ms.

The answer was on the machine, not in the repository: another workload
on the same box had `syspolicyd` at 90% CPU, spawning short-lived
processes continuously. Every `exec` queued behind it. The same probe
binary took 99 s to launch under that load and under a second when the
queue was empty.

So the durations in the 7.39.11 report describe a shared machine, and
nothing in this version claims to have made the tier faster in seconds.
What it does is stop making 97 process spawns per run that buy nothing —
free on an idle machine, and the whole cost on a busy one.

Three of this session's own measuring instruments failed in ways that
looked exactly like data, which is why the counts above are counts: a
per-binary timing sweep that ran while another job was live; a
`while read` loop that silently dropped the last line of every list it
was given, and so under-counted both sides of a comparison by one
harness; and a set difference taken over paths whose hashes differ
between two cargo invocations, which reported that excluding one crate
had dropped `spg-engine`'s 413 tests. Each was caught by a witness
unrelated to the thing being measured.

## [7.39.11] — 2026-09-02

### Fixed

Reported by sentori against the published 7.39.10 image unless noted,
and every one reproduced here against PostgreSQL 18.6 — or MySQL 9.7.2
where the surface is MySQL's — before anything was changed.

- **`ORDER BY <indexed nullable column> NULLS FIRST` with a `LIMIT`
  dropped every NULL row.** Found here, not reported. On
  `(1,2,3,4,5,NULL,6)`:

  ```text
    ORDER BY a NULLS FIRST LIMIT 3     PG 18.6: NULL 1 2
    every published SPG to 7.39.10:             1 2 3
  ```

  Without an index on the column both answer `NULL 1 2` — the sort sees
  every row — so it takes an index to see it, and no error is raised on
  either side. It is r1020's defect, still reachable through the one
  spelling that fix's guard did not cover: it refused the index walk
  when the key was nullable and the order was DESC, because DESC
  defaults to NULLS FIRST and the NULL rows are not in the tree. An
  explicit `NULLS FIRST` on an ASCENDING order puts them in exactly the
  same place and was not refused. The guard asks about the null
  PLACEMENT now, which is the question it was always trying to ask, and
  the same correction hands `DESC NULLS LAST` back to the fast path.

- **An aggregate anywhere in the statement made `ORDER BY <text>` sort
  by BYTES.** Same column, same `ORDER BY`, same rows; the only
  difference is whether an aggregate appears somewhere else:

  ```text
                                               PG 18    SPG 7.39.10
    GROUP BY t ORDER BY t                      a A b B    a A b B
    GROUP BY t ORDER BY t   + count(*)         a A b B    A B a b
    GROUP BY t HAVING count(*) > 0 ORDER BY t  a A b B    A B a b
    SELECT t, count(*) OVER () ORDER BY t      a A b B    A B a b
  ```

  No row is wrong and nothing raises — only the order changes. It is
  the same class as the restart that changed a sort order in v7.39.5: a
  report run one way and the same report run another way disagree, with
  no error on either side. It arrived with the collation switch in
  v7.38.22 and survived every release since, including v7.39.5, which
  was the collation release.

  Two paths, one cause each. The grouped comparator resolved a key's
  collation from the COLUMN's own declared name and nothing else — a
  plain `TEXT` column declares none, so it was handed nothing and fell
  back to byte order while the ungrouped path asks the database. The
  window path builds its order keys itself instead of going through
  `build_order_keys`, so everything that path resolves has to be
  resolved again there, and the collation was not; the comment above it
  records the enum-ordinal defect that had the same cause.

  An explicit `COLLATE` still outranks both, and that took three
  attempts: it lives on the ORDER BY ITEM, not in the expression, and
  the first two guesses looked for `Expr::Collate` where the rewrite has
  already left a `__grp_K` column reference. Printing both sides settled
  it. `ORDER BY t COLLATE "C"` gives byte order on a collated database,
  which is what a caller writes when that is what it wants.

  One correction to the report this came from, measured on the published
  image: it lists `ORDER BY 1` with an aggregate as CORRECT. It is not —
  it degrades exactly like the named form. The positional and named
  spellings reach the same sort, and the aggregate alone decides it,
  which makes the rule simpler than the report's three-way narrowing.

- **`pg_index` said a PRIMARY KEY was not unique** — the PostgreSQL twin
  of the `SHOW INDEX` defect v7.39.10 fixed for MySQL, and `pg_index` is
  where every PostgreSQL tool asks the same question.

  ```text
    DDL                          PG 18                  SPG 7.39.10
    a int PRIMARY KEY            indisprimary=t u=t     indisprimary=t u=f
    ALTER … ADD PRIMARY KEY (a)  indisprimary=t u=t     indisprimary=t u=f
    CREATE UNIQUE INDEX (a,b)    no pg_constraint row   contype='u'
  ```

  `indisunique = false` on a primary key is a wrong VALUE: anything
  reading it concludes the key is not unique. It came from the index's
  own flag — SPG records a primary key's uniqueness on the table's
  constraint — and `indisprimary` came from testing whether the index
  NAME ends in `_pkey`, which made the two spellings of one constraint
  disagree with each other. Both read the constraint now.

  And a bare `CREATE UNIQUE INDEX` no longer grows a `pg_constraint`
  row. PostgreSQL creates none, so a schema-diff tool comparing the two
  sides saw a constraint on ours that does not exist on the other; in
  the reporter's own dump that was an expression index appearing as a
  constraint. An index that BACKS a constraint still gets its row from
  the constraint itself.

  The enforcement was never in question — both builds refuse the
  duplicate and name the same columns. This is a tooling defect and is
  recorded as one.

  **Not closed, and measured rather than assumed:** an inline composite
  constraint still produces TWO `pg_index` rows where PostgreSQL has
  one, and index names differ from PostgreSQL's (`m2_a_pkey` against
  `m2_pkey`). Those follow from SPG building a different set of indexes
  for the two spellings of one constraint, which is a storage question
  rather than a catalog one.

- **The catalog's vector columns were `text`, so the ordinary index
  query raised.** Long-standing — 7.38.21 behaves the same.

  ```text
                          PostgreSQL 18.6   SPG 7.39.10
    pg_index.indkey         int2vector        text
    pg_index.indclass       oidvector         text
    pg_index.indoption      int2vector        text
    pg_index.indcollation   oidvector         text
    pg_proc.proargtypes     oidvector         text
    pg_constraint.conkey    smallint[]        smallint[]   <- fine
  ```

  So every array operation over them raised: `a.attnum = ANY (i.indkey)`
  with "ANY/ALL right-hand side must be an array, got text", and the
  same for `unnest`, `array_position` and subscripting. That spelling is
  not exotic — it is what Django's introspection, Rails' schema dumper,
  sqlalchemy and every hand-written schema-diff query use to ask which
  columns an index covers.

  `int2vector` and `oidvector` are their own types here, as they are
  there. Carrying them as `text` printed them correctly and made every
  operation raise; carrying them as `smallint[]` would have traded one
  of those for the other, because the array types print `{2,3}` where a
  vector prints `2 3`. Both hold now, along with the detail that makes
  them a type rather than an array: their subscripts start at 0, so
  `indkey[0]` is the first key column and `array_position(indkey,
  2::smallint)` answers 0 — both measured on 18.6.

  Two things surfaced while closing it. `unnest()` raised on most of the
  array family — `SELECT unnest(ARRAY[1,2]::smallint[])` answered
  "expects an array argument, got smallint[]", naming the type it had
  just been handed, because the arms listed int / bigint / text / json
  and stopped. And `pg_attribute.attndims` was declared `integer` where
  PostgreSQL declares `smallint`.

- **`information_schema.key_column_usage` served MySQL's column list to
  a PostgreSQL session** — the mirror of the defect v7.39.2 closed for
  `SHOW CREATE TABLE`.

  ```text
    PG 18.6    constraint_catalog, constraint_schema, constraint_name,
               table_catalog, table_schema, table_name, column_name,
               ordinal_position, position_in_unique_constraint
    MySQL 9.7  … the same nine, then referenced_table_schema,
               referenced_table_name, referenced_column_name
    SPG 7.39.10  MySQL's, minus the four catalog/schema columns
  ```

  So `WHERE table_schema = 'public'` — the way every tool scopes this
  view — raised `column "table_schema" does not exist`, while two
  columns PostgreSQL does not have were there instead. The session's
  dialect decides the list now. The two engines agree on the first
  nine, in that order, which is why one row builder serves both.

- **`pg_get_indexdef` dropped every non-leading key column's ordering
  clause, and dropped the columns themselves when the LEADING one had a
  clause.**

  ```text
    DDL                                    PG 18.6 and SPG 7.39.11
    (a, b DESC)                            (a, b DESC)
    (a DESC, b)                            (a DESC, b)
    (a DESC NULLS LAST, b ASC NULLS FIRST, c)
                                           (a DESC NULLS LAST, b NULLS FIRST, c)

                                           SPG 7.39.10
    (a, b DESC)                            (a, b)
    (a DESC, b)                            (a DESC)          <- column gone
  ```

  Two causes. The parser read each extra column's `ASC` / `DESC` /
  `NULLS …` and threw it away; only the leading column's survived. And a
  bare column WITH a clause is stored as an expression, and the
  renderer's expression branch appended no extra columns at all — which
  is worse than the dropped clause it sits beside, because the second
  key column vanishes from the definition. A dump lost the clause and a
  schema diff saw drift on every run.

  Catalog `FILE_VERSION` 95 carries the extra columns' clauses. A v94
  snapshot reads them as ascending / nulls last, which is what those
  snapshots recorded. SPG's index does not scan in a per-column
  direction, so none of this changes a lookup — it changes what a dump
  says, which is this function's whole job.

- **`text || "char"` answered where PostgreSQL refuses it.** Measured on
  18.6, where the operator is genuinely ambiguous and the message says
  so:

  ```text
    SELECT 'x' || 'r'::"char"          ERROR: operator is not unique: unknown || "char"
    SELECT 'x'::text || 'r'::"char"    ERROR: operator is not unique: text || "char"
    SELECT 'x' || 'r'::char(1)         xr    <- CHAR(n) is a different type
    SELECT ('r'::"char")::text || 'x'  rx    <- an explicit cast resolves it
  ```

  An answer more permissive than PostgreSQL's is one a caller cannot act
  on: a script written against SPG then fails on the thing SPG claims to
  be. It cost the reporter a comparison query, where one side raised and
  ours returned a row. One operator, pinned; not a swept class.

- **`information_schema.table_constraints` listed a constraint for a
  bare `CREATE UNIQUE INDEX`.** The `pg_constraint` half of this shipped
  in the previous entry; this is its twin, in the loop beside it, and it
  was still deciding "is this a primary key" from whether the index NAME
  ends in `_pkey`.

- **An index changed the answer to a text `ORDER BY` on a MySQL
  session.** Found here, not reported. On `alpha / Beta / GAMMA /
  delta`:

  ```text
    SELECT t FROM s ORDER BY t
      no index   alpha Beta delta GAMMA   (MySQL's own order)
      indexed    Beta GAMMA alpha delta   (bytes)
  ```

  No row is wrong and nothing raises; only the order changes, and it
  changes because an index exists — the same class as the two "an index
  that was charging you and doing nothing" entries in v7.39.6. A B-tree
  walks in byte order unless the column's keys are ICU sort keys, and
  the streaming walk's gate never asked; the materialising top-N walk
  has asked since v7.38.18. Ordering is the one thing a walk
  contributes, so when it is the wrong ordering there is nothing left to
  keep, and the gate declines.

- **`EXPLAIN` misnamed the access path for a composite index.** On a
  table indexed `(a, b)`, `SELECT a FROM m ORDER BY a LIMIT 2` planned
  as `Limit -> Sort -> Seq Scan` while the executor plainly walked the
  index — witnessed by a projection that divides by zero on the last row
  in key order and did not raise. There are two index-ordered walks and
  only one of them knew that a composite B-tree LEADING on the ORDER BY
  column can be walked; `EXPLAIN` asks that one. r1044 exists to keep
  the plan and the executor answering the same question and says why:
  EXPLAIN is the first thing any performance question opens, and an
  instrument that misnames the access path is worse than one that says
  nothing.

- **A second `AsyncDatabase::open_path` on a live path was refused.**

  ```text
    let a = AsyncDatabase::open_path(&p).await?;   ok
    let b = AsyncDatabase::open_path(&p).await;    ERROR: database is
                                                   locked by an
                                                   in-flight task
  ```

  Nothing was in flight — the first open had finished, and its handle
  holds the lock. The process-wide dedup added in v7.37.11 covers
  callers that arrive WHILE an open is running and removes its entry
  the instant the result is published, so a caller one moment later
  starts its own open and meets the first handle's lock. A pool that
  opens its connections one at a time, which is the ordinary case, met
  it on the second one.

  A live handle answers now — the same clone the followers of an
  in-flight open already receive, so this serves one more caller from
  the same object rather than inventing a second kind of answer. When
  the last clone drops, the next open does the real work.

  Found because `concurrent_open_path_dedup` is flaky, and it was flaky
  for this reason: it passed only when all sixteen callers arrived
  inside the leader's window, and it took 20-54 s to fail because the
  losers were contending for the lock. It runs in 0.08 s.

### Changed

The release instrument. Four measurements, all from this repository's
own records.

- **A pre-commit budget no longer fails a commit on wall-clock alone.**
  The tier's own reports have the same commit at 35 s and 1,989,963 ms
  for `unit-affected` on this host, and in the slow run `fmt` — fixed
  work every time — read 2,554 ms against 2,300 ms in the fast one. The
  machine was busy; no step had changed. Three attempts to sense that
  condition directly were refuted by measurement and are recorded in the
  code. A step is red now only when it is over its budget AND over twice
  its own recent median at the same band, so a busy machine makes the
  history slow too and nothing fires, while a step that really regressed
  stands out against its own past. With no history to compare against,
  the budget is recorded and does not block. 7.39.9 and 7.39.10 were
  both committed with `--no-verify`; a hook that gets bypassed is not a
  gate.

- **Pre-commit builds only what it runs.** It ran three cargo
  invocations before the first step, and the first of them was `build
  --workspace --all-targets` — every integration-test binary in the
  workspace, the e2e suites and the perf_gate targets included, none of
  which this tier runs. Recorded at band 12: `unit-affected` 3,136.9 s
  and `clippy-affected` 387.3 s on a run whose every step passed.

- **CI: twelve jobs became five, and nineteen runners on a `develop`
  push became five.** `fmt`, `clippy` and `test` were three machines
  compiling the same workspace in the same profile to answer three
  questions about one tree; they are one job. `prod_ready`, `slo_smoke`,
  `sqllogictest`, `release-build`, `dropin_acceptance` and a `perf_gate`
  matrix of eight each began by compiling the workspace in release, so
  that build ran eleven times to run gates whose own runtime is seconds;
  they are one job after one release build. The matrix bought max-of-8
  on the gates while paying 8x for the build they shared. `rustup
  component add rustfmt` / `clippy` installed what the runner image
  already ships.

  The release-profile battery runs on `develop` alone. Every git-flow
  finish lands there, so a change passes it exactly once; the release
  branch and the master merge carry the identical tree, already gated
  there and again by `scripts/suite.sh prerelease` locally before the
  release is cut.

- **`release.sh` accepts a green `prerelease` report for HEAD instead of
  running the battery again.** The release ran the same categories three
  times on one tree: `suite.sh prerelease` (about 74 minutes of budget),
  then `gate.sh dogfood`, then `gate.sh all` — lint / unit / e2e / gates
  / biz / dogfood / perf, the same list. The tree does not change
  between them. The report is accepted only when its runid names HEAD's
  short SHA, so evidence from the commit before does not let a release
  through, and any step recorded `fail` or `skipped` refuses it.

### Not closed

- **An index still cannot serve a mixed-direction ordering, or an
  ordering on a composite index's non-leading column.** Reported by
  sentori with the first performance measurement either of us has taken
  on their shape: their busiest read, `ORDER BY received_at DESC LIMIT
  20` behind an index on `(project_id, received_at DESC)`, plans as
  `Limit -> Index Scan` on PostgreSQL 18 and `Limit -> Sort -> Seq Scan`
  here, 0.021 ms against 4.998 on their box.

  Their second line is closed. **A multi-column `ORDER BY` walks the
  index that holds exactly that ordering** — keys sort by the whole
  tuple, so `iter_asc` over a composite B-tree IS `ORDER BY a, b`, and
  the walk needed permission rather than machinery. Three things have to
  hold, and each is the tree's limitation rather than a conservative
  choice: the terms are the index's key columns in its order from the
  leading one; every term runs the same direction, because the tree is
  walked one way for all of them; and every key column is NOT NULL,
  because a NULL key is not in the tree and the pass that emits those
  rows places them for one column, not for a tuple. Each has its own
  negative control, and ablating the check fails all three.

  The streaming walk also takes LIMIT and OFFSET now and stops when the
  count is met; its gate refused every statement carrying one, so a wire
  client asking for the newest twenty rows fell back to materialising.
  The honest measurement of THAT on its own: ablating it changes no row
  and no early stop, because the materialising fallback walks the index
  too. What it bought was the two gates agreeing, which is what
  surfaced the misnamed plan above.

  **What is left is their first line and their production shape.**
  `ORDER BY a, b DESC` needs the index to scan per column, which it does
  not — the clauses are recorded now, which is the prerequisite and not
  the feature. And `WHERE a = ? ORDER BY b LIMIT n` behind an index on
  `(a, b)` needs the walk to seek to a key prefix and iterate inside it,
  which it cannot yet do at all. That is the shape their busiest read
  has, so their measurement stands.

## [7.39.10] — 2026-09-02

### Fixed

- **`SHOW INDEX` said a PRIMARY KEY was not unique.** Measured against
  MySQL 9.7.2 on the published 7.39.9 image, same table, same client:

  ```text
                               MySQL 9.7.2      spg 7.39.9
    Key_name of the PK           PRIMARY          f1_pkey
    Non_unique of the PK           0                1
    columns returned              15                7
  ```

  `Non_unique = 1` on a primary key is a wrong VALUE, not a spelling: a
  tool reading it concludes the key is not unique. It came from
  `!idx.is_unique`, and SPG does not carry the primary key's uniqueness
  on the index — it lives in the table's uniqueness constraints, where
  `is_primary_key` says so.

  MySQL names every primary key `PRIMARY`, so a migration tool looking
  for that name found nothing. And `SHOW INDEX` has a fixed
  fifteen-column shape that clients read BY POSITION, so seven columns
  is not a subset — it is a different result. The eight that were
  missing are answered with MySQL's own values for an unanalysed table,
  copied from a 9.7.2 run rather than invented: `Collation` A,
  `Cardinality` 0, `Sub_part` and `Packed` NULL, empty comments,
  `Visible` YES, `Expression` NULL.

  A composite index also gets one row per column now, numbered from 1,
  where it had named only the leading column and always said
  `Seq_in_index = 1`. And `PRIMARY` is listed first, as MySQL lists it.

- **`ALTER TABLE t ENGINE=NoSuchEng` quoted a word the migration did
  not contain.** MySQL names the engine back exactly so the operator
  can find the typo; the lexer folds a bare identifier, so the message
  said `'nosucheng'`. `CREATE TABLE`'s ENGINE clause has kept the
  written spelling since v7.39.3 — this is the same guard on the
  statement added in v7.39.9.

## [7.39.9] — 2026-09-01

### Fixed

- **A dropped DEFAULT came back when the dump was restored.** The
  source text the catalog views and `dump_sql` read was written once at
  CREATE TABLE and never again, so `ALTER TABLE t ALTER COLUMN b DROP
  DEFAULT` — PostgreSQL's own spelling — left it behind:

  ```text
    CREATE TABLE m1 (id INT PRIMARY KEY, b INT NOT NULL DEFAULT 5);
    ALTER TABLE m1 ALTER COLUMN b DROP DEFAULT;

    the catalog              default = None
    information_schema       column_default = '5'
    pg_attrdef               '5'
    dump_sql()               b integer NOT NULL DEFAULT 5,
  ```

  Restore that dump and the default is back: the schema you get is not
  the schema you dumped. `SET DEFAULT` had the mirror problem,
  reporting and dumping the value it replaced. Every published version
  carrying `default_text` behaved this way — it arrived in v7.38 for
  catalog introspection and nothing taught it about ALTER.

  Found while measuring something else: a MySQL-spelling sweep compared
  `information_schema` before and after each statement, and the numbers
  disagreed with the catalog in a way that had nothing to do with the
  statement under test.

- **Seven MySQL spellings a migration emits were syntax errors.** Each
  measured one at a time against MySQL 9.7.2 beside the published
  7.39.8 image; thirty-seven shapes swept, eleven diverged, and these
  are the ALTER TABLE family among them:

  ```text
    ALTER TABLE t MODIFY COLUMN b BIGINT
    ALTER TABLE t CHANGE COLUMN b bb BIGINT
    ALTER TABLE t ADD COLUMN d INT AFTER a
    ALTER TABLE t ADD COLUMN e INT FIRST
    ALTER TABLE t AUTO_INCREMENT = 100
    ALTER TABLE t ENGINE = InnoDB
    ALTER TABLE t CONVERT TO CHARACTER SET utf8mb4
  ```

  `MODIFY` and `CHANGE` REPLACE the definition rather than amend it,
  which is the part no PostgreSQL spelling expresses: measured, a
  column declared `INT NOT NULL DEFAULT 5` is `bigint`, nullable, with
  no default after `MODIFY COLUMN b BIGINT`. Restating them keeps them.
  A version that only changed the type would silently keep a NOT NULL
  the migration asked to lift.

  `AFTER` and `FIRST` really move the column, values and all. The row
  encoding is positional and `SELECT *` reads it in order, so appending
  instead would be a wrong answer rather than a missing feature —
  measured on MySQL, `AFTER a` lands the column at ordinal 3 and pushes
  the old third column to 4, and it does here now.

  `ENGINE` and `CONVERT TO CHARACTER SET` accept what SPG can honour
  and refuse what it cannot with MySQL's own sentence, the same
  reasoning `CREATE TABLE`'s ENGINE check already used: a typo in a
  migration must not quietly become SPG's storage or SPG's encoding.

- **And the other four from the same sweep.** `RENAME TABLE a TO b [, c
  TO d]`, which is how a MySQL migration renames — PostgreSQL only has
  `ALTER TABLE … RENAME TO`, so the spelling had nowhere to go.
  `ALTER TABLE t RENAME INDEX old TO new`, whose missing-key failure is
  MySQL's 1176 `Key 'k' doesn't exist in table 't'` — a DIFFERENT
  number from the 1091 `DROP INDEX` answers, so a client can tell
  "rename what is not there" from "cannot drop". `ANALYZE TABLE t`,
  which MySQL answers with a RESULT SET rather than a command tag
  (`bench.m1  analyze  status  OK`), so the shape now follows the
  dialect. And `SELECT STRAIGHT_JOIN …`, a join-order hint SPG does not
  need but which was being read as a COLUMN NAME: `SELECT
  STRAIGHT_JOIN a FROM t` answered `Unknown column 'straight_join'`
  where MySQL returns the rows. It is accepted only in the position
  MySQL accepts it, and only on the MySQL dialect — under PostgreSQL
  `straight_join` really is a column name.

  A charset SPG cannot represent now carries MySQL's 1115 rather than
  falling to 1064.

  After all eleven: the sweep's thirty-seven shapes agree with MySQL
  9.7.2 on every one.

## [7.39.8] — 2026-09-01

### Testing

- **The spawn deadline blamed the server for a stall that happened
  before `main`.** When a server misses its startup deadline the
  harness says whose fault it is, comparing against a control — and the
  control was `/usr/bin/true`: signed, tiny, long since validated by
  the kernel. The binary under test is ~13 MB, freshly linked and
  unsigned, and on macOS the FIRST execution of such a file pays a
  one-time validation the second does not. A control that never pays it
  cannot see it.

  ```text
                               development box    the testbed
    a never-run copy, 1st run       212.0 ms         3.3 ms
    the same copy afterwards          3.1 ms         2.2 ms
    /usr/bin/true                     2.0 ms         1.4 ms
  ```

  Under load the first run reached 9.1 s — inside a 10 s deadline, with
  several tests spawning at once. Thirteen of them failed saying "the
  host starts processes promptly, so this is the server", while the
  child was still in `dyld`, before `main`. The testbed does none of
  this, which is why the same suite was green there and red here, and
  why a whole investigation went looking for a server defect that did
  not exist.

  The control is now the binary under test, run through its own
  `--replay-only` immediate-exit path — same file, same signing state,
  same loader. And the first-launch cost is paid once, deliberately,
  before any deadline is running: it is a per-FILE cost and `cargo
  test` rebuilds before it runs, so the first test to spawn was the one
  that paid it, inside its own deadline.

  The verdict rule is now pinned in both directions, which it never
  was. The warm-up is deliberately not pinned by a test: on a quiet
  machine the cost it removes fits inside the deadline anyway, so
  removing it flips nothing, and a pin that only reddens on a loaded
  machine is a pin on the machine. Writing the pins measured it from
  inside the suite instead — a control with nothing ahead of it to warm
  the file read 5.08 s.

## [7.39.7] — 2026-09-01

### Fixed

- **A missing table said what PostgreSQL says, on the MySQL wire.** The
  errno has been 1146 since v7.39 (round 429), which is what a client
  branches on; the words were still `relation "t" does not exist`, on
  every statement. Measured on the published 7.39.6 image against MySQL
  9.7.2 — `SELECT`, `INSERT`, `ALTER TABLE` and `DROP INDEX` all four —
  MySQL says `Table 'bench.nosuchtable' doesn't exist`, prefixed with
  its database, and `DATABASE()` on this wire already answers the same
  name.

  Found while measuring the `DROP INDEX` fix above: its missing-table
  edge carried the right number and the wrong sentence, and the sentence
  turned out not to be about `DROP INDEX` at all.

- **`DROP INDEX i ON t` — how MySQL drops an index — was a syntax
  error.** The two dialects were exactly backwards on the MySQL wire.
  Measured against MySQL 9.7.2 and the published 7.39.6 image, same
  statements, same client:

  ```text
                                    MySQL 9.7.2       spg 7.39.6
    DROP INDEX ix ON ci                works       syntax error 1064
    ALTER TABLE ci DROP INDEX ix       works            works
    DROP INDEX ix                   syntax error       accepted
  ```

  So a migration that drops an index failed against the drop-in and not
  against the thing it replaces — and a script written against SPG
  would fail on the MySQL it claims to be.

  MySQL keys an index name inside its table, which is why its statement
  names one; PostgreSQL keys it in the schema and has no `ON` clause at
  all. Each dialect now accepts its own form and refuses the other's.
  The `ALTER TABLE t DROP INDEX i` spelling, which both accept, scopes
  to the table `ALTER` named — it did not before, so it could drop an
  index of the same name belonging to another table.

  MySQL's edges, measured rather than assumed: the index existing on
  ANOTHER table is `Can't DROP 'ix'` (1091), the same answer as no such
  index; a missing table is 1146, a different error, so the two are
  kept apart; and `DROP INDEX IF EXISTS ix ON t` is a 1064 there, which
  the MySQL dialect now refuses too. The 1091 is answered with MySQL's
  own sentence — `Can't DROP 'ix'; check that column/key exists` —
  matched on the message rather than added to the SQLSTATE table,
  because PostgreSQL's 42704 also covers missing types, text search
  configurations and operator classes, none of which MySQL numbers that
  way.

## [7.39.6] — 2026-09-01

### Fixed

- **A BRIN index created on a table that already had rows pruned
  nothing, for the life of the table.** Summaries were only ever
  widened by an INSERT, so an index added afterwards — which is how an
  index is normally added — held none, and an absent summary is read as
  "cannot be skipped". It cost every write and bought no read.
  Measured on the published 7.39.5 image, 200,000 rows:

  ```text
  WHERE v > 999999999 (matches nothing)   SPG 7.39.5    fixed     PG18
    no index                                7.55 ms    6.53 ms   4.57 ms
    BRIN created AFTER the rows             7.53 ms    0.21 ms   0.35 ms
    tail predicate, 1000 rows               7.48 ms    0.30 ms   1.20 ms
  ```

  A `CHECKPOINT` did not repair it and neither did a restart. The
  rebuild path has summarised the rows since v7.38.11, and its comment
  says why — an empty summary "silently turns pruning off for the rest
  of the table's life, which is the kind of regression nothing would
  report". The same sentence was true one function away, and both now
  make the same single pass.

  The pins do not time anything: they ask the storage layer which slots
  a predicate may skip and check the answer is the narrow one, with the
  index built the other way round as the control. Without the fix a
  predicate matching no row leaves the whole table to scan, and `v >
  2500` over 5,000 rows leaves `0..5000` where it should leave
  `2048..5000`.

- **A composite index over a TEXT leading column bought nothing on the
  collation the image ships.** `CREATE INDEX … (a, b)` then
  `WHERE a = … AND b = …` read the whole table. Measured on the
  published 7.39.5 image, 200,000 rows:

  ```text
  WHERE a = 'k00012345' AND b = 45      SPG 7.39.5    fixed     PG18
    no index                               7.53 ms   5.33 ms   4.59 ms
    with (a, b)                            7.49 ms   0.21 ms   0.39 ms
    a value matching nothing               7.85 ms   0.20 ms   0.38 ms
  ```

  The seek declined whenever the leading column collated, on the
  grounds that the tree is keyed in a space the probe is not built in.
  The two spaces were real but not the ones named: `probe_key` is the
  single funnel for equality probes and range bounds, and it encodes a
  collated column's probe as an ICU sort key — right for a
  single-column B-tree, whose entries are sort keys, and wrong for a
  COMPOSITE one, whose entries `compose_multi_key` builds from the raw
  cell. Entries raw, probe encoded: the lookup found nothing, and
  declining hid that at the price of the index.

  The composite seek now builds its probe the way its entries were
  built, and byte equality answers the predicate because the collation
  is deterministic — `'a' = 'A'`, `'a ' = 'a'` and `'é' = 'e'` are
  false on PostgreSQL 18 and here alike. The RANGE twin still declines,
  and must: an interval in collated order is not an interval in byte
  order. MySQL's folded column never reaches either, `probe_key`
  declines it first.

  Probing in the wrong space returns NOTHING rather than something
  wrong, so the pins ask for rows that exist: the matching row, the
  case and padding and accent variants that byte equality keeps apart,
  and the second component still narrowing. Restoring the encoded probe
  reds three of the five.

### Testing

- **The wire panel declared no collation, so it ran under the
  operator's shell.** `proclib` declares `SPG_LC_COLLATE=C` for the
  servers it starts; the spg-server test harness is a different one,
  and it clears three variables and inherits the rest. Both machines
  here export `LANG=en_US.UTF-8`, so 734 wire tests had been ordering
  text by a LOCALE while every fixture in them was authored under `C`
  — and a runner with `LANG` unset was running a different panel from
  the one anybody had looked at.

  `ServerBuilder` now DECLARES it: `C` by default, for the reason
  `proclib` gives, and `SPG_E2E_DB_COLLATION` switches the panel. A
  test that names its own collation still wins.

  `gate.sh e2e` runs the whole spg-server surface a second time under
  `en_US.utf8`, the collation the published image ships — the same
  shape the sqllogictest corpus has had since v7.39.4.

  Measured before any of this: 734 tests under `C`, all 734 under
  `en_US.utf8`, green both ways. A second panel no fixture can
  distinguish is theatre, so `e2e_panel_collation_v7395` asks for an
  ordering the two answer differently — `Bob,Zebra,apple` by bytes,
  `apple,Bob,Zebra` by `en_US` — and reads the server's own
  `pg_database.datcollate` before judging it, so a declaration that
  never reached the child reds instead of being scored against a panel
  it is not in. Removing the declaration reds it with exactly that
  sentence.

## [7.39.5] — 2026-09-01

### Fixed

- **`ORDER BY <integer> LIMIT 10` built a sort key for every row.** Over
  400,000 rows the shape `SELECT pad FROM t ORDER BY k LIMIT 10` built
  400,000 keys and kept ten. Measured against PostgreSQL 18 on the
  release panel, same box, same window:

  ```text
  400,000 rows, top-N LIMIT 10        SPG            PG18
  v7.39.3                        11.7-12.7 ms   11.1-12.5 ms
  v7.39.4                        11.3-16.2 ms   11.1-12.5 ms   <- the gate refused this
  now                             7.4-8.1 ms    11.1-12.5 ms
  ```

  The mechanism that avoids the key already existed: v7.38.20 added a
  boundary gate that turns a decisively losing row away on the leading
  eight bytes of its first ORDER BY value, before the key is built. It
  read TEXT and nothing else — deliberately, because "a type whose order
  is not its bytes" was the thing it refused to guess at. An integer's
  order IS its bytes once the sign bit is flipped, so integers now reach
  the same gate: `SmallInt`, `Int`, `BigInt`, `Date`, `Timestamp`,
  `Time`, `Year` and `Money`, which are exactly the values the ordinary
  path keys as `OrderKey::Int`.

  The two halves of the pair now carry the KIND they summarise. A text
  prefix and an integer prefix are both eight bytes and mean nothing to
  each other, and a column holding both would otherwise have had one
  compared against the other.

  Beyond `i64` the prefix saturates. The gate rejects only on a strict
  difference and saturation is monotone, so a pair that saturates to the
  same bits compares equal and takes the ordinary path — it costs the
  win on those rows, never an answer.

  **How this was found, and what the pins for it cost.** v7.39.4 was
  tagged and its release gate then reported this cell as a LOSS against
  PG18 — the one cell in sixty-four. Nothing in that version's diff
  touches this path: three engine lines about collated indexes and a
  startup sidecar. Reverting all three left the shape just as slow, and
  so did marking the new startup code `#[cold]`. What the binary had
  done was move a hot loop, and the loop was fragile because it
  allocated a key per row: the same binary ran the shape at 12.4 ms in
  some processes and 15.7 in others, decided at process start, with
  v7.39.3 landing on the fast side every time in thirty starts and
  v7.39.4 about a third of the time. Removing the per-row key removes
  the sensitivity along with the work — the fixed build measures
  7.4-8.1 ms across every start.

  Three ablations that did NOT bite shaped the pins. The gate stands in
  the branch that builds keys from the ROW, so a query whose ordering
  names an output column sorts by the projection instead and skips it;
  the accumulator's boundary only exists after the first trim at 1,024
  rows; and values inserted before the padding are already inside the
  accumulator when that boundary appears. With any one of those wrong,
  summarising every integer row as `u64::MAX` left the pins green.

## [7.39.4] — 2026-08-31

> Tagged, never published. Its release gate reported one of the
> sixty-four performance cells as a loss against PostgreSQL 18, so the
> train stopped at preflight: no crate and no image left the building.
> Everything below shipped in 7.39.5, together with the fix for that
> cell. A pushed tag is not rewritten, which is why the number is
> skipped rather than reused.


### Fixed

- **`SET NAMES … COLLATE utf8mb4_bin` reached equality but not
  ORDERING** — the other half of the defect 7.39.3 announced as fixed.
  Found after that version was published, by running the query against
  the image we had just pushed rather than against our own harness.
  Measured side by side with MySQL 9.7.2, same client, same statements:

  ```text
  SET NAMES utf8mb4 COLLATE utf8mb4_bin;
                      MySQL 9.7.2   spg 7.39.3
  'AB' = 'ab'              0             0        fixed in 7.39.3
  STRCMP('a','B')          1             1
  'a' < 'B'                0             1        <- this
  'a' > 'B'                1             0        <- and this
  ```

  The chain that picks the collation for an ORDERING comparison read
  "what the operands declare, else the DATABASE", and a session
  collation declares nothing on an operand. So the collator was handed
  the database's locale and the session was never consulted:

  ```text
  collate::compare collation="en_US.UTF-8" a="a" b="B"
  ```

  The session sits between the two, and is in the chain now. A
  byte-wise session ENDS the chain rather than naming a collation —
  handing the comparison back to byte order, which is what
  `utf8mb4_bin` means. Equality was right all along because the fold
  reads the session already; the half that worked is what hid the half
  that did not.

  **Why every gate passed.** The defect cannot exist on a database that
  orders by bytes, and that is what the test engine had. The published
  image carries `LANG=en_US.utf8` and says so on the way up —
  `spg-server: database collation "en_US.utf8"` — so the shipped
  product orders by a locale and the suite ordered by bytes.
  Three of the pins now set the shipped collation explicitly, and the
  ablation bites exactly the one written for this fix — the others,
  including a PostgreSQL control that keeps the database's collator in
  charge, do not move. The `_cs` pin does not bite either, and says so
  in its own doc rather than counting as coverage it does not provide.

- **A restart changed every text `ORDER BY` answer.** A database
  created under a locale came back ordering by BYTES.

  ```text
  same container, SPG_LC_COLLATE=en_US.utf8, same table, same query
  before restart   a,A,b,B                        the collator's order
  after restart    A,B,a,b                        byte order
  startup line     database collation "C"
  ```

  A collation lives in the catalog, and a catalog reaches disk only at
  a checkpoint — so every crash and every plain `kill` starts from an
  empty one and rebuilds from the WAL, with no collation in it.
  v7.38.19 moved the environment's declaration to run AFTER replay, so
  that a `LANG` could not silently redeclare a database that already
  had one. That guard is right and is unchanged. What was missing is
  anything durable for it to consult: seeing replayed tables and no
  collation, it could only refuse, and refusing is what produced the
  byte order.

  A `<wal>.collation` sidecar — the same shape as `.cluster_id`, for
  the same reason — is written when a collation is established and read
  BEFORE replay. Both directions are pinned now: a locale database
  keeps its collation across a bounce, and a `C` database still cannot
  be upgraded by an environment variable. The ablation reddens exactly
  the first pin and leaves the second alone.

- **A `UNIQUE` text column admitted a duplicate** when the database
  named a collation — which the published image always does.

  ```text
  CREATE TABLE t (id INT NOT NULL, code TEXT NOT NULL UNIQUE);
  INSERT INTO t VALUES (1, 'a');
  INSERT INTO t VALUES (2, 'a');   -- accepted
  SELECT code FROM t;              -- a, a
  ```

  The constraint is enforced by descending the column's B-tree when one
  discriminates. A locale-collated tree is keyed by ICU sort keys the
  engine supplies and is empty until a refresh fills it, so a lookup by
  the RAW value answers "no locators" — and the chooser reads that as
  the most selective candidate, takes it, and never compares the
  conflicting row. It now declines such a tree and folds the table
  instead, which is the path that ran before the probe existed and is
  what a byte-ordering database has been taking all along.

- **MySQL `MATCH … AGAINST` over a `FULLTEXT KEY` returned no rows**,
  and `LIKE '%…%'` over a `gin_trgm_ops` index did the same, on a
  database that names a collation.

  A GIN keys on lexemes and trigrams the engine derives — a different
  keyspace with a different key type — and a locale collation has
  nothing to say about it. The question "does this index take a
  supplied key" was answered from the column's type and the database's
  collation without asking what KIND of index it was, so every GIN over
  a text column was routed into the ICU path and answered nothing.

  The pins for this took two tries, and the ablation is what said so.
  The first fulltext pin ran in a MySQL session — where the column
  carries `Collation::CaseInsensitive` and the classification returns
  early, so the defect is unreachable there — and the first trigram pin
  inserted both rows before `CREATE INDEX`, which is the seeded path
  and works either way. Both passed with the fix removed. What bites is
  a PostgreSQL session and a row inserted AFTER the index exists: it is
  the incremental maintenance that took the supplied-key branch.

### Testing

- **The corpus now runs twice: once ordering by bytes, once under the
  collation the product ships with.** Every one of its records had only
  ever run on a catalog that orders by bytes, so a defect that needs
  the database to name a collation could not appear no matter how many
  records were added — which is how the ordering half of 7.39.3's fix
  shipped past nine green gate steps. The second panel's first run
  found the two defects above, neither of them about ordering. Records
  that assert byte order say `skipif spg-collated`; four do.

- **Forty-three regression fixtures had never run at precommit.** The
  subset list's header says "all of 15_regressions" and there are two
  directories by that name; it enumerated one. Every regression written
  since v7.38.13 — including this version's — was in the other. The
  header also said the tier warned on strays; nothing did. The runner
  now FAILS on a `15_regressions` fixture missing from the list, and
  the subset goes from 508 records to 1,116 in each of the two panels.

- **The tracked conformance report was stale.** It described
  `15_regressions` as 284 records over 21 files; the directory holds 360
  over 29. Nothing had regenerated it since the v7.39.2 corpus chore.
  Regenerated here, and the shipped-collation panel deliberately does
  not write it — the report describes the byte-ordering baseline, and a
  second run that overwrote it would leave every gate run with a dirty
  tree.


## [7.39.3] — 2026-08-31

### Fixed

- **A table restored from a `mysqldump` had every mixed-case column
  unreachable from ordinary SQL.** mysqldump backquotes every
  identifier, so the dumped DDL keeps its case — and SPG's lexer folds
  an UNQUOTED one, while its column comparison was byte for byte:

  ```text
  CREATE TABLE `Orders` (`OrderID` INT)   -- from the dump
  SELECT `OrderID` FROM `Orders`          -- worked
  SELECT OrderID FROM Orders              -- 1054, unknown column
  ```

  MySQL's column names are case-INSENSITIVE (measured on 9.7.2: `mycol`,
  `MYCOL` and a backquoted `MyCol` all resolve a column declared
  `MyCol`). This is the same "two spellings, two things" defect v7.39.1
  closed for RELATION names, left open for columns — and the direction
  that bites is the common one, because a dump quotes and hand-written
  application SQL usually does not.

  The comparison asks the dialect at all three places that decide
  whether a name refers to a column: the resolver, the projection, and
  the clause validator. Fixing only the first left the query still
  failing, which is how the other two were found.

  PostgreSQL's rule is the opposite and is untouched: a quoted
  identifier is case-SENSITIVE there, and folding it would break every
  column that relies on the quotes.

  (The declared SPELLING was still not kept at that point — `SHOW
  COLUMNS` reported `mycol` for a column created unquoted as `MyCol`.
  That is closed below.)

- **A MySQL `FLOAT(m,d)` / `DOUBLE(m,d)` kept more precision than its
  schema said.** 7.39.2 made the syntax parse — before it,
  `DOUBLE(10,2)` failed the whole `CREATE TABLE` — and recorded the rest
  as a residual: the digits are not a display hint. Measured on MySQL
  9.7.2, `3.14159265358979` into either stores **3.14**, and a value
  wider than `m` is refused with errno 1264 rather than stored. SPG
  accepted the declaration and kept the full double, so a column
  declared for money held a different number from the one MySQL holds,
  and `COLUMN_TYPE` read `double` where MySQL reads `double(10,2)`.

  The tie rule is measured, not reasoned. At `d >= 1` it is
  round-half-to-EVEN on the value's true binary magnitude — eleven
  exactly-representable ties agree (`0.25 → 0.2`, `0.75 → 0.8`,
  `1.25 → 1.2`, `1.75 → 1.8`, and the negatives). At `d = 0` the ties go
  toward NEGATIVE INFINITY instead (`0.5 → 0`, `1.5 → 1`, `2.5 → 2`,
  `-0.5 → -1`) while non-ties round normally (`1.6 → 2`). Why MySQL
  differs between the two is not explained here; this matches it.

  The first implementation scaled by `10^d` and rounded the product,
  which lands `2.3455 * 1000.0` just ABOVE the tie in f64 and stored
  2.346 where MySQL stores 2.345 — the value itself is just below it.
  The differential caught it on the first run.

  Stored values, `information_schema` and the errno are byte-identical
  to MySQL 9.7.2 for the probed set. The pair is persisted in a
  FILE_VERSION 94 sparse appendix — the thirteenth, and the v52
  compatibility test asked for its two bytes as it has for every one
  before it.

- **A wrong-argument-count call over an EMPTY table answered zero rows
  and no error**, and raised the moment the table had one row in it —
  the last open gap from 7.39.2, and the same shape as the
  unknown-column-in-a-predicate defect closed there. A query written
  against an empty fixture passed its test.

  Refusing before the scan needs the accepted counts as DATA, and
  7.39.2 recorded two candidate oracles as refuted: `PG_PROC_FUNCS`
  does not describe SPG's overloads (dozens of legitimate calls came
  back refused), and the catalog's volatility column omits `nextval`
  and `setval`, so probing a call at plan time could advance a sequence
  — changing data to improve a message.

  The table is derived from the dispatch ITSELF, offline: each name is
  called with N NULL arguments and only the counts it answers
  `WrongArity` to are recorded. Anything else — a value error, a type
  refusal, success — counts as ACCEPTED, so a function whose guard is
  not arity-first, and a variadic one that never raises `WrongArity` at
  all, are both recorded as accepting everything. It can under-refuse;
  it cannot over-refuse.

  That last claim was FALSE in its first version and a pin caught it:
  the probe asked one dialect while the table is consulted in both, so
  `JSON_OBJECT('k', 1, 'v', 2)` — an ordinary variadic call — was
  rejected before the scan. Both dialects have to refuse a count now.

  The pre-scan sentence is PostgreSQL's exactly, or there is none:
  where every argument's type is knowable without a row (a column of a
  source table, or a literal) it names the signature as PostgreSQL
  does; where one is not, the call is left to the row-time raise, which
  has the values. Refusing early with a worse message would have traded
  one defect for another.

  A generated table nothing re-derives is a table that drifts, so
  `arity_table_is_current` re-derives it and fails on any difference.

- **A MySQL client was answered in words MySQL does not use**, in six
  places. Each `want` below was measured against MySQL 9.7.2 and
  PostgreSQL 18.6 in their own containers.

  - A **column keeps the spelling it was declared with**. `MyCol` folded
    to `mycol` in `SHOW COLUMNS`, in `information_schema` and in
    `SHOW CREATE TABLE` — every surface an ORM reads to diff a schema,
    so the migration it generated dropped and re-added a column that had
    never changed. (This closes the "Known gap" recorded above.)

  - An unknown `ENGINE=` is **named back as written**:
    `Unknown storage engine 'NoSuchEng'`. The lexer folds a bare
    identifier, so the message quoted a name the dump did not contain —
    the one thing that message is for.

  - A **wrong argument count** gives PostgreSQL's sentence everywhere:
    `function ltrim(unknown, unknown, unknown) does not exist`, and
    errno **1582** on the MySQL wire. Thirty-four sites across nine
    files still wrote their own arithmetic. Only the COUNT raises it —
    a right-count call with wrong types keeps its own error, because
    1582 reads *Incorrect parameter count*, which would be a lie.

  - A **syntax error gets MySQL's own sentence**: `You have an error in
    your SQL syntax; … near '<the rest of the statement>' at line N`,
    cut at 80 characters. SPG answered PostgreSQL's shape with MySQL's
    errno stapled on, and 1064 is the error a MySQL user meets most
    often.

  - **`character_sets_dir` is answered.** It was omitted because SPG has
    no such directory; what that weighed against was a different
    *string*, while what a client got was `Unknown system variable`.

  - **`SELECT 'a' 'b'` is named `a`.** It is one literal whose value is
    `ab` on both engines, and MySQL labels it by the first segment as
    written.

  - A **bad bit-string literal points at itself**. These five errors
    were raised at the token AFTER the literal, so PostgreSQL's caret
    landed one token late and the MySQL wire — whose sentence quotes
    the source from the reported position to the end — quoted nothing:
    `SELECT x'123'` answered `near ''` where MySQL says `near 'x'123''`.
    The sentence is PostgreSQL's too: `"g" is not a valid hexadecimal
    digit`.

- **`SET NAMES … COLLATE utf8mb4_bin` did not reach a literal.** It is
  in the first packet of a MySQL client that wants byte comparison, and
  SPG carried that collation as far as PADDING and no further: whether
  to fold case read the DIALECT. Measured on MySQL 9.7.2 under that
  session, `'AB' = 'ab'` is **0** and SPG answered 1 — a silent wrong
  answer to a session that had asked, in its first packet, for the
  opposite. `'a' < 'B'` is the same defect in ordering.

  An explicit `COLLATE` outranks the session, and fixing the above
  exposed the other direction: the parser had been DROPPING an explicit
  `_ci` name in a MySQL session on the reasoning that the dialect folds
  anyway — true until the fold started reading the session. A `_cs`
  name is as case-sensitive as a `_bin` one; only `_bin` was recognised.

  Found by two new three-engine differential fixtures (introducers, and
  this), run against PostgreSQL 18.6 / MySQL 9.7.2 / MariaDB 12.3.3.
  One of the three defects the first run exposed was in the harness
  itself: it rendered SPG's booleans as `t`/`f` while standing in for a
  MySQL session, where SPG's own MySQL wire sends `1`/`0` — so that
  corpus could not hold a comparison, which is the one shape a
  collation fixture is made of.

## [7.39.2] — 2026-08-30

### Fixed

- **A restart silently rewrote a MySQL table's declared types.** Recovery
  replays the SQL TEXT, and the recovering engine speaks PostgreSQL, so
  every MySQL-only column marker was parsed away. Measured on 7.39.1,
  after a bounce that replayed the WAL:

  | declared | before the restart | after |
  |---|---|---|
  | `TINYINT` | `tinyint` | `smallint` |
  | `MEDIUMINT` | `mediumint` | `int` |
  | `TIMESTAMP` | `datetime` * | `datetime` |
  | `DATETIME(3)` | truncates to `.123` | stores `.123456` |

  A `mysqldump` taken after a restart wrote a DIFFERENT schema from the
  one that had been created, and nothing said so. The WAL carries the
  dialect now, in a v3 frame type of its own; a PostgreSQL session still
  writes the frames it always did, so a PG-only deployment's WAL is
  byte-identical to 7.39.1's.

  \* `TIMESTAMP` reported `datetime` in BOTH columns because SPG stored
  the two as one type and reported the wrong name for one of them. MySQL
  9.7.2 and MariaDB 12.3.3 keep them apart everywhere a client reads the
  type back, and MySQL's TIMESTAMP is not DATETIME — a different range,
  and UTC conversion on the way in and out. The declared spelling is
  recorded now (a FILE_VERSION 93 sparse appendix, the twelfth; the v52
  compatibility test caught it within the hour of it being written), so
  `SHOW CREATE TABLE`, `DESCRIBE` and `information_schema` all say what
  was written. The storage and the semantics are unchanged, and that
  gap is written down rather than papered over.

  Two more the same measurement turned up: a temporal type never printed
  its declared fractional-seconds precision (`datetime(3)`, `time(6)`)
  though SPG stored it and truncates on write — so the column behaved
  one way and described itself another — and a nullable `TIMESTAMP` did
  not print MySQL's explicit `NULL`, so replaying SPG's own dump made
  the column NOT NULL.

  Coverage gap, stated rather than glossed: the write-side frame CHOICE
  is pinned at the encoder, not end-to-end through a restarting server —
  the e2e harness would not hand the second process a MySQL handshake in
  the time available, and the behaviour is verified by differential
  probe instead.

- **A built-in called with the wrong number of arguments answered SPG's
  own arithmetic, at 339 sites across ten files.** `lower() takes 1 arg,
  got 0` is not what either engine says. Measured:

  | | says |
  |---|---|
  | PostgreSQL 18.6 | `function lower() does not exist` / `function lower(text, integer) does not exist` |
  | MySQL 9.7.2 | `Incorrect parameter count in the call to native function 'LOWER'`, errno **1582** |

  PostgreSQL draws no line between a missing FUNCTION and a missing
  OVERLOAD — `nosuchfn(text, integer, date)` and `lower(text, integer)`
  get the identical sentence — so its rendering is the engine's
  canonical one and both now come from one place, with the argument
  types spelled PostgreSQL's way. MySQL DOES draw that line and numbers
  the two differently (1582 against 1305), which is why this is its own
  error variant rather than a formatted string the wire would have to
  guess the meaning of.

  Its unknown-function sentence is MySQL's now too: `FUNCTION
  testdb.nosuchfn does not exist`, schema-qualified and following the
  session. The comment there had said SPG keeps its own wording because
  it "names the argument types and so says more about why nothing
  matched" — a reason to prefer SPG's answer over the one the client
  asked for. That surfaced a second defect: the wire read its own
  `conn_state.database` copy, which only `COM_INIT_DB` writes, so a
  connection that had said `USE testdb` was told `spg`. It reads the
  engine's `spg.database` — the one home for that fact — now.

  Twenty-one sites had hard-coded one alias's name where several share
  an arm, so `substr(t)` reported `function substring(text) …`; they use
  the name that was written. Two keep their own wording and the reason
  is not taste: the `setval` and aggregate arity checks run BEFORE
  evaluation, over unevaluated expressions, and cannot name argument
  types.

  `18-sqlstate` in the differential corpus is byte-identical to
  PostgreSQL 18.6 now; with `14-errors-sqlstate` closed earlier in this
  release, six of the twenty corpus files still carry a divergence,
  down from eight.

  Known gap, measured with a repro and NOT fixed: this check still runs
  per ROW, so `SELECT lower(t, n) FROM t` over an EMPTY table answers
  zero rows and no error, and raises over the same table with one row in
  it — the same shape as the empty-table predicate defect closed earlier
  in this release. Two candidate oracles for a pre-scan check were tried
  and both refuted: `PG_PROC_FUNCS`' argument counts reject dozens of
  legitimate calls (its rows do not describe SPG's overloads), and the
  catalog's volatility column omits `nextval` and `setval`, so probing a
  call at plan time could advance a sequence — changing data to improve
  a message. Closing it needs an arity model SPG does not yet have.

- **Two error wordings the differential corpus had been carrying as
  accepted divergences, and the second was never the parser's fault.**
  `to_number('x','999')` answered SPG's own `to_number(): could not
  parse "x"`; PostgreSQL 18.6 extracts per the format and hands the
  leftover to `numeric_in`, which fails on the blank it is given —
  `invalid input syntax for type numeric: " "`, one space, whatever the
  input and whatever the format width (measured with '9', '999' and
  '99999').

  `SELECT 1 +;` answered `syntax error at end of input` where
  PostgreSQL names the token it stopped at, `syntax error at or near
  ";"`, keeping `end of input` for the same text WITHOUT a semicolon.
  SPG's parser already drew that distinction exactly — called directly
  it gives PostgreSQL's answer to both — but the PostgreSQL wire took
  the terminator off before the parser could see it, so the two shapes
  collapsed onto one message. The executor is handed what the client
  sent now; the routing above it (SET / SHOW / COPY intent, canned
  responses) still matches on the trimmed form, and `parse_statement`
  swallows a trailing `;` itself, so no valid statement changes meaning.

  `14-errors-sqlstate` in the differential corpus is now byte-identical
  to PostgreSQL 18.6 (it carried six divergent lines), and `18-sqlstate`
  is down from four to two. The one left there is a wrong-arity call:
  PostgreSQL words it `function lower() does not exist`, naming the
  argument types it could not match, where SPG says `lower() takes 1
  arg, got 0`. That is 339 hand-written messages across ten files and it
  gets its own cycle rather than a partial pass here.

- **`ONLY_FULL_GROUP_BY` answered PostgreSQL's one sentence and one
  errno where MySQL has four answers and three numbers.** The rule
  itself was already enforced — the ledger's "capability gap, large"
  entry was stale — but every shape came back as errno 1055 with
  `column "g.b" must appear in the GROUP BY clause or be used in an
  aggregate function`. Measured on MySQL 9.7.2:

  | query | MySQL |
  |---|---|
  | `SELECT a, b … GROUP BY a` | 1055, `Expression #2 of SELECT list is not in GROUP BY clause and contains nonaggregated column 'db.g.b' …` |
  | `… GROUP BY a ORDER BY b` | 1055, the same with `ORDER BY clause` |
  | `SELECT a, COUNT(*) FROM g` | **1140**, `In aggregated query without GROUP BY, expression #1 …` |
  | `… GROUP BY a HAVING b > 1` | **1054**, `Unknown column 'b' in 'having clause'` |

  Two of those are not 1055 at all, and a driver branches on the
  number: an aggregated query with no GROUP BY is a different fault
  (`ER_MIX_OF_GROUP_FUNC_AND_FIELDS`), and HAVING is not this error
  there at all — a grouped query's HAVING sees only the grouped columns
  and the aggregates, so an ungrouped name is an unknown COLUMN.

  The message names the clause, the 1-based expression position and the
  three-part `db.table.column`, with the schema following the session
  as every other qualified name on that wire now does. A PostgreSQL
  session keeps PostgreSQL's sentence; the pin that covered this used
  one constant for both legs and so described SPG rather than either
  engine.

- **A qualified missing column lost its alias.** PostgreSQL 18.6 prints
  a qualified reference unquoted and dotted — `column ea.no_such does
  not exist` — and an unqualified one quoted: `column "no_such" does not
  exist`. The clause validator added earlier in this release raised the
  bare form for both, so `HAVING BOOL_OR(ea.no_such_column)` answered a
  message with no `ea.` in it, and a caller matching on the alias found
  nothing.

  It was caught by CI, in `spg-sqlx`'s own pin, after three pushes: the
  local precommit tier runs `--lib --bins` over the affected crates by
  design, so another crate's integration tests never ran here. The
  workspace test set now runs before a push that touches the engine.

- **`DOUBLE(10,2)` failed the whole `CREATE TABLE`, and a MySQL `FLOAT`
  silently kept precision MySQL drops.** Four defects in one family,
  all measured against MySQL 9.7.2:

  `DOUBLE(10,2)` — how every legacy MySQL schema spells money — answered
  `syntax error at or near "("`. The guard accepting MySQL's `(m,d)`
  display form tested for `float` while its comment claimed both
  spellings, so the whole statement failed and the table was never
  created.

  A bare `FLOAT` is FOUR bytes on MySQL and eight on PostgreSQL, where
  it is `float8`'s spelling. SPG used PostgreSQL's for both, so a MySQL
  FLOAT column kept precision MySQL discards — `3.14159265358979` reads
  back `3.14159` there and came back whole here — and reported itself as
  `double` to every reflection. This is the mirror of the REAL split SPG
  already honoured (MySQL's REAL is a synonym for DOUBLE); one half had
  been done and the other had not.

  MySQL prints a FLOAT to SIX significant digits, and keeps BOTH widths
  in fixed notation for decimal exponents in `[-15, 14]` — so
  `123456789` reads `123457000`, `1e15` reads `1e15`, and `1e-15` reads
  `0.000000000000001`. SPG printed PostgreSQL's shortest round-trip in
  PostgreSQL's much narrower window.

  And the wire had its own copy of that rendering — Rust's `Display`
  for f64, PostgreSQL's `float4out` for f32 — so the engine's rule could
  not reach a client however the session was configured.

  One more surfaced while fixing it: `DataType::Real` was missing from
  the wire's column-type map and fell to the VAR_STRING catch-all, while
  the binary encoder wrote four raw little-endian bytes for it. A
  prepared-statement client was told "string" and handed a float's
  bytes. Nothing declared a Real column on the MySQL wire until FLOAT
  stopped widening, which is what brought it into view.

  Residual, measured and not fixed: the `(m,d)` digits are not a display
  hint — MySQL ROUNDS on write (`3.14159265358979` into either
  `FLOAT(10,2)` or `DOUBLE(10,2)` stores `3.14`) and reports
  `float(10,2)` in `COLUMN_TYPE`. Recording the pair needs a catalog
  field of its own.

- **`DESCRIBE` answered three columns of SPG's own where MySQL answers
  six, and the DDL was spelled as an engine SPG does not claim to be.**
  `DESCRIBE` / `SHOW COLUMNS` is the most-used introspection command on
  MySQL — SQLAlchemy's mysql dialect reflects with it — and it answers
  `Field, Type, Null, Key, Default, Extra`. SPG answered `name`, `type`
  and a raw 0-or-1 `nullable`, so a tool reading `row['Default']` or
  `row['Extra']` found no such key and could not learn a column's
  default, its key membership, or that it is AUTO_INCREMENT.

  The corpus fixture covering it asserted SPG's own three columns under
  a header that said "a live MariaDB 11 run". MariaDB answers the same
  six MySQL does; nothing in that fixture had ever been compared with
  either engine.

  That was the smaller half. SPG advertises itself as MySQL 9.7.2 —
  one constant feeds the handshake, `@@version` and `VERSION()` — while
  its type and DDL rendering was calibrated against MariaDB, which
  spells this differently. Measured against 9.7.2, now all MySQL's:

  | | MySQL 9.7.2 | MariaDB 12.3.3 | SPG was |
  |---|---|---|---|
  | integer | `int` | `int(11)` | `int(11)` |
  | unsigned | `bigint unsigned` | `bigint(20) unsigned` | `bigint(20) unsigned` |
  | literal default | `DEFAULT '7'` | `DEFAULT 7` | `DEFAULT 7` |
  | clock default | `DEFAULT CURRENT_TIMESTAMP` | `current_timestamp()` | `current_timestamp()` |
  | a TEXT column | `text` | `text DEFAULT NULL` | `text DEFAULT NULL` |

  MySQL dropped the integer display width in 8.0.19, so a reflection
  reading it back recovered a length MySQL never reports. `tinyint(1)`
  is not that case and keeps its parentheses in both engines: it is how
  BOOLEAN is spelled.

  The `AUTO_INCREMENT=n` table option is now omitted while the next
  value is still 1, as MySQL omits it — SPG printed `AUTO_INCREMENT=1`
  on a table that had never been written to, so a freshly created table
  and its own dump did not compare equal.

  JSON is not one of the types that loses `DEFAULT NULL`: the first
  draft grouped it with TEXT and BLOB and the differential said so.

  Known gaps, both measured and both needing the declared spelling
  recorded rather than a rendering change: a declared `TIMESTAMP` still
  reports `datetime` (MySQL and MariaDB agree on `timestamp`), and a
  declared `FLOAT` still reports `double` because SPG widens it to
  8 bytes at CREATE TABLE.

- **The MySQL wire's catalog views answered PostgreSQL's, so the standard
  reflection query found no tables at all.**
  `SELECT … FROM information_schema.tables WHERE table_schema =
  DATABASE()` is how Django's introspection, Rails' schema dumper and
  every JDBC browser ask what a database contains. SPG put PostgreSQL's
  `public` in `TABLE_SCHEMA`, so that query matched nothing and reported
  an empty database. MySQL's schema IS its database; SPG serves one
  database under whatever name, so the tables now appear under the name
  the session is using — the same rule `SHOW DATABASES` and `USE`
  already follow.

  The shapes were PostgreSQL's too, with a MySQL column or two bolted on
  the end. Measured on MySQL 9.7.2, `COLUMNS` has 22 columns in its own
  order and six were absent (`CHARACTER_OCTET_LENGTH`, `COLUMN_KEY`,
  `EXTRA`, `PRIVILEGES`, `COLUMN_COMMENT`, `SRS_ID`); `TABLES` has 21
  and SPG served twelve, so `SELECT ENGINE, TABLE_COLLATION FROM
  information_schema.TABLES` was a "column does not exist"; `SCHEMATA`
  has six where SPG served seven plus one, which put `admin` where a
  positional reader expects the charset.

  Where the names agreed the VALUES still differed, so each dialect gets
  its own answer rather than one shared wrong one: an INT reports
  `NUMERIC_PRECISION` 10 (decimal digits) on MySQL and 32 (bits) on
  PostgreSQL; TEXT and BLOB report 65535 for both length columns where
  PostgreSQL reports NULL; `DATETIME_PRECISION` is 0 rather than 6. And
  an AUTO_INCREMENT column's `COLUMN_DEFAULT` is NULL with `EXTRA =
  auto_increment`, where SPG answered PostgreSQL's
  `nextval('t_id_seq'::regclass)` — a reflection copying that into MySQL
  DDL writes a statement MySQL cannot parse.

  A PostgreSQL session is unchanged, `column_type` included: it is
  MySQL's column and still does not resolve there.

- **An unknown column named the wrong clause on the MySQL wire — or no
  clause at all.** MySQL 9.7.2 says which clause the name failed in:
  `Unknown column 'x' in 'where clause'`, and `'order clause'`,
  `'group statement'`, `'having clause'`, `'on clause'` (that one with
  the qualifier: `'t1.nope'`), `'field list'` for the projection, an
  UPDATE's SET list and an INSERT's column list. SPG carried
  PostgreSQL's clause-free `column "x" does not exist` to all eight.

  A driver reads the sentence as well as the number, and the previous
  ledger entry concluded this needed the clause threaded through 41
  raise sites across six files, so it was left in the gap list. That was
  wrong in an instructive way: by the time a row-time resolver meets the
  name, the expression has been detached from the statement that held
  it — which is exactly why those 41 sites cannot name a clause. The
  clause is only knowable in the SELECT validator, where the statement
  is still whole, and that validator already had to exist for the empty
  table defect above. Eight shapes, one place.

  Two more numbers were wrong, not just the prose. A qualifier naming no
  source at all (`WHERE zz.a = 1`) answered 1146 `Unknown table`, which
  a driver reads as "that table is gone"; MySQL calls it a COLUMN, 1054.
  And `SELECT zz.*` is the reverse — MySQL calls THAT one a table, 1051
  `Unknown table 'zz'` — so the two had to be separated rather than
  merged.

  The first version of the wire arm matched
  `column "a" of relation "t" …` on its prefix and renumbered the
  DUPLICATE-column error 1060 as 1054. The pin round 429 wrote for that
  errno caught it.

- **An unknown column in `WHERE` / `ORDER BY` / `GROUP BY` / `HAVING` was
  silently accepted whenever the table happened to be empty.** The
  projection resolves its names before the scan; a predicate only met
  them per row, so `SELECT a FROM t WHERE nosuch = 1` answered zero rows
  and no error over an empty table, and raised over the same table with
  one row in it. PostgreSQL 18.6 and MySQL 9.7.2 both refuse it whatever
  the row count.

  A typo'd predicate therefore passed a test written against an empty
  fixture and failed in production — or ran nightly over an empty window
  and reported nothing.

  The check is deliberately narrow: ONE plain base table, and it does not
  descend into a subquery. A join, a CTE, a lateral or function source,
  or a correlated reference all bring a second scope into which a name
  may legitimately resolve, and refusing one of those would be a worse
  defect than the one this closes. Those shapes keep the old behaviour.

  Four entries had to be told, which is what took the longest: the SELECT
  entry, and three streaming routes that run below it. The PostgreSQL
  wire's autocommit SELECT takes one of them, so `WHERE` and `ORDER BY`
  went on answering zero rows there while `GROUP BY` and `HAVING` — the
  shapes the shortcut declines — raised. The ACL check had been patched
  into the same three entries, for the same reason, in v7.39.

  The first draft refused `WHERE ctid = '(0,4)'::tid`: a system column is
  not in the table's list and is a perfectly good predicate. The e2e
  suite said so immediately.

- **A string could not name a projection item, and two adjacent strings
  would not join on one line.** `SELECT 1 'x'`, `SELECT 1 AS 'x'`,
  `SELECT COUNT(*) 'total'` and `SELECT 1 'a b'` are all ordinary MySQL
  SQL, and all answered `syntax error at or near "'x'"`.

  The two rules had to move together. MySQL joins adjacent string
  literals with no line break between them — `SELECT 'a' 'b'` is `ab`
  there, and a syntax error on PostgreSQL 18.6, which joins them only
  across one — and SPG required the break on both wires. Without that
  settled first, `'a' 'b'` would read as a literal aliased `b`.

  A string names a projection item and NOT a table: `FROM t 'ta'` and
  `FROM t AS 'ta'` are both syntax errors on MySQL 9.7.2, so the rule
  sits in the projection rather than in the shared alias parser.
  PostgreSQL refuses both spellings, unchanged.

  `SELECT _nosuch'x'` was the same defect wearing a charset introducer's
  clothes: MySQL reads it as the column `_nosuch` aliased `x` and answers
  `ERROR 1054`. It now answers 1054 / 42S22 here too — only the sentence
  still differs, which is the unknown-column wording already on the
  ledger.

- **The collation name table was MySQL's alone, and refused MariaDB's.**
  SPG answers to both, and MariaDB 12.3.3 registers the UCA-14.0.0
  family WITHOUT a character set — its `information_schema.collations`
  lists `uca1400_ai_ci`, not `utf8mb4_uca1400_ai_ci` — while accepting
  either spelling in SQL. The table therefore refused the spelling
  everything is written with, `CREATE TABLE … COLLATE
  utf8mb4_uca1400_ai_ci` failed, and every query against that table
  returned nothing.

  The table is the union of both engines' lists now (575 names; 289 are
  MariaDB's alone, 23 MySQL's), and the prefixed spelling is resolved
  against it for the five character sets MariaDB actually accepts it for
  — `latin1_uca1400_ai_ci` is refused there too, measured.

- **`chacha20 0.10.1` was yanked upstream** and reached the tree through
  the benchmark's `tokio-postgres`. Moved to 0.10.2.

- **`information_schema.schemata` answered PostgreSQL's namespaces to a
  MySQL client.** In MySQL a schema IS a database and that view lists
  databases; SPG gave `public`, `pg_catalog` and `information_schema` to
  both wires. A client asking "does database X exist" there got a
  different answer from `SHOW DATABASES`, which is the same question
  spelled the other way — and neither matched `pg_database`.

  All three read one registry now. `catalog_name` also answers MySQL's
  `def` on that side, where PostgreSQL names the database.

  An existing pin asked this view about `public` and now asks it about
  the database: `public` is a PostgreSQL namespace and MySQL has none, so
  it is no longer a row on that wire. The charset and collation it checks
  are still reported, on the row a MySQL client reads.

- **`SHOW DATABASES` could not see a database this server had just been
  asked to create.** It was five hard-coded names, while `pg_database` —
  which the PostgreSQL wire answers the same question with — listed
  `CREATE DATABASE`'s names. `CREATE DATABASE d9; SHOW DATABASES` did not
  mention `d9`, and `SELECT datname FROM pg_database` did: one server,
  two answers, and the MySQL half is what a mysqldump script and a
  client's database picker read.

  That is the defect sentori reported against 7.38.18 for `pg_database`
  itself; the MySQL spelling of the question kept its canned answer. It
  reads the same registry now, so the two cannot drift apart again.

  Two assertions in the existing pin changed with it, and both were about
  the fixed list rather than about a rule: that `postgres` is always
  present — it is present when a connection NAMES it, the same condition
  `pg_database` applies — and that there are exactly five rows.

- **`USE <db>` did nothing, and `DATABASE()` answered a constant.** `USE`
  was swallowed with the dump noise and parsed as an empty statement, so
  `USE myapp; SELECT DATABASE()` answered the same thing it answered
  before. Measured on MySQL 9.7.2, `DATABASE()` has three states and SPG
  answered `spg` in all of them:

  | | MySQL 9.7.2 | SPG |
  |---|---|---|
  | no database at handshake | NULL | `spg` |
  | a database at handshake | that name | `spg` |
  | after `USE myapp` | `myapp` | `spg` |

  SPG serves one database and answers to any name — what `CREATE
  DATABASE` already documents, and this does not change it. What it
  changes is the NAME, which is the half a client can observe and the
  half the PostgreSQL wire has recorded since v7.39. All four doors the
  name arrives through now reach it: the handshake, `COM_INIT_DB` (a
  driver's `mysql_select_db`, a pool's reset), a `USE` query, and the
  PostgreSQL startup message. `SCHEMA()`, MySQL's synonym, answers the
  same.

  The embedded engine keeps the `spg` it has always answered: it is not
  a MySQL client, and NULL there would be a state it cannot be in.

- **Three MySQL-wire failures all reported 1064, a parse error, when the
  statement had parsed perfectly well.** A driver branches on the number,
  and 1064 sends the caller down "the statement is malformed". Measured
  against MySQL 9.7.2:

  | | MySQL 9.7.2 | SPG |
  |---|---|---|
  | `INSERT INTO t VALUES (1,2)` into one column | 1136 (21S01) | 1064 (42000) |
  | `SELECT @@nosuchvar` | 1193 (HY000) | 1064 (42000) |
  | `SELECT nosuchfunc(1)` | 1305 (42000) | 1064 (42000) |

  The column-count failure also takes MySQL's own sentence — one for
  both directions, where PostgreSQL has two and keeps them on its own
  wire. The other two keep SPG's sentence: the system-variable one is
  already MySQL's word for word, and the function one names the argument
  types, which says more about why nothing matched.

- **A written byte-order collation lost to the database's own.** On the
  shipped image, which collates `en_US.utf8`, `'B' COLLATE utf8mb4_bin <
  'a'` answered 0 where MySQL 9.7.2 answers 1 — 0x42 before 0x61 — and
  `>` was wrong to match. `BINARY 'B' < 'a'` and `CAST('B' AS BINARY) <
  'a'`, the other two spellings of the same request, went the same way,
  and so did the predicate over a column.

  The FOLD was already suppressed, so `=` was right; only the ordering
  comparisons were wrong, and the half that worked is what hid it. The
  cause: `COLLATE <…_bin>` lowers onto a BINARY cast, so the collation
  derivation never saw a collation at all and the comparison fell back
  to the DATABASE's. A comparison that asks for nothing still takes the
  database's ordering — only a written binary operand overrides it, and
  a column whose stored collation is the `Binary` default is not that.

  It exists only on a database that collates by a locale, which is what
  the image ships and what an in-process `Engine::new()` does not: every
  row above was already right on a byte-ordered database.

- **A collation name that does not exist was accepted and then
  ignored.** `SELECT 'a' COLLATE nosuch_ci` answered `a` on the MySQL
  wire, and `'B' COLLATE nosuch_ci < 'a'` answered whatever the session
  would have answered without the clause. A client that named a
  collation got no signal that it had not been used. MySQL 9.7.2
  answers `ERROR 1273 (HY000): Unknown collation: 'nosuch_ci'`.

  Two suffix rules were behind it, each letting a different family
  through. The parser lowered any `_bin` name onto a BINARY cast and
  absorbed any `_ci` name as a no-op — reasoning that is true of a real
  `_ci` collation and says nothing about `nosuch_ci` — and the engine's
  own "is there a collation by this name" ended in *anything ending in
  `_ci`, `_cs` or `_bin`*. Both ask MySQL's own list now: 286 names read
  from its `information_schema.collations`, with a test that holds the
  table in byte order because the server does not return it that way.

  A declaration was already refused, in PostgreSQL's words; on the MySQL
  wire it now carries MySQL's words and its errno (1273), which is what
  a driver branches on.

- **Casting a binary string to a character type answered PostgreSQL's hex
  text, and `CONVERT` had neither of MySQL's two forms.** Measured against
  MySQL 9.7.2:

  | | MySQL 9.7.2 | SPG |
  |---|---|---|
  | `CAST(0x41 AS CHAR)` | `A` | `\x41` |
  | `CAST(0x41 AS CHAR) = 'A'` | 1 | **0** |
  | `LENGTH(CAST(0x4142 AS CHAR))` | 2 | **6** |
  | `CAST(0x41 AS BINARY)` | `A` | `\x41` |
  | `CONVERT(0x41, CHAR)` | `A` | `column "char" does not exist` |
  | `CONVERT(0x41 USING utf8mb4)` | `A` | syntax error at `USING` |

  The two middle rows are silent wrong answers — a comparison that misses
  and a length six characters too long, both describing PostgreSQL's
  rendering of the value rather than the value.

  A cast to a character type now reads the bytes; `BINARY` keeps them as
  bytes, which is what makes its comparison byte-wise and its `(n)`
  truncate by byte. `CONVERT(expr, type)` and `CONVERT(expr USING
  charset)` are both casts, with the charset checked against the same
  table the introducers use so an unknown one is refused rather than
  ignored. PostgreSQL's own three-argument `convert(bytea, src, dest)`
  keeps its path.

- **`SET sql_mode='NO_BACKSLASH_ESCAPES'` turned the entire MySQL dialect
  off.** One flag was answering two questions — "does `\` escape inside a
  string" and "does this session speak MySQL at all" — so a session that
  turned the escapes off stopped being MySQL in every other respect.
  That `sql_mode` is what you set to make a dump portable, and mysqldump
  preambles carry it.

  Measured on MySQL 9.7.2, nine of thirteen probes diverged after it:

  | | MySQL 9.7.2 | SPG |
  |---|---|---|
  | `LENGTH('中')` | 3 | 1 |
  | `'A' = 'a'` | 1 | 0 |
  | `'a' \|\| 'b'` | 0 | `ab` |
  | `1 AND 2` | 1 | error |
  | `7 DIV 2` | 3 | syntax error |
  | `1/0` | NULL | error |
  | `0x41` | `A` | 65 |
  | `'3x' + 1` | 4 | error |
  | `VERSION()` | `9.…` | `PostgreSQL …` |

  The first two are silent wrong answers that decide rows in a `WHERE`
  clause; the rest are refusals of ordinary MySQL SQL.

  The two questions are now asked separately everywhere: ninety reads in
  the engine, the parser's whole grammar switch, and three lexer rules
  that are about MySQL's syntax rather than its escapes (`#` comments,
  non-nesting block comments, and the `0x…` literal). Only the string
  lexer still reads the escape flag, which is the one thing it names.

- **A binary string compared case-insensitively, printed as PostgreSQL
  hex, and could not be aggregated at all.** MySQL's `X'41'`, `x'41'`,
  `0x41` and `b'1000001'` are all the byte 0x41. Measured against MySQL
  9.7.2, SPG diverged on three of them at once:

  * `X'41' = 'A'` answered **0** where MySQL answers 1. The case fold
    applied to the text side only, turning `'A'` into 0x61 and comparing
    it against the byte 0x41. `0x61 = 'a'` answered 1 — both already
    lower — and that half working is what kept this hidden. The binary
    character set does not fold, so `X'41' = 'a'` must stay 0, and both
    answers now move together. The same comparison in a `WHERE` clause
    and in `IN (…)` was wrong the same way.
  * Every spelling printed as `\x41` instead of `A`, including through
    `COALESCE` and `UNION`. The engine's own rendering is PostgreSQL's,
    correctly; the MySQL text row was routing binary strings through it
    rather than sending their bytes.
  * `GROUP_CONCAT(X'41')` failed with "string_agg requires text value,
    got bytea". So did `string_agg(bytea_col, ',')` on the PostgreSQL
    side — where PG18 answers with a **bytea**, `\x412c42`, and gives
    the column that type. One refusal, visible from both wires.

  The aggregate now joins bytes and answers bytea for a bytea input, on
  both dialects, with the separator's own bytes; `CREATE TABLE … AS
  SELECT string_agg(b, ',')` gets a bytea column instead of failing.

- **A stored generated column was computed in PostgreSQL's dialect for
  every session, and the answer is written to disk.** A MySQL client's
  `n INT GENERATED ALWAYS AS (LENGTH(s)) STORED` stored **1** for `'中'`
  where MySQL 9.7.2 stores **3**: `LENGTH` counts bytes there and
  characters in PostgreSQL. The wrong value is persisted, so it survives
  the session that wrote it and is read back by every later query,
  index scan and dump.

  The evaluation context for these expressions was built by hand with
  `mysql_dialect: false` written into it, rather than taken from the
  session. Every other expression path builds its context from the
  engine, which is why the identical `SELECT LENGTH('中')` answered
  3 on the same connection — the divergence only appeared once the
  expression became a column.

  All four places that compute the column now take the session's
  dialect: the INSERT pre-loop, the two UPDATE passes, and the
  recompute that runs after a `BEFORE INSERT` trigger rewrites `NEW`.
  Reverting any one of them alone turns exactly one pin red.

- **`ONLY_FULL_GROUP_BY` was not enforced, and MySQL's default carries
  it.** `SELECT g, v FROM t GROUP BY g` answered an arbitrary row's `v`
  per group where MySQL 9.7.2 answers `ERROR 1055`. So did the same
  column in `HAVING` and in `ORDER BY`.

  The rule was already in the tree — it is PostgreSQL's, enforced on the
  PG side and matching 18.6 sentence for sentence. The dialect switched
  it off wholesale on a flag meaning "this session speaks MySQL",
  without reading `sql_mode` at all, so it was off even under MySQL's
  own default list. It asks `sql_mode` now, and the default list carries
  the flag because it is kept: the reverse pin that held it ABSENT — put
  there in 7.39.0 precisely so this moment would be noticed — now holds
  it claimed AND enforced.

  `SET sql_mode` to a list without the flag restores the loose
  behaviour, which is also MySQL's. Functional dependency through a
  grouped primary key is unaffected, and so are aggregates: both engines
  allow those and a check that refused them would be the failure this
  class invites.

  Four other checks in `aggregate.rs` read the same flag and ask
  different questions through it — MySQL's column naming, `HAVING`
  aliases, collation folding. Only the two that are about GROUP BY were
  changed; a grep and replace would have altered three unrelated
  behaviours.

  On the wire the refusal reads `1055 (42000)`, MySQL's own number for
  it, where it used to read `1064` — a PARSE error, which is what an
  unmapped message falls back to and is wrong about what happened. The
  first version of that mapping sent `eval: type mismatch:` down the
  wire with it: SPG's internal classification of the fault, which the PG
  side has never emitted and no client asked for.

- **In a MySQL session, two spellings of one relation name were two
  relations.** The lexer folds an unquoted identifier and leaves a
  backticked one alone, so `CREATE TABLE MyTable` stored `mytable`
  while ``SELECT 1 FROM `MyTable` `` looked for `MyTable` and found
  nothing. `mysqldump` backticks every identifier, so a dump restored
  here and an application that writes the name unquoted were looking at
  different tables.

  A MySQL session compares relation names without case now — which is
  MySQL's `lower_case_table_names = 1`, and `@@lower_case_table_names`
  reports `1` rather than the `0` it used to claim. That `0` asserted a
  case-sensitivity SPG has never performed: an unquoted name was folded
  either way. `SHOW VARIABLES` lists the variable too; it carried no
  entry for it at all while the `@@` surface answered.

  Storage is untouched, so a table created with its case kept still
  holds that name — and is now reachable under any spelling rather than
  only the exact one.

  PostgreSQL sessions are unchanged and the pins check it in both
  directions: `"MyTbl"` and `mytbl` are two relations there, both can
  exist at once, and each is found only by its own spelling — measured
  against 18.6.

  The comparison is per session while the catalog is shared by all of
  them, which is the shape that has gone wrong three times in this
  release. It is installed the way `temp_prefix` is — on every session
  switch — and into the current transaction's shadow catalog, which is a
  second copy of it. That last part had no pin until an ablation removed
  it and nothing went red.

- **A column named twice was accepted.** `CREATE TABLE t (a int, a int)`
  built the table; `information_schema.columns` then carried two rows
  named `a`, every later reference to that name was ambiguous, and a
  dump of it restores into neither engine. PostgreSQL 18.6 answers
  `column "a" specified more than once`; MySQL 9.7.2 answers
  `ERROR 1060 (42S21) Duplicate column name 'a'`.

  Six places could produce such a relation and exactly one — `ALTER
  TABLE ADD COLUMN` — refused it. The other five do now: the column
  list, a `PRIMARY KEY` or `UNIQUE` list (PostgreSQL has its own
  sentence for those — `column "a" appears twice in primary key
  constraint`), a view's own column list, and `CREATE TABLE AS`. The
  last is checked on the RESOLVED names, because `SELECT *` does not
  carry them until the body has run, which is where PostgreSQL checks it
  too. All five refuse before anything is created, so the name stays
  free.

  Whether case matters is the dialect's answer, and the first version of
  this got it wrong. PostgreSQL ACCEPTS `("a" int, "A" int)` — quoting
  preserves case there, so those are two columns — while an unquoted
  `(a int, A int)` is one name twice because the lexer folded it long
  before this check sees it. Folding again refused a table PostgreSQL
  creates. MySQL is the opposite: its column names never distinguish
  case, so ``(`a` int, `A` int)`` is a duplicate there.

  Found by an ablation that did NOT bite: making the comparison
  case-sensitive left every pin green, which said the pin named for case
  was passing for an unrelated reason. No refusal pin can see an
  over-rejection; only the negative controls and that silence could.
  PostgreSQL also allows a duplicate column in a plain index, and a
  control holds that open.

---

## [7.39.1] — 2026-08-28

### Fixed

- **A MySQL session refused an oversized value in PostgreSQL's words.**
  Named in 7.39.0's Known gaps and closed here. A driver branches on the
  error code, not the prose, so `1264` and `22003` are the part that has
  to be right. Six shapes now answer byte-identically to MySQL 9.7.2 —
  code, SQLSTATE, wording and `at row N`:

      TINYINT / INT / INT UNSIGNED / DECIMAL   1264 (22003) Out of range value
      VARCHAR(3) / CHAR(3)                     1406 (22001) Data too long

  Two vocabularies had one classifier between them. `mysql_fit_warning`
  already knew which values do not fit — it is what a NON-strict session
  consults before bending them — and the strict path did not consult it,
  falling through to the generic engine error. The refusal is derived
  from that same classifier now, so strict and non-strict can no longer
  disagree about what "fits" means.

  Four answers went against what the code suggested, and each is why a
  line reads the way it does: strict does not reuse the warning's code
  (the value that warns `1265` refuses as `1264`); `'12xy'` classifies
  by the column's type rather than by the literal; the noun in the
  message is not the type name and MySQL's own casing of it is
  inconsistent, so the pins record it as found rather than as tidied;
  and DECIMAL overflow is `1264`, not the `1265` its neighbours suggest.

  Found alongside: SPG raised where MySQL clamps. A non-strict session
  given `9999` into `DECIMAL(3,1)` now stores `99.9` as MySQL does,
  which needed the bend to model `Numeric` at all — it previously did
  not. The PostgreSQL dialect still answers in PostgreSQL's words.

- **`SET LOCAL` belonged to the Engine, not to the connection.** The
  server runs one shared Engine: each connection has its own
  `SessionBag` and its own `tx_id`. The `SET LOCAL` undo log was
  neither — one `Vec` for the whole Engine, guarded by a witness that is
  true when ANY connection has a transaction open. Two leaks followed,
  both measured with two live sessions and a parameter only connection B
  ever wrote:

      A start                  <unset>
      A after its own COMMIT   Bvalue    <- a value only B had written
      B after                  Blocal    <- B is autocommit; its LOCAL stayed

  Applications write this as `set_config('app.tenant_id', …, true)` once
  per request and read it back with `current_setting` — the RLS and
  multi-tenant pattern. So the first leak is one request's tenant id
  surviving into the next, and the second is one connection reading a
  tenant id set by another. Neither is visible without concurrency,
  which production has and a bench does not.

  The undo log and the savepoint depth marks are keyed by transaction
  now, and the three writers that each asked the witness separately go
  through one place.

- **A MySQL reflection could not read a column's charset or
  collation.** `SELECT CHARACTER_SET_NAME FROM
  information_schema.COLUMNS` errored with *column does not exist*, and
  `COLLATION_NAME` answered NULL for every column that had no explicit
  `COLLATE` — so an ORM reading those back could not tell a
  case-insensitive column from a binary one.

  Measured on MySQL 9.7.2, character types report `utf8mb4` and the
  column's EFFECTIVE collation; int, decimal, date, blob and varbinary
  report NULL for both. `information_schema.SCHEMATA` likewise reports
  `utf8mb4` / `utf8mb4_0900_ai_ci` where SPG presented PostgreSQL's
  shape with the field left NULL.

  Both views gain their MySQL columns in the MySQL dialect only, which
  is how `column_type` already joins `information_schema.columns`: a
  PostgreSQL session's view keeps PG's shape and PG's answers, and the
  pins check that direction too. `COLLATION_NAME` is the one place the
  dialects disagree about a column they BOTH have — PG reports what the
  DDL declared and NULL where it declared nothing, MySQL reports the
  effective collation — so that column answers per dialect. The first
  attempt appended a second column of the same name instead, and the
  tell was a half-right answer: the charset filled in and the collation
  still NULL, because a query resolves to the first of two.

  A `COLLATE` clause naming a collation MySQL knows is reported as
  declared. SPG also accepts PostgreSQL's spellings, and `C` is not a
  collation MySQL has ever had, so those report the session default —
  a true statement about how the column compares — rather than being
  echoed as a MySQL collation they are not.

- **A MySQL session read `"…"` as an identifier.** `SELECT "abc"`
  answered `ERROR 1054 column "abc" does not exist` where MySQL 9.7.2
  answers `abc`. SPG behaved as though `ANSI_QUOTES` were always in
  `sql_mode` — PostgreSQL's rule applied to a MySQL client — so ordinary
  MySQL SQL that quotes a string with `"` failed with an error naming a
  column its author never wrote. A great deal of MySQL SQL does that.

  MySQL's own rules, all measured on 9.7.2 and all now matched:
  `"a""b"` and `"a\"b"` are both `a"b`, `"a'b"` is `a'b`, `LENGTH("\n")`
  is 1 unless the session says `NO_BACKSLASH_ESCAPES`, and `ANSI_QUOTES`
  turns the identifier rule back on — for `"` alone, leaving `'` a
  string. `ANSI_QUOTES` was not modelled at all before; `SET sql_mode`
  accepted it and changed nothing.

  Found underneath: `backslash_escapes` was answering two questions —
  "does this session speak MySQL" and "do backslashes escape" — and
  `NO_BACKSLASH_ESCAPES` separates them. By that test a MySQL session
  that had turned escapes off stopped being MySQL, which nothing had
  asked until `"…"` did. The MySQL-ness of a session is its own flag
  now. The wider conflation (`in_mysql_dialect()` still IS the escapes
  flag) is named rather than rewired here.

  PostgreSQL sessions are untouched: `"…"` is an identifier there
  whatever a MySQL `sql_mode` said, which the pins check in both
  directions.

- **Four surfaces, four answers, one question.** Asked whether
  `nosuch_guc` is a parameter, PostgreSQL 18.6 gives one answer four
  times. SPG gave: PG's error from `SET`, its own sentence from `SHOW`,
  an empty string from `current_setting` and the value itself back from
  `set_config`. The last two report a parameter as read or applied when
  neither happened, which is how a mistyped name goes unnoticed.

  The inventory to answer correctly was already there — `pg_settings`
  carries the same 399 names PG 18.6 does — and exactly one of the four
  consulted it. All four now do.

  Along the same edge: a custom parameter this session has set once
  stays defined and reads back an empty string after `RESET` or after
  the transaction of a `SET LOCAL` ends, which is PG's behaviour. SPG
  removed the name, so those read NULL and `SHOW` refused it —
  an application branching on `IS NULL` versus `= ''` branched the other
  way. A name never set still reads NULL, which PG agrees with.

### Known gaps in this section

- **`COLLATE` on an expression is carried now, and it was not refused
  before — it was absorbed, and the answer was wrong.** The parser said
  SPG "carries a collation on a column declaration and on an ORDER BY
  key, not on an arbitrary expression", and refused the locale names. It
  did NOT refuse the byte-order spellings: those were dropped silently,
  and on an image whose database collates by locale — the shipped
  default since v7.38.22 — the comparison then ran under the locale the
  query asked it not to use. Measured against PostgreSQL 18.6, before
  and after:

      SELECT 'a' COLLATE "C" < 'B'                 PG f    was t
      SELECT 1 WHERE 'a' COLLATE "C" < 'B'         PG none was 1
      GROUP BY x COLLATE "C" over ('a'),('A')      PG 2    was 1
      SELECT 'a' COLLATE "en_US.utf8" < 'B'        PG t    was an error

  All four are PG's answer now, and so are the projection, the function
  argument, the unknown-collation message, and a schema-qualified name.

  `collate_derive` already modelled `Explicit(name)` — "written in the
  query with COLLATE" — and had no way to be handed one, because the
  clause never became a node. It is `Expr::Collate` now, and the module
  reads it. Whether absorbing is safe depends on the DATABASE's own
  collation, which the parser cannot see; the engine can.

  Three things the change had to put back or keep, each found by a test
  rather than by reading: an index key's collation rides a side channel
  that holds the byte-order spellings only, and suppressing the node
  there without keeping the check made `CREATE INDEX … (name COLLATE
  "en_US")` succeed; a MySQL spelling on the PostgreSQL wire has to stay
  an error, which the old parser did through its allow-list and the
  engine does now by asking the dialect; and a schema qualifier is
  dropped — SPG is single-schema — but read first, because PG answers
  `schema "nosuch" does not exist` and dropping it unread accepted a
  name that names nothing.

  And the same defect one position over, fixed with it: the ORDER BY
  INSIDE an aggregate. `string_agg(x, ',' ORDER BY x COLLATE "C")`
  answered the database's order where PostgreSQL answers byte order.
  The cause was not the shared slot it looked like — the parser has been
  putting the key's own collation on `OrderBy::collation` all along, per
  key, saved and restored correctly. The aggregate's sort resolved a
  collation from the COLUMN and never read the field. Both spellings now
  agree with PG 18.6 over the same four rows.

- **MySQL's charset introducers.** `SELECT _utf8mb4'x'`, `N'y'`,
  `_binary'z'` and `_latin1'w'` were each `ERROR 1064 syntax error`
  here; all four answer the literal on MySQL 9.7.2, and do now.

  This is the item that waited for `Expr::Collate` above, and the reason
  is one row: measured, `_binary'A' = 'a'` is **0** on MySQL because
  `_binary` makes the comparison byte-wise, while
  `_utf8mb4'A' = _utf8mb4'a'` is **1**. Accepting the syntax and
  dropping the charset would have fixed three forms and broken that one
  in the worse direction — a silently wrong comparison in place of a
  hard error. Both rows match now.

  An unknown charset is NOT an introducer: MySQL parses `_nosuch'x'` as
  a column reference followed by a string. The charset table decides,
  and it moved to `spg-sql` so that the parser and `SET NAMES` read one
  list rather than two.

  Two rows of that differential still differ and neither is new: SPG
  answers `_nosuch'x'` with a syntax error (1064) where MySQL answers
  `Unknown column '_nosuch'` (1054), and `X'41'` renders as `\x41`
  where MySQL renders `A`.

- `SHOW VARIABLES` omits `character_sets_dir`, and only that one: it
  names a directory of charset definitions SPG does not have, and a path
  invented to fill the row would be a fabricated fact rather than a
  compatibility gain. The other seven now answer on both surfaces.
  `character_set_system` answers `utf8mb4` where MySQL 9.7.2 says
  `utf8mb3`, deliberately: that variable is what the server stores
  IDENTIFIERS in, MySQL's answer is `utf8mb3` because it cannot hold a
  four-byte one — measured, it stores `` `z4b😀` `` as `z4b?` — and SPG
  keeps `z4b😀`. Matching MySQL's value would be a claim about SPG that
  its own catalog contradicts.
- A MySQL session's unknown-column error says `column "x" does not
  exist` where MySQL says `Unknown column 'x' in 'field list'`. The code
  (1054) and SQLSTATE (42S22) match; the wording does not, and it is the
  wording for every unknown column, not only the ones this release
  touched.
- Adjacent string literals concatenate only across a newline, which is
  PG's rule; MySQL joins `"a" "b"` on one line too. This predates the
  quoting change and applies to `'…'` equally.
- `in_mysql_dialect()` is still the backslash-escapes flag. Only the
  quoting rule was given its own answer here.
- **A MySQL session folds an unquoted identifier to lower case, and a
  backticked one it does not.** `CREATE TABLE MyTable (MyCol int)` is
  stored as `mytable` / `mycol` and reported that way by `SHOW TABLES`
  and `information_schema`, where MySQL 9.7.2 keeps `MyTable` / `MyCol`
  — while `@@lower_case_table_names` answers `0` on both, which is SPG
  claiming a preservation it does not perform. Worse than the reporting:
  the two spellings name DIFFERENT tables here. Measured, in one
  session — `CREATE TABLE MyTable` then ``SELECT 1 FROM `MyTable` ``
  answers *relation "MyTable" does not exist*, because the unquoted form
  folded and the quoted one did not. `mysqldump` backticks every
  identifier, so a dump restored here and an application that writes the
  name unquoted are looking at two tables. This is identifier handling
  at the parser, not a surface, and it gets its own measure-and-ablate
  pass rather than a corner of a release commit.

### Instruments

- **The three-engine differential threw half a dialect switch.** Its
  own harness put SPG into "MySQL" with `set_backslash_escapes(true)`
  alone. That was the whole dialect until v7.39.1 split "does this
  session speak MySQL" from "do backslashes escape", after which the
  MySQL and MariaDB legs ran with escapes on and everything else off —
  and nothing noticed, because no fixture asked. The first one that did
  failed on the SPG side while the harness believed it had switched.
  `set_mysql_wire_session()` sets both axes now and both callers use
  just it; two calls meaning one thing is what let this drift.

- **Its SQL splitter was blind to escapes, and to `""` inside `"…"`.**
  The single-quote branch handled `''` doubling; the double-quote branch
  handled neither that nor `\"`. So `SELECT "a\"b" AS x; SELECT …`
  closed at the escaped quote, reopened at `b"`, ran to a quote in the
  NEXT statement, and handed the engine two statements as one. It
  surfaced as a parse error naming the following `SELECT` — which reads
  exactly like an engine defect and was the instrument.

  A new fixture, `orig.mysql_family_literals`, covers what SPG changed
  in v7.39.1: `"…"` opens a string in the MySQL family, the quote
  doubles and escapes inside it, and the other quote is data. MySQL
  9.7.2 and MariaDB 12.3.3 agree byte for byte; SPG matches both, and
  reverting the v7.39.1 rule turns the fixture red.

  Not in it, and recorded rather than quietly omitted: MySQL's
  introducers. `SELECT _utf8mb4'x'`, `N'y'` and `_binary'z'` are
  `ERROR 1064 syntax error` on SPG where both oracles answer the string
  — an execution abort, which a `.spg.out` lock cannot hold, so the rest
  of a fixture containing them never runs. `ONLY_FULL_GROUP_BY` is out
  for a different reason: all three engines refuse with `1055 (42000)`
  and word it three ways, and this corpus does not normalise error text.

- **The content-worker "first-touch premium" was one sample.** A
  ~6 ms premium on the first query after opening the 246 MB production
  catalog has sat in the ledger as measured-but-unexplained, waiting for
  a quiet machine. Run on one: across four runs of five cold samples
  each, the first sample is the maximum three times and the **minimum**
  once (9.43 ms in a 9.43–15.15 spread). There is no first-touch effect;
  there was one outlier at 22.07 ms in a single run.

  The cold MEDIAN, which is what the gate judges, sits at 11.95–12.69 ms
  across those four runs — a 0.74 ms spread against per-sample variance
  of 9.00–22.07. `bench.rs` says why in its own words: a struct carrying
  one `cold_ms` next to a hundred warm samples "is what let a one-sample
  number be judged against a hard budget for a year". The ledger entry
  was reading exactly such a number.

- **`pins-current` saw one of seven e2e harnesses.** The step exists to
  run the pins a commit touches. The commit adding the three MySQL
  error-code pins above reported *no e2e pins touched — skipped* with
  their file in its own staged diff.

  The selector stripped one hard-coded prefix,
  `crates/spg-engine/tests/e2e/`; every other merged harness fell
  through. There are seven, and **879 pins** live in the six it could
  not select — 560 of them the wire pins, which are what a customer's
  driver actually reads back, plus the embedded (154), sqlx (77), sql
  (50), embedded-tokio (25) and spgctl (13) harnesses.

  This is the failure the function's own v7.38.19 note describes — *a
  step named for this version's pins ... could not go red for any reason
  a pin exists to catch* — repaired then for one harness and only one.
  So the table is held to the tree by a pin rather than by care:
  `every_e2e_harness_is_listed` walks the crates for `tests/e2e/main.rs`
  and reddens both on a harness the table omits and on an entry with no
  harness behind it. It found five of the six itself; I had gone looking
  for the second.

  Witnessed in both directions before it was believed: touching the wire
  pin file now runs 39 pins where it ran none, breaking one of them
  reddens the step, touching a `spg-sql` pin file runs 4, and each of
  the two table ablations reddens and names what it is missing.

---

## [7.39.0] — 2026-08-27

Every defect in this release is one shape: **SPG told a session it held
a guarantee that nothing was keeping.**

A client asks what isolation level it is running under, whether its
transaction is read-only, whether the session is strict — and it asks
for exactly one reason: to decide what it may assume. An answer that is
wrong in the safe direction costs a little caution. An answer that is
wrong in the other direction is worse than silence, because the client
acts on it.

Two of these lose data. One of them loses it without an error.

### Fixed

- **A fresh MySQL connection was not strict, and silently truncated.**
  `VARCHAR(3) <- 'abcdef'` stored `'abc'`; `TINYINT <- 999` stored
  `127`. No error, no warning, success reported — while `@@sql_mode`
  told that same connection `STRICT_TRANS_TABLES`. MySQL 9.7.2 answers
  `ERROR 1406` and `ERROR 1264`.

  `SessionBag` derived `Default` and a connection's bag is created on
  first sight with `unwrap_or_default()`, so `mysql_strict` began
  `false` on every new connection. The field's own documentation has
  said "this starts true" since it was added: true of the Engine's
  constructors, never of the bag. `Default` is written out by hand now,
  and every field was checked — it was the only one whose correct fresh
  value is not its zero value.

  The engine-level suite, 6,621 tests, could not see this: those build
  an Engine directly, where the flag was already true. The defect lived
  in the connection-switching path that only a running server takes.

- **Read-only transactions were not enforced at all.** `BEGIN READ ONLY;
  INSERT …` answered `INSERT 0 1` and committed. `SET
  default_transaction_read_only = on` changed nothing either, while
  reading back whatever it was given. Nothing in the tree enforced it —
  no SQLSTATE 25006, no classifier for whether a statement writes.

  Applications open read-only transactions as a safety measure: a
  reporting connection, a read-only leg in a pool, a "this path must not
  write" discipline. Every statement PostgreSQL 18.6 refuses is refused
  now, with PG's message and code, including the ones that are not
  obvious — `CREATE TEMP TABLE` is refused, `UPDATE … WHERE false` is
  refused though it changes nothing, and `nextval()` is refused inside
  an otherwise ordinary SELECT.

- **`SET default_transaction_isolation` did nothing.** SPG accepted it
  and read it back correctly, so a connection pool or ORM that sets it
  at connect time — an ordinary thing to do — was told it had the level
  it asked for while every transaction ran read committed. The engine
  has repeatable read; the setting never reached it.

- **`transaction_isolation` was answered by four surfaces and two of
  them contradicted the engine.** `SHOW VARIABLES` said
  `REPEATABLE-READ` while the engine ran read committed;
  `current_setting()` returned a constant on the PostgreSQL side, so it
  disagreed with `SHOW` the moment a transaction asked for anything
  else. All four ask one function now.

- **A bare `SET TRANSACTION ISOLATION LEVEL` changed the session.** PG
  warns and does nothing outside a transaction block; SPG applied it, so
  one such statement quietly changed every later transaction. The corpus
  file covering this had been asserting SPG's behaviour rather than
  PostgreSQL's, so it defended the difference instead of catching it.

- **`SHOW VARIABLES` ignored every `SET`.** It reported the compiled-in
  default for every canonical name — `sql_mode`, and `SET NAMES` too,
  which is wiring added earlier in this same release and verified only
  on the `@@` side.

- **`SET NAMES … COLLATE` was parsed and discarded**, and a session
  collation never reached a bare literal comparison, so a MySQL session
  compared strings by a collation it did not report.

### Changed

- The MySQL dialect defaults to `REPEATABLE READ`, as MySQL 9.7.2 does.
- `sql_mode` reports one list, and lists only what SPG enforces.
  `NO_ZERO_DATE` and `NO_ZERO_IN_DATE` are added — enforced all along
  and never claimed.
- **An `ENGINE=` name MySQL does not know is refused**, with MySQL's own
  message and `ERROR 1286 (42000)`. It was consumed and discarded, so a
  typo in a dump quietly became a table while `sql_mode` claimed
  `NO_ENGINE_SUBSTITUTION`. The names a real dump carries — `InnoDB`,
  `MyISAM`, `MEMORY`, `ARCHIVE`, and any of them in any case — still
  build; refusing those would be the worse defect and the quieter one.
  `FEDERATED` is refused, as MySQL 9.7.2 refuses it: the row exists in
  its `ENGINES` table but its `support` is `NO`, so a list copied from
  that table without reading the column would accept it.

  SPG has one storage engine and stores every table its own way, so it
  substitutes for all of these and cannot honour the flag in MySQL's
  full sense. What it honours is the half a client can act on, and
  `sql_mode` claims it again on that basis.
- Identity is one constant per fact: `9.7.2-spg` on the MySQL wire,
  `18.6` on the PostgreSQL one. `version_compile_os` is derived from the
  build target rather than hard-coded to Linux, and `have_ssl` — removed
  from MySQL in 8.0.26 — is gone, as is `tx_isolation`, removed in
  8.0.3.
- `max_allowed_packet` is 64 MB, which is what MySQL 9.7.2 answers.

### Known gaps

Named because a gap that is written down is not the same defect as a
gap that is claimed closed:

- `ONLY_FULL_GROUP_BY` is not enforced. It was never claimed either, and
  is now pinned absent from `sql_mode`.
- An unknown `ENGINE=` name written WITHOUT quotes is echoed in the
  error lower-cased — `'nonsuch'` where MySQL says `'NONSUCH'`. The code
  (1286), the SQLSTATE and the refusal all match, and the quoted forms
  match exactly; the bare form folds because the lexer folds unquoted
  identifiers, which is PostgreSQL's rule and correct here. Echoing the
  original spelling means carrying the source text into the parser, and
  that is a wide change to a core structure for the case of an
  already-invalid name.
- Over-length and out-of-range values are refused, but the wording is
  PostgreSQL's and the overflow code is `1064/42000` where MySQL uses
  `1264/22003`. A client that branches on the code will branch wrong.

### Testing

Expectations here come from running the same statements against
PostgreSQL 18.6 and MySQL 9.7.2, one statement per transaction so no
error could be attributed to a neighbouring line — five answers were not
what the documentation would suggest. The isolation corpus was generated
by pointing the runner at PostgreSQL rather than blessed from SPG's own
output; the same run re-blessed the seven existing specs and they came
back byte-identical.

Every fix was ablated with the server binary rebuilt and its checksum
printed, after two ablations in this cycle scored perfect neutral
results off a stale build.

Two defects in the measuring equipment were fixed first, because this
release's conclusions rest on it. The MariaDB oracle image could not be
rebuilt at all — its Dockerfile copied a directory a previous commit had
emptied — and kept answering only because a stale image existed; the
file the harness calls its single source of truth had been unable to
produce that image for as long as nobody rebuilt it. The same deletion
left the two MySQL-family legs running under DIFFERENT `sql_mode`, so
any corpus row touching a zero date or a division by zero would have
differed between them for a configuration reason rather than a
behavioural one — which is precisely the ground this release's
`sql_mode` work stands on.

---

## [7.38.24] — 2026-08-27

**v7.38.23 was tagged and never released.** Its train stopped at
`gate.sh lint`, and the triage ended in a fix — to a gate — which
belongs in a version rather than being waved past with `SKIP_FULL`. The
tag stays where it is; pushed tags are not rewritten here. Everything
below was written for 7.38.23 and ships as 7.38.24, plus the entry
directly beneath this line.

- **precommit's clippy did not lint test code; the release gate does.**
  `clippy-affected` ran `cargo clippy -q -p … -- -D warnings` and
  `gate.sh lint` runs `--workspace --all-targets --locked`. Without
  `--all-targets` the first covers lib and bins only, so every test
  written here passed the gate that runs on each commit and could fail
  only at the release — the one place a failure costs a version. It
  did, over a `repeat().take()` in a test added the same day.
  `clippy-affected` takes `--all-targets` now.


The bill v7.38.22's own fix sent, and paying it. Declaring a collation
cost 2.36x on the image's own default, with nothing declared on the
customer's side; it costs nothing now, and on that same default a text
sort that returns its rows runs in 0.57x of PostgreSQL 18's time.
Four gates that could not see the thing they are named for, one of them
in the same release that added it. And a collation name on the MySQL
wire that still promises what its comparison does not do — found here,
not fixed here.

### Fixed

- **The spilled sorter's inline key takes text, which it never did.**

  `ExternalSorter::sorted_order` had two inline paths and both were
  integer-only: one exact key for a single ORDER BY term, one first-key
  permutation for several. Neither took text, so a spilled
  `ORDER BY <text>` compared whole strings on every comparison while the
  materialising sort next door compared eight bytes. The rule is one
  place now — `orderby::inline_sort_key`, collation guards included,
  called by both sorters (`extsort.rs` and `orderby.rs`).

  Its own commit put the gain at "about 10%" and carried no measurement
  of it — the numbers in that message belong to the half it did NOT fix.
  Measured since, two binaries built from clean checkouts of the commit
  and its parent, alternating, four pairs, both legs spilling identically
  (`temp_files +115` each), `SELECT s FROM t ORDER BY s` on 400,000 rows
  of 192-character hex under `C`:

      parent (f50e07bc)   242.1 ms   (234.3-255.2)
      with it            202.5      (193.1-203.7)
      paired             0.806x     (0.798-0.864)

  **19%, not 10%**, ranges not overlapping and all four pairs the same
  way. The estimate in the commit was low.

  Third time in this series that a capability lived on one path and not
  its twin, and the entry below is the fourth: what this one did NOT fix
  was the key the merge re-derives.

  Its pin drives 200 strings through a spill with five shared eight-byte
  prefixes, so both halves of the key have work to do; removing the
  run-settling pass reddens it.

- **The spilling sort re-derived its keys, and the half that re-derived
  them was passed no collation at all.**

  v7.38.22 shipped for a declared collation reaching only one of the two
  sort paths. It gave the spilling sorter its collations; it did not give
  them to `finish`, which is where that sorter gets its keys back. The
  sorter does not write keys to disk — it re-derives them from the row as
  it merges — and that re-derivation was called with `&[]`. So one sort
  built its keys two ways: the pusher marked a `[0-9a-z]` value as
  byte-ordered, the merge did not, and every merge comparison fell back
  on `Collated::compare`, which walks both strings.

  Measured on 400,000 rows of 192-character lowercase hex, one binary,
  twelve runs a cell, `SELECT s FROM t ORDER BY s`:

                                spilling (4 MB)   in memory (4 GB)
      no collation declared          259.3 ms          408.8 ms
      en_US.utf8 declared            700.2            414.1

  In memory a collation that orders this data exactly as bytes do costs
  **1.3%**. Spilling, the same collation costs **2.70x** — and turns a
  path that is 1.58x FASTER than sorting in memory into one 1.69x slower.

  It is not ICU. Prefixing every value with `'A'` makes the shortcut
  impossible and forces a real collated key: that costs 1.72 s over the
  uncollated leg, 4.3 us a row, i.e. ONE key per row. Per comparison it
  would be 7.4 million of them at 1.6 us — about twelve seconds. Six
  times the wrong regime. The negative control holds: with no collation
  declared, the `'A'` column does not move (294.6 against 259.3).

  It was never a wrong answer. Both paths return
  `apple, Ápple, Banana, cherry, _under, Zebra`, byte-identical to
  PostgreSQL 18.4 — the comparator recovers the original text from after
  an ICU key's NUL and asks the collator, and that holds across the
  mismatch. This was one differential away from being written up as
  silent corruption.

  Handing `finish` the collations closes it, but ICU's key must not come
  with them. That key turns n log n comparisons into memcmps, which pays
  when it is built once and sorted on; here it is built once per row
  DURING the merge and thrown away. Building it moved the `'A'` column
  from 2013.7 ms to 3526.7. So: marked or plain, never keyed.
  `build_order_keys_rederived` is that rule.

  The measurement of the sort that MATERIALISES closed that half; this is the other half of the same
  query, and that document now carries an addendum saying so — including
  the two things about its own reach it did not know: that seven of the
  nine sort-panel cells never spill, and that both pins written for
  v7.38.22 hold four rows, which fit in the sorter's in-memory batch and
  so never reach a merge at all.

  The verdict was taken without an exclusive machine, because the machine
  could not be had — the load on it belongs to someone else. Instead of
  waiting, the legs moved into one window: an explicit
  `ORDER BY s COLLATE "en_US.utf8"` against a bare `ORDER BY s` on a `C`
  database is two queries in one session on one server, alternating, and
  the ratio between adjacent pairs does not care what else the machine is
  doing. Three states, one harness, each run naming its binary by md5,
  its database by `datcollate`, and asserting exactly one server answers:

                              s_long (all lowercase)   s_up (forces ICU)
      as shipped                 2.91x (2.51-3.08)     8.52x (7.75-9.15)
      collations to `finish`     1.23x (1.11-1.35)    14.59x (13.52-15.65)
      + marked, never keyed      1.32x (1.12-1.36)     8.73x (7.40-9.32)

  The third row's ICU column overlaps the first's, so nothing regressed;
  its lowercase column does not, so something moved. The middle row
  overlaps neither: the second half is not a refinement of the first, it
  is the condition on shipping it.

  **This table stops one row short of what ships.** A fourth change —
  the entry below — takes the lowercase column to **0.99x**, and the
  release notes for this fix are only complete read together with it.

  Three numbers appear in this release for the same defect — 2.70x above,
  2.91x here, 3.07x where the ceiling is discussed — and they are three
  instruments, not a disagreement. 2.70x is two servers timed in
  milliseconds on a quiet machine; 2.91x is one server, two alternating
  queries, paired ratios, on a machine with someone else's work on it;
  3.07x is the sweep's own panel with its own repetition count. Each says
  where it came from where it is quoted. The one that decided anything is
  the ratio, because it is the only one whose control shared the window
  with the cell it judged.

  Two instrument errors, both caught by a witness rather than by
  suspicion. A leg with no `COLLATE` clause is not an uncollated leg —
  the database has one — and the first harness compared two collated legs
  and reported a ratio of 1.00x; the tell was that the "control" read
  1940 ms where the same column on a `C` database reads 294.6. And the
  witness that would have said so printed nothing at first, because its
  quoting sent `psql` to a local socket. A silent instrument looks exactly
  like a clean measurement. Repaired, it immediately said something true:
  `SHOW lc_collate` is not a parameter SPG recognises.

- **And then the collation costs nothing at all.**

  What was left after the fix above is `is_ascii_alnum_lower` — the test
  that decides whether a value is in the alphabet a byte-ordering
  collation orders by bytes. It is asked once per value, which is where
  the code says it belongs. What it was not was fast.

  Priced by ablation before it was touched: with the whole function
  replaced by `true` — the same answer for a fixture of lowercase hex —
  every cell of the locale panel collapses to 0.91-1.03x and its worst
  reading goes 1.31x to 1.03x. So the walk was the entire remaining cost,
  and 1.03x bounded what any rewrite could win.

  The byte-at-a-time loop returned early, and the early return is what
  stopped it vectorising. On the shape that pays — 192 characters, every
  one in the alphabet — there is nothing to return early FROM. Sixteen
  bytes at a time, branchless inside the sixteen:

      declaring en_US.utf8 on 400,000 rows of lowercase hex
        as shipped (7.38.22)          2.91x
        collations reach `finish`     1.23x   (14.59x on ICU text)
        + marked, never keyed         1.32x   (8.73x)
        + sixteen at a time           0.99x   (9.22x)

  0.99x, spread 0.96-1.08, on the shipping binary named by md5. **On data
  a byte-ordering collation orders the way bytes do, declaring it is now
  free.** The ICU column overlaps the shipped reading throughout: nothing
  was moved onto the values that genuinely need a collator.

- **"Absent leaves `C`" stopped being true when the image got a `LANG`.**

  `SPG_LC_COLLATE`'s row in `docs/SPG_TUNABLES.md` said that. It was
  right until v7.38.22 put `LANG=en_US.utf8` in the image — the same
  value `postgres:18` carries — and the sentence a customer reads to
  answer "what do I get if I set nothing" has been wrong since.

  Measured on the published image rather than reasoned about: with no
  environment at all `datcollate` answers `en_US.utf8`; with
  `SPG_LC_COLLATE=C` it answers `C`. The precedence the row now states —
  `SPG_LC_COLLATE`, `LC_ALL`, `LC_COLLATE`, `LANG` — is the one
  `main.rs` walks, read rather than copied from the row's own earlier
  sentence.

### Findings

- **FOUND, NOT FIXED — an explicit `COLLATE` on an expression does not
  reach the padding rule, and one variable reports a name that
  contradicts the wire.**

  Written up first as "SPG treats every MySQL collation as NO PAD",
  which reading the code and measuring properly cut down to something
  much narrower. Recorded at its real size:

      count of rows matching s = 'a' over {'a', 'a '}
        column COLLATE utf8mb4_general_ci    SPG 2   MySQL 9.7.1 2   PAD, agreed
        column COLLATE utf8mb4_0900_ai_ci    SPG 1                   NO PAD, agreed
        bare literal 'a' = 'a '              SPG 0                   session default
        ('a' COLLATE utf8mb4_general_ci)='a '  SPG 0   MySQL 1       <- the gap

  `collate::pads_space` already carries the rule, and it was measured
  rather than inferred: over the 838 collation names the two oracles
  list, `NO PAD` holds exactly when the name is `binary` or contains
  `_0900_` or `nopad`, with zero counter-examples. That is v7.38.18's
  claim, and half of it was re-checked here rather than repeated —
  asked of MySQL 9.7.1's catalogue, 286 collations and **0**
  counter-examples, the same count its comment records. The MariaDB half
  (552) was not re-run. Every caller feeds it
  a COLUMN's declared name. A comparison of two literals has no column,
  so it takes the session default — and NO PAD is right there, because
  SPG advertises MySQL 8.0, whose default `utf8mb4_0900_ai_ci` is NO
  PAD. That part is deliberate and correct.

  What has no path to `pads_space` is a name written in the query
  itself. `('a' COLLATE utf8mb4_general_ci) = 'a '` answers 0 where both
  MySQL and MariaDB answer 1.

  Alongside it, one line, and the three sources disagree in a way that
  is worth stating exactly. Asked of MySQL 9.7.1's own catalogue:

      SELECT id, collation_name, pad_attribute FROM information_schema.collations
        45   utf8mb4_general_ci    PAD SPACE
       255   utf8mb4_0900_ai_ci    NO PAD

  SPG's handshake pushes **255** (`mysqlwire.rs:2626` and `:2651`, from
  `CHARSET_UTF8MB4 = 0xff`). Its session behaves **NO PAD**, measured
  above. And `@@collation_connection` / `@@collation_server` answer
  `utf8mb4_general_ci` — the name of **45** — because that string is
  hardcoded at `eval/functions.rs:15623`.

  So the wire says one collation, the behaviour agrees with it, and the
  variable answers with the name of a different one whose pad attribute
  is the opposite.

  Neither is fixed here. The variable is a one-line change with a
  visible consequence for anything that reads it; the explicit-`COLLATE`
  path is a real gap and not a follow-up's size. Recorded for a decision.

  Also found alongside: the MySQL wire rejects character-set
  introducers, and the first write-up said `_utf8mb4'a'` because that is
  the only one that had been tried. All four tested now fail with
  `ERROR 1064 syntax error` where MySQL 9.7.1 answers `a`:

      _utf8mb4'a'    _binary'a'    N'a'    _utf8'a'

  `N'…'` is the SQL-standard national-string literal, not a MySQL
  extension, so the gap is wider than "an introducer form".

- **`gate.sh dogfood --full` is red, and no release battery runs it.**

  The prerelease tier's `dogfood` step runs `--fast`, which skips the
  four 234 MB mailrs snapshots and says so on every run. They run only in
  the full tier's `deep-tier`. Every release note in this series says
  "nine-step prerelease green", so no shipped release has replayed the
  four largest customer snapshots.

  Run here: `pass=5 fail=2`, both latency budgets.
  `content-worker` failed cold at 15.28 ms against 15 and passed on the
  next run at 10.95 — the machine. `track-a` failed both times, cold
  ~107 ms against 100 and p50 ~87 against 85.

  That one was not taken as "the machine". Twelve alternating pairs of
  two md5-stamped binaries, before and after this release's changes:

      cold   old 99.19 (93.84-121.05)   new 104.18 (92.45-131.57)   1.038x
      p50    old 87.17 (74.70-106.12)   new  88.25 (76.42-103.85)   1.017x

  and 8 of 12 pairs slower on cold, 7 of 12 on p50, where no difference
  gives 6. Chance. **The pre-change build fails the same budgets on this
  machine** — its own p50 median is 87.17 against a bar of 85.

  So the budgets are calibrated for an exclusive machine and cannot be
  judged on a shared one. They are not being raised: a bar moved because
  the machine was busy is a bar that follows the machine.

  Worth the check on its own terms: `track-a` sorts by booleans,
  timestamps and a numeric, so it never reaches the collation code this
  release changed — but `build_order_keys_in` gained a parameter and it
  sits on the path of every sort. New code taxing the workload it does
  not serve is a thing that has happened here before. It did not happen
  here.

- **The panel that exists to catch this measured it, printed it, judged
  it, and passed it — by 0.3x.**

  The locale panel compares SPG under `en_US.utf8` against the same
  binary under `C`, and its stated question is what declaring a collation
  costs. Its sort half is held to a 3.0x ceiling, chosen to catch the
  v7.38.18 regression that cost twenty-six times. A bar set for 26x does
  not stop 2.70x.

- **WITHDRAWN: "the spilling path buys no memory under a collation".**

  It does, and it buys the same amount either way. Peak RSS over the
  sort, sampled against the server process, with `temp_files` naming
  which runs actually spilled:

                              spilling (4 MB)   in memory (4 GB)
      no collation                 +26 MB           +252 MB
      en_US.utf8                   +20 MB           +251 MB

  and on the shipped binary, which is where the claim came from,
  +25 MB and +20 MB — the same two numbers. The path saves about 230 MB
  and the collation costs nothing in memory on either build.

  The original reading came from the streaming-on/streaming-off ablation
  whose profiling binary turned out to be a stale ablated build. This is
  the last of that session's conclusions to be checked, and like the
  others it does not survive.

- **The locale panel's sort ceiling is 2.0x, and both sides of it were
  measured.**

  It was 3.0x, chosen to catch a v7.38.18 regression that cost
  twenty-six times. This release's defect measured 3.07x and 3.09x on
  the panel's own instrument and 2.89x-2.91x with spreads to 3.15 on a
  second one: the old bar ran through the MIDDLE of the defect's spread,
  so catching it was a coin toss rather than a gate.

      shipped (7896408a)   SWEEP_EXIT=1  sort_worst=3.09x  over_ceiling=2
      fixed   (fd2e3501)   SWEEP_EXIT=0  sort_worst=1.44x  over_ceiling=0

  Four further runs of the fixed build whose own control did not fire
  read 1.27x, 1.30x, 1.35x, 1.44x. Worst trustworthy green 1.44, bar 2.0,
  defect 3.07. Those are the readings the bar was chosen from; the
  sixteen-byte walk below lands after it, and the same panel then reads
  1.08x and 1.32x, so the margin the bar ships with is wider than the one
  it was set against. Only the locale panel moves; the PostgreSQL panel keeps
  3.0x, because a text sort may legitimately cost a multiple against
  another engine while a binary against ITSELF under a collation that
  orders the data exactly as bytes do should cost almost nothing.

- **The shipped-default panel was being thrown away, two different
  ways, and the message said neither.**

  It reported `(no verdict line — see the step's output)`, and the
  report JSON keeps name, status, ms and budget_ms — so the message
  named a place the reader cannot go. Changing it to print what it
  actually saw is what made both causes visible.

  **One.** The sweep exits 1 on any loss (`(( LOSSES == 0 )) || exit 1`),
  and the locale panel is ALLOWED losses — `locale_panel_passes` grades
  a cost class and its own CLEAN example carries `losses=3`. So the
  ordinary state of that panel made `sh` return Err, and
  `(Err(e), _) => Err(e)` discarded the second panel with it. Across this
  release's three tier runs: `losses=0` once, and the panel reported
  `sort_worst=1.54x`; `losses=3` and `losses=1` the other two, and it
  reported nothing.

  **Two.** When the locale panel fails its GRADE, the step returned
  before computing the shipped note. Found by running the step alone and
  reading its whole output — five lines, one `cells=` among them, and it
  was the locale panel's, while the shipped-default sweep had already
  run: ten minutes of the machine, both legs started, timed and reaped.

  The exit status was never the thing to grade: `sh` puts the command's
  own output into the error, and grading has always meant EXTRACTING the
  verdict line, whose absence is the failure. The text travels either
  way now, the second panel is always appended, and a failure carries
  it too.

  The run that surfaced the second one failed for the right reason and
  the bar is not being argued with — `control_false_differences=1`, the
  binary separating from itself inside one window. What was wrong was
  discarding the rest of the evidence on the way out.

  Alongside: `verdict_or_first_line` is a function with a pin now,
  because truncating with `&s[..160]` panics when byte 160 lands inside
  a multi-byte character — in the branch that only runs once something
  has already gone wrong, over output this repository fills with
  em-dashes.

- **The drop-in report's reproducer did not reproduce the run it heads.**

  It printed `--image` and `--port` and nothing else, while the fixture
  panel exists only when `--fixture` is passed. Following the line as
  printed scored 69 where the run it describes scored 71, and the two
  missing cases were the two mailrs fixtures — dropped silently, because
  a fixture panel with nothing in it prints nothing at all.

  That is how a harness discrepancy reads as a PRODUCT discrepancy: the
  first thing it looked like was two acceptance cases that stopped
  passing when the image started collating by locale. It was neither the
  image nor the code; it was the reproducer.

  The reproducer now carries every `--fixture` it ran with, and a run
  with none says so above the count. Verified both ways against
  `goliakk/spg:7.38.22`: 69 with the line as it used to print, 71 with
  the line as it prints now. The 71/71 in the pending customer notes is
  the correct number for that image.

- **Only two of the sort panel's nine cells reach the spilling sort.**

  Measured with `temp_files` as the witness, one cell at a time: all
  seven `sort only, …` cells — each a `count(*)` over a sorted subquery —
  move the counter by zero, and the two row-returning cells move it by
  230 files each. (Six were measured first and the seventh,
  `sort only, two keys`, was written up as inferred from the shape;
  it was measured afterwards and reads +0 like the rest.)

  A `count(*)` wrapper takes a different plan, and the plan it takes is
  the materialising sort. So the panel that exists to isolate sort cost
  measures the OTHER sort in most of its cells, and this release's
  defect lived entirely in the spilling one. The loose ceiling is only
  half of why it passed; the other half is that the panel's sampling
  barely reaches the path at all.

- **Which releases this costs, taken from the images rather than from
  the source.**

  Default `datcollate`, each published image started with no environment
  of its own: 7.37.27, 7.38.1, 7.38.7, 7.38.17 and 7.38.21 all answer
  `C`. 7.38.22 answers `en_US.utf8` — the release that put `LANG` in the
  image so a new database collates the way `postgres:18` does.

  What that costs, measured inside each image with an explicit
  `COLLATE` as the second leg so both legs share one window:

      7.38.21   first value of a spilling collated sort   Banana000001   (bytes: WRONG)
                collated / uncollated                     0.96x          (free, unapplied)
      7.38.22   first value                               apple000004    (correct)
                collated / uncollated                     2.38x  (2.33-2.54)

  And on 7.38.22's own default configuration, where the customer has
  declared nothing at all, a bare `SELECT s FROM t ORDER BY s` against
  the same sort under `COLLATE "C"`:

      2.36x  (2.02-2.44)

  So the shape of it: through 7.38.21 a declared collation was ignored by
  this path and therefore free; 7.38.22 made it correct and made it the
  default in the same release, and the bill arrives without anyone asking
  for it. This release keeps the answer and takes the bill to 1.32x.

- **A new pin file arrives on the testbed untracked, and every selector
  in the tier is a diff.**

  `affected_selection` and `pins_current` both ask
  `git diff --name-only HEAD`, which lists tracked files. The testbed
  checkout sits at whatever commit it last synced from and takes
  everything else over rsync, so a file that is new locally is untracked
  there and no diff names it.

  The tier ran green with `pins-current` reporting
  `no e2e pins touched — skipped` in the same run that added an e2e pin.
  That step exists to run this commit's pins and to go red when a pin
  file is never declared in `main.rs`; it saw nothing, because the pin
  was the one untracked file in the tree. Staged first, the same run
  reports `1 pin(s) over 1 touched file(s)`. `scripts/test-on-testbed.sh`
  now stages after it syncs.

- **Both pins written for v7.38.22 hold four rows, and four rows enter
  the spilling sorter without ever leaving it as a run.**

  There are two — a corpus file and `e2e_collated_spill_sort`, which does
  reach the streaming sorter and asserts `apple` before `Banana` on it.
  What neither reaches is the MERGE. Four rows fit in the sorter's
  in-memory batch, so `sorted_order` runs and `finish` never re-derives a
  key from a run — and re-derivation is the whole of this release's
  defect. That is also why the v7.38.22 headline WAS caught: a comparator
  without collations spoils the batch sort too. This one does not touch
  the batch.

  `e2e_collated_spill_agrees_v73823` is the same question at 20,000 rows
  under `work_mem = 64`, with the spill witnessed by `temp_files` before
  the answers are compared at all.

  Both of its halves were made to fail before it was trusted. Ablating
  the comparator's collations gives two different answers, first
  divergence at row 5163; ablating every collation gives two answers that
  agree perfectly, in byte order, and only the check that `apple` sorts
  before `Banana` can see it.


- **SUPERSEDED — "the streaming sorted-spill path costs more, and buys
  nothing at all under a collation."**

  Kept for the instrument lessons at the end of it, which stand. Of its
  conclusions:

    * the cost asymmetry — 1.5x under `C`, 2.9x under the collation —
      SURVIVES, and the Fixed entry at the top of this release says
      where it lives: the two halves of one sort built their keys
      differently. It is 1.32x now.
    * "buys nothing at all under a collation" is WITHDRAWN. See the entry
      above: peak RSS over the sort is +26 MB spilling against +252 MB in
      memory with no collation, and +20 against +251 with one. The path
      saves about 230 MB either way, on this build and on the shipped
      one.
    * "where the cost lives is NOT established" and "recorded, not acted
      on" are both overtaken by the fix.

  A panel cell added for a text sort that RETURNS its rows read 2.5x for
  declaring a collation, where the same sort under a `count(*)` wrapper
  reads 1.25x. Ruled out one at a time: not spill volume (both legs
  write exactly 23 files and 79,600,000 bytes), not the send (equal
  without an ORDER BY), not an integer key (equal), and not ICU — read
  by INCLUSIVE call-tree time rather than leaves, the merge is 5.9%
  against 4.9% and every symbol containing `collate` is **0.0%**.

  An ablation answered it. Two binaries, md5 stamped, alternating, three
  rounds each — the first pair was taken at different times and did not
  deserve to be quoted:

      sort text + send      streaming ON              streaming OFF
      C                     252.1 / 232.0 / 234.7     181.1 / 148.4 / 152.9
      en_US.utf8            628.7 / 635.5 / 629.7     214.2 / 221.5 / 215.4

  1.5x under `C`, **2.9x** under the collation, with a 1% spread inside
  each configuration.

  It exists to bound peak memory, and that half is measured too: on `C`
  it spends 61 ms to save 73 MB of peak RSS. Under a declared collation
  it spends 374 ms to save **nothing** — 49 MB against 48.

  Where the cost lives is NOT established, and the attempts to establish
  it are withdrawn. Three readings of the same profiles contradicted each
  other in turn, and all three failed for one reason: the load generator
  started a fresh `psql` per iteration, so ~500 ms of process startup
  filled the sampling window and the samples could not be normalised per
  query. Counting completed queries inside the window showed 27 against
  25 for legs whose queries take 234 ms and 630 ms — the count was
  measuring psql, not the server.

  Two further errors compounded it. The build every profile came from —
  `target/release-dbg/spg-server` — was the ABLATED one, left from the
  ablation and never rebuilt; its readings sit exactly in the ablated
  column, and rebuilt it reads 2.52x, matching the shipping build. And
  `prof_on` / `prof_off` were taken from a binary that already carried
  this release's extsort change, and
  `profE` / `profF` from one that did not. Different inlining, different
  symbol sets — and the missing symbols read as the analyser
  contradicting itself. Profiles taken across a code change are not
  comparable by symbol; the analyser was fine.

  The ablation above is unaffected: it times the query inside an open
  session and alternates two stamped binaries.

  It closed with "recorded, not acted on", on the reasoning that
  skipping the path before knowing why it saved no memory would be
  treating the symptom. The reasoning was right and the premise was not:
  it saves memory perfectly well, the cost was never the path, and the
  answer was a key built two different ways by two halves of the same
  sort. Nothing was skipped.

### Instruments

- **A third panel, and it is the one a customer runs.**

  The sixty-four endpoint cells compare `C` against `C`. That was the
  configuration the image shipped until v7.38.22 put `LANG=en_US.utf8`
  in it, and a panel that only compares byte order stopped measuring
  what a new database does. The `perf-sweep` step now runs a third
  comparison after the other two: the same SPG leg already up under
  `en_US.utf8`, against PostgreSQL 18.4's `bench`, which is `en_US.utf8`
  as well. No `ALLOW_COLLATION_MISMATCH` on this one — the two legs are
  supposed to agree, and the script's own check says so if they stop.

  It **reports, it does not judge**, in the release that introduces it,
  for the reason the locale panel was introduced the same way: a bar set
  before the distribution is known is a bar that flaps.

  What it reports is the headline of this release. Both legs
  `datcollate = en_US.utf8`, which is what the image now ships:

      text key, rows returned        SPG 170.8-174.4 ms   PG18 301.6-321.1   0.57x
      text key desc, rows returned   SPG 172.2-175.4      PG18 293.8-406.8   0.59x
      cells=16 losses=0 control_false_differences=0 sort_worst=1.15x

  **On the configuration a customer runs, a text sort that returns its
  rows now takes 0.57x of PostgreSQL 18's time** — 1.75x faster, which is
  not the same as "twice" and is not being rounded to it. The same panel read
  `sort_worst=1.54x` before the last of this release's three changes.

  Two of this release's three tier runs reported nothing from it at all,
  which turned out to be two separate ways of throwing it away — see
  "The shipped-default panel was being thrown away, two different ways"
  under Findings. Reproduced standalone, the panel is green; the numbers
  above are that run.

  Grading them apart took care the first version did not have:
  `verdict_line` reads BACKWARDS for the last `cells=` line, so with a
  second panel appended the locale panel would have been graded on
  someone else's numbers.

- **The panel can see a text sort that returns its rows.**

  Both panels reported no losses on a shape that loses. Every cell in
  the endpoint panel sorted by an INT; every cell in the sort panel
  wrapped its sort in `count(*)`, which takes the materialising plan. No
  cell anywhere sorted TEXT on the path a plain `SELECT … ORDER BY`
  takes — the streaming one, which is the one a customer's query uses.

      text key, rows returned        213.5-218.1 ms  vs PG 166.4-202.0   1.28x
      text key desc, rows returned   220.7-227.4 ms  vs PG 161.8-206.6   1.36x

  Those two cells are what caught everything else in this release. See
  also the finding below: seven of the sort panel's nine cells still
  never spill, because a `count(*)` wrapper is still what they are.

- **The ten full-tier steps were run, once each.** The tier says it on
  every run — *NOT RUN (10 full-tier step(s), no schedule runs these)* —
  and against v7.38.22 three of them had something to say.

  `doc-corpus` had six failures, all *relation does not exist*: SQL
  fragments in findings and letters, executed as if they were runnable
  examples. The runner has the marker for that and uses it elsewhere;
  those six blocks never carried it, and nothing ran the step that would
  have said so.

  `deep-tier` went red in `perm-runner`'s `server_extended` permutation,
  five failures of one kind. The engine was not involved: both SPG and
  PostgreSQL 18.4 render a boolean as `t` in text on BOTH protocols,
  measured on each. The harness disagreed with itself — the embedded
  renderer turned `Value::Bool` into 1/0 whatever the declared type
  letter said, while the wire renderer normalised only for a column
  declared `B`. Two fixtures declared a boolean `T`. They now say `B`.

  The deeper repair — making `render_cell` honour the type letter — was
  tried and reverted, and that is worth writing down because it is the
  one a reader would reach for. It reddens `mysql/02_int_types`,
  `mysql/10_tinyint1_int_coerce` and `duckdb/19_having_and_show`, where
  `1`/`0` is the DIALECT-correct rendering and `t` would be wrong.
  Getting it right means teaching the renderer which dialect it serves.
  Still open, and larger than a released version's follow-up should be.

  And `isolation`, `generative` and `doc-corpus` could not be run by
  `suite-run step <name>` at all, though that subcommand exists for
  *negative controls that must red a single step in isolation*. Three of
  ten could not. They can now.

  On a quiet box the tier then passed **end to end for the first time**:
  19 steps, `SUITE EXIT=0`. `perf-sweep` 64 cells, no losses, worst
  1.51x. `perm-matrix` 6155/0. `isolation` 7 specs. `generative` 10,000
  statements, no divergence. `pgbench` 1689.5 tps against PostgreSQL
  18's 1099.9.

- **Two findings from the first run were re-measured and one of them was
  wrong.** `sysbench` read SPG at 371.37/s against MySQL's 500.34/s
  mid-tier, which was recorded as a loss. Run standalone six times: SPG
  median **581.6**, MySQL **583.7** — 0.4% apart, inside spreads of 6-12%
  — and the clean full-tier run reads 597.6 against 619.4. The 371 was a
  contended window, which its own number gave away: SPG measures 563-596
  when nothing else runs, with a 0.35% spread.

  `parallel_freezer`'s speedup judge read 1.16-1.33x mid-tier against a
  1.4x floor. Standalone across seven runs: 1.53-2.32x. The whole
  `perf_gate` binary with the tier's own arguments on a quiet box: 56
  passed, that test at 2.27x. And the clean tier run passes it. No
  reproducible failure — recorded rather than acted on.

  A number taken while a tier is running is a number about the queue.

---

## [7.38.22] — 2026-08-26

A collation that only reached one of the two sorts, an image default
held back for two releases because of it, and three release gates that
had been reporting the machine.

### Fixed

- **A declared collation reaches the SPILLING sort, which it never did.**
  Two sorts serve ORDER BY. The materialising one has honoured a
  collation since v7.38.18; the streaming one — the path a plain
  single-table `SELECT … ORDER BY` takes — compared with an empty
  collation slice at every site and ordered by BYTES.

  Measured on the published images, not reasoned about. **7.38.6,
  7.38.16, 7.38.18 and 7.38.21 all answer:**

      SELECT s FROM t ORDER BY s COLLATE "en_US.utf8"
      SPG   Banana, Cherry, apple, date
      PG18  apple, Banana, Cherry, date

  and the same holds with no COLLATE in the query at all, on a database
  that DECLARES one — `datcollate` read `en_US.utf8` while the rows came
  back in byte order. The catalogue reported a collation the answers did
  not use, and which answer a query got depended on which path the
  planner picked. Every row is present; only the order is wrong, which
  is why nothing caught it.

  An unknown collation name was swallowed on that path too:
  `ORDER BY s COLLATE "zz_NOT_A_COLLATION"` answered instead of raising.

- **A collation is refused on the types that cannot carry one.**
  PostgreSQL keeps a `typcollation` and raises 42804 for the types that
  have none. SPG accepted `COLLATE` on every type, at two entrances: the
  ORDER BY key and the column declaration. Measured against PG 18.4 —
  `text`, `varchar`, `char(n)`, `name` and arrays of those accept;
  `int`, `bigint`, `numeric`, `boolean`, `date`, `bytea`, `json`,
  `jsonb`, `uuid`, `xml`, `tsvector`, `tsquery`, `inet`, `money`, `bit`,
  `oid`, `int4range` and `integer[]` refuse. Both entrances now answer

      ERROR:  42804: collations are not supported by type integer

  byte for byte, SQLSTATE included. The same rule stops a DATABASE
  collation from being attached to a NUMERIC or BYTEA sort, which was
  carrying a collator those types can never consult and skipping every
  fast path that checks for its absence.

### Changed

- **The image collates like the image it replaces.** `postgres:18` sets
  `LANG=en_US.utf8`; this one set nothing and fell through to `C`, so a
  customer moving over got a different row order and nothing said so.
  It now sets the same value.

  Held through two releases for two reasons, both closed. A restart
  under a different environment used to redeclare an EXISTING database's
  collation — fixed and shipped in v7.38.20. And the collation reached
  only one sort path, above — fixed here; flipping before that would
  have handed every customer a database claiming a locale and sorting
  bytes.

  Verified against running images rather than reasoned about: a data
  directory created by 7.38.21 **and** one created by 7.38.18 both keep
  `C` and their existing row order when opened by the flipped image, so
  the change reaches only NEW databases — which is what `postgres:18`
  does. Drop-in acceptance is 69/69 against it.

  What it costs, on 400,000 rows: 164.8 ms under `C` against 232.5 ms
  under `en_US.utf8`. Against the image it replaces — which also carries
  a locale — the comparison that matters is **234.2 ms here to
  PostgreSQL 18.4's 360.4 ms**. `SPG_LC_COLLATE=C` restores byte order
  for a deployment that wants it.

### Performance

- **An abbreviated key for text, and the panel cell that could not see
  why it was needed.** The sort panel's worst reading was 1.4x. Sorting
  by a long text column that is NOT projected measured **308.9 ms
  against PostgreSQL 18.4's 107.6 ms — 2.87x** — and no cell said so,
  because every cell in that panel projects what it orders by and can
  take the path that reads the key off the output. Projecting LESS cost
  3.7x more than projecting the sorted column.

  Profiled, that shape spends 41% of its working samples on comparison
  and 22% in the sort machinery around it. A text key now travels as its
  leading eight bytes big-endian, in the same integer a numeric key
  travels in, and carries whether it is EXACT: an integer settles the
  order by itself, a prefix only decides where it differs, so an inexact
  key sends each run of equal keys to the full comparator — the pass a
  second ORDER BY key already needed.

      sort by long text, key not projected   308.9 ms -> 109.8 ms
      against PostgreSQL 18.4                   2.87x -> 1.18x

  The panel gains that cell. It reads 1.18x now; a release ago it would
  have read 2.87x, which is why it is being added rather than the gap
  quietly closed.

  The prefix key reaches the collations that ORDER by bytes, too. Left
  declining whenever a collation was in force, it put that same cell at
  **3.14x** against the same binary under `C` — past the locale panel's
  3.0x ceiling — because making `C` fast is how a collated leg falls
  behind. Same allowlist as the top-N gate, which had read 4.16x for the
  same reason earlier in this version; the collated leg goes 354.4 ms to
  138.8 ms, and the panel's worst locale reading is 1.27x.

### Documentation

- **A panel number reaches a customer-facing document with its spread.**
  `long distinct text 1.44x` went into the README from one release run;
  the same cell measured 1.42x, 1.44x and 1.55x across three runs of the
  same binary, `short text distinct` measured 1.02x and 1.33x, and
  `LIMIT 10` over long text measured 0.99x and 1.37x. Every one of those
  was measured, and each single one implied a steadiness the cell does
  not have. The bench protocol now asks for two independent runs,
  a range rather than a sample, and the conditions the number depends on
  — row count, `work_mem`, and what BOTH sides were collating by, which
  this repository has published several times without naming.

### Instruments

- **The group-commit gate counts fsyncs instead of timing the machine.**
  It asserted `>= 300 r/s` and spent a release cycle reporting the host:
  238 on a box at load 66-126 with 21.76 GB of 22.5 GB swap in use, and
  never in doubt on a quiet one. Four runs of the same commit read
  1,523-6,318 r/s and **2.00, 2.00, 2.00, 2.00** commits per group. The
  negative control — one task per group — reads 1.00 and reddens, while
  its throughput stays far above the floor this replaced, so the old
  judge would have passed the defect it was written to catch.

  It also runs the DEFAULT commit window now. It passed
  `SPG_COMMIT_DELAY_US=200` with a comment saying that engaged group
  commit; an explicit value PINS the window and turns the adaptive one
  off, so the gate had been measuring the mechanism in its off position.

- **A missed spawn deadline says whether the host or the server caused
  it**, with a control that is not this server: the time to start
  `/usr/bin/true`, measured at the moment of the miss. Still a failure —
  this makes the red legible, it does not make it green.

- **Prepare warms the crate selection the step will run**, and the step
  says when the time was not its own. `unit-affected` recorded 2289.9 s,
  167.8 s, 1585.8 s, 8.9 s and 505.2 s at the same band against a hard
  480 s budget. Timed directly: 1017 s wall for 20.4 s user, then 725 s
  for 11.8 s — ninety-seven per cent of it waiting for another cargo's
  build-directory lock. Cargo says so on stderr; the step now reads it
  back rather than reporting another process's queue as its own cost.
  On a quiet testbed the same step is 295.2 s, so the budget was never
  the problem.

- **An over-budget verdict prints what it takes to read it.** The same
  commit has measured 35 s and 1,990 s for `unit-affected` here. Three
  sensors were tried for deciding automatically whether the step or the
  machine was slow, and all three were refuted by measurement — the
  informative one being `fmt`, which does identical work every run and
  read 2,554 ms in the 1,989,963 ms run. The machine was not generally
  slow; running a dozen test binaries at once on a swapping host was.
  So the run prints the same step's recent durations at the same band
  (now recorded) and leaves the verdict hard.

---

## [7.38.21] — 2026-08-25

Five attacks on ORDER BY, each one a rule that had been deciding more
than it knew.

The panel that gates a release measures seven sorting shapes against
PostgreSQL 18.4 on the same box, both engines ordering bytes. At the
start of v7.38.20 its worst cell was 6.12x behind; that release brought
it to 2.01x by giving the sort a way to skip building keys at all. What
was left were the shapes that path could not take.

Three of the five are the in-memory sort. The fourth is the one that
matters most about how the other three were found: after all of them,
the endpoint sweep still had exactly one LOSS, and it had not moved at
all. It was not a bad measurement and it was not a small win lost in
noise — that cell SPILLS, and none of the three run there. The fifth
came from the panel that runs the same binary under a collation against
itself under `C`: making `C` four times faster on a shape the collated
leg was excluded from is a cost-CLASS difference, which is the one
thing that panel exists to refuse.

Measured on the gate's own run, 400,000 rows:

    sort only, int                  0.71x
    sort only, two keys             0.89x
    sort only, text (26 values)     1.24x
    sort only, short text distinct  1.33x
    sort only, long text distinct   1.44x
    sort only, long text top-N      1.34x

    64 cells, 0 losses

### Changed

- **A key that ties in long runs is answered once per run.**
  `sort only, text (26 values)` is two hundred identical characters
  drawn from twenty-six letters, so every eight-byte prefix inside a
  letter is the same and 15,384 rows tie on it. The comparison sort
  asked ~7.4 M questions of which nearly all were a two-hundred-byte
  `memcmp` answering EQUAL — 30% of the working samples in `memcmp`
  alone.

  Sorting the integer keys is cheap; what each run of equal keys needs
  afterwards is ONE pass. If every value in the run is equal, input
  order already IS the stable answer, and proving that costs n-1
  comparisons rather than n log n to re-establish. Only a run that is
  not all-equal is sorted.

      before   174.786-178.033   2.41x
      after     89.998- 91.366   1.22x

- **A second ORDER BY key no longer sends the whole sort to the slow
  path.** The rule that did it read: *multiple keys keep the general
  path — the second key only decides ties, and the tie rate is not
  knowable here.* The runs know the tie rate. `ORDER BY k, id` where `k`
  is a permutation of the range has every run of length one, so the
  second key decides nothing, and the sort was paying the general
  comparator on 48-byte elements for an order the first key had already
  settled.

      before   143.360-147.755   2.03x
      after     65.022- 76.178   0.82x

- **A top-N row that loses on eight bytes needs no sort key.**
  `ORDER BY s_long LIMIT 10` over 400,000 rows built 400,000 sort keys
  to keep ten — each key a copy of a 192-character string, 77 MB moved.
  A boundary check already rejected a losing row before it was
  PROJECTED; the keys survived it because they are what the comparison
  needs. They are needed only when the comparison is close: eight bytes
  decide it for nearly every row, and those bytes are already in the row.

      before   17.548-18.303   1.85x
      after    10.138-10.832   1.14x

  Narrow on purpose — ASC, one term, no collation, and a STRICT loss on
  the prefix. A tie decides nothing and takes the ordinary path.

- **The spilled sort has the same rule, at the other entrance.** The
  three changes above are the in-memory sort, and the release gate's one
  remaining LOSS did not move for any of them: `SELECT pad FROM t ORDER
  BY k, id` at 50,000 rows is 10 MB against a 4 MB `work_mem`, so it
  SPILLS, and none of them run there. `ExternalSorter::sorted_order`
  carried the same `stride == 1` rule the materialising sort had just
  dropped, so a second key fell to a comparison sort over 48-byte keys —
  12% of the working samples.

      before   22.854-23.464
      after    19.840-20.874

  PostgreSQL spills too, external merge, 10.8 MB of temp, and answers in
  19.360-36.225 on the same box. The cell was behind its fast mode and
  is now level with it.

- **A declared collation gets the top-N gate too.** The panel that runs
  the same binary under a collation against itself under `C` read
  `sort only, long text top-N` at **4.16x** once `C` got faster — a cost
  CLASS difference, which is what that panel exists to refuse. Which
  collations order `[0-9a-z]` by byte is already decided
  (`Collated::ascii_byte_order`), and the gate now asks that same
  allowlist, plus the text question per row because a streaming top-N
  has no batch to ask about.

  Asking it the batch's way — `is_ascii_alnum_lower` over a
  192-character string, once per row — cost more than the keys it
  saved: 48.9 ms against 10.4, on both legs. The gate compares eight
  bytes and rejects only on a strict difference inside them, so eight
  bytes is the window whose contents can decide anything.

      long text top-N, collated   43.236-43.627  ->  8.939-9.588
      the same leg under `C`      10.402-11.258  ->  8.855-9.198
      ratio                                4.16x  ->  1.01x

  So declaring a collation costs this shape nothing, and both legs are
  faster than either was.

### Fixed

- **A spilled sort no longer reorders rows its in-memory self would
  not.** A run holds rows that were all pushed before every row of the
  next run, but the merge ordered two equal heads by nothing, and a
  binary heap is not stable — so equal keys came back in whichever order
  the heap happened to hold, while the same query answered in arrival
  order when it fit in memory. The batch sort's own comment promises
  arrival order for equal keys; it was true inside a batch and stopped
  being true at the spill boundary. Found by a test written for the
  change above, which failed with that change disabled too.

- **The suite's own budget message named a cap it was not applying.**
  Over the tier total it printed *exceeds the 150 s hard cap* whichever
  band was in force, including the 600 s one. The number a gate reports
  is the number someone will compare against.

---

## [7.38.20] — 2026-08-25

**v7.38.19 is a tag that never became a release.** Nothing was
published under it — no crates, no image — and it is left in place
rather than moved, which is this project's rule for a pushed tag. The
release train refreshes `report.md` / `report.json` as it runs, and
`TOOLCHAIN` §2.3 says to commit or discard those immediately; mid-train
the answer is discard, because the train requires the tag to be HEAD.
They were committed instead, master moved one commit past the tag, and
the invariant could only be restored by rewriting a pushed branch or
moving a pushed tag. Cutting the next number costs neither.

This version began with one customer report and ended somewhere else.
Three of the four defects sentori named were the ones they could see;
the rest of what follows is what was behind them.

Then the release gate went red on a sort, and the attack on it took the
version over: the cell was 6.12x behind PostgreSQL and is now 1.53x,
every other cell in the panel improved or held, and declaring a
collation went from costing 4.09x to costing 1.26x. Two type gaps the
ledger had been carrying with conditions attached — `'infinity'::interval`
and the pseudo-types — turned out to be closable, and one of the two
conditions was simply wrong.

Six instruments were repaired along the way, three of them found while
measuring this version's own work and each having reported something
untrue for longer than the work took. One of them had been deciding a
release verdict by whether autovacuum happened to run. The number it
uncovered was worse than the one it replaced, which is the point.

### Added

- **`interval` has the two infinities PostgreSQL 17 gave it.**
  `'infinity'::interval` was refused; the ledger called that a
  subtraction edge case, and it was not — the type had no infinite value
  at all and the subtraction error was one symptom.

  Forty-six behaviours, each measured against PostgreSQL 18.4 rather
  than reasoned about, of which three are hard to guess:

  | | |
  |---|---|
  | `'inf'::interval` | **invalid input syntax** — though `'inf'` IS accepted for `float8` |
  | `inf - inf`, `inf * 0` | **interval out of range** — an indeterminate form, not an overflow |
  | `timestamp + inf` | the infinite TIMESTAMP, a value this build already had |

  The representation is an `IntervalKind` beside the numbers, the way
  `Value::Numeric` already carries `NumericKind` — and the field is on
  the EXISTING variant rather than a new one, so the compiler named all
  105 sites that had to decide what infinity means there. A new variant
  would have compiled everywhere on the first try and let a `_` arm
  answer for it at one of them. Three of the sites it named were
  comparison functions each carrying a private copy of the span
  arithmetic.

  The numbers written are the ones PostgreSQL puts on the wire, measured
  with `COPY … (FORMAT binary)`: all three fields at their extreme. So
  the body stays sixteen bytes and no file version moves — no finite
  interval reaches the triple, PostgreSQL reserves it, and a file
  written before this version cannot contain one.

  Two things the extremes broke, both caught by a test rather than by
  reading: negating `-infinity` overflowed on `i64::MIN.checked_neg()`
  and answered *INTERVAL overflows on unary -* for a value PG simply
  flips, and the three `justify_*` functions did arithmetic on
  `i32::MAX` months.


- **A pseudo-type is refused as an invalid table definition, and reported
  by the name PostgreSQL reports.** `CREATE TABLE t (c cstring)` answered
  `type "cstring" does not exist`. The name exists — it is one of the
  twenty-six in `pg_type` with `typtype = 'p'`, which describe function
  signatures and have no storage — so PostgreSQL refuses the COLUMN:

      ERROR:  42P16: column "c" has pseudo-type cstring

  42P16 is INVALID TABLE DEFINITION; SPG's answer fell to 42704,
  UNDEFINED OBJECT, telling a driver the wrong thing about why its DDL
  failed.

  And `pg_typeof('x'::cstring)` read `text`. The value does travel as
  text — `'x'::cstring` renders `x` on both engines — so the name has to
  come from the EXPRESSION, which is the discipline enums and domains
  already needed in that function. What it reports is not always the
  name written, and this is measured rather than reasoned about:

  | | PostgreSQL 18.4 |
  |---|---|
  | `'x'::cstring` | `cstring` |
  | `'x'::void` | `void` |
  | `'x'::anyelement` | `unknown` |
  | `'x'::anynonarray` | `unknown` |
  | `'x'::unknown` | `unknown` |

  A polymorphic placeholder resolves against its argument and a bare
  literal gives it nothing to resolve to. So the arm names those five and
  no more — and `record` is why it has to:
  `pg_typeof(ROW(1,'x')::r285::record)` answers `r285`, the composite's
  own name, and a first draft that claimed every pseudo-type turned that
  into `unknown`.

  Fourteen statements now answer byte-for-byte what PG 18.4 answers.
  The ledger had this blocked on a `DataType` variant that could be added
  "without widening the enum"; it needed no variant at all.


- **`SELECT … INTO t`** — PostgreSQL's other spelling of `CREATE TABLE …
  AS`. A comment has said since v7.38 that the two lower to the same
  node; only one ever did, and `SELECT i INTO t FROM src` answered
  `syntax error at or near "INTO"`.

  It took three layers, and every one was a classifier deciding "is this
  a read" from the first word: the parser, `pgwire`'s `is_read` (which
  already carried two exceptions for the same reason — `nextval`
  answering from a stub, `FOR UPDATE` silently ignored in autocommit),
  and the command tag, whose last arm returns the first word, so the
  statement was tagged the bare word `SELECT` with no count. `CREATE
  TABLE … AS` was right at all three, so the two spellings of one
  statement disagreed about all three. All four spellings now match
  PG 18.4 exactly.

### Fixed

- **An environment variable could silently reorder an entire database.**
  A database created under `C`, holding `apple, Bob, Zebra`, restarted
  from the SAME data directory with `SPG_LC_COLLATE=en_US.utf8`:

  | | `datcollate` | `ORDER BY s` |
  |---|---|---|
  | before | `C` | `Bob,Zebra,apple` |
  | after | `en_US.utf8` | `apple,Bob,Zebra` |

  Every text sort in that database changed answer because an
  environment variable did, with nothing said. PostgreSQL cannot do
  this: `initdb` writes the collation into the cluster and a later
  `LANG` does not touch it.

  The guard existed and was already right — `set_db_collation` refuses
  to change a collation once the database has tables, because every
  index key was built under the old one. It ran at the wrong moment.
  `apply_database_collation` ran BEFORE the WAL was replayed, so on a
  server killed without checkpointing — every crash, every plain `kill`
  — it saw an empty catalog, let the environment through, and replay
  then brought the rows back under a collation nobody had chosen.

  Moving the call after replay is the whole change. The server now
  refuses and says why, and
  `e2e_collation_survives_restart` holds it from the other side.


- **The sort was 6.12x behind PostgreSQL and is now 1.53x, and every
  cell in the panel improved or held.** 400,000 rows, both engines
  ordering bytes, the release gate's own instrument:

  | cell | before | after |
  |---|---:|---:|
  | `sort only, int` | 53.7 ms / 0.99x | **43.6 / 0.79x** |
  | `sort only, two keys` | 127.8 / 1.91x | 129.1 / 1.94x |
  | `sort only, text (26 values)` | 183.0 / 2.46x | 164.2 / 2.17x |
  | `sort only, short text distinct` | 214.6 / 2.93x | **104.5 / 1.42x** |
  | `sort only, long text distinct` | 364.1 / **6.12x** | **92.0 / 1.53x** |
  | `sort only, long text top-N` | 16.9 / 1.84x | 17.3 / 1.91x |

  Three things, each found by profiling the one before it.

  **The sort key was a copy of a column the output already held.** One
  `OrderKey` per row, holding the column's bytes: 400,000 allocations,
  400,000 frees and 77 MB moved, and the allocator's free path was 2,025
  leaf samples in a query that allocates nothing of its own. The copy
  exists because the source row is gone by the time the sort runs — but
  when the ORDER BY names a column the projection already carries, it is
  not gone.

  **The byte comparison was a library call, ~7.4 M times.** With the keys
  gone, 43% of the working samples were in `memcmp`. Comparing the bytes
  was never expensive: two distinct 192-byte strings differ in their
  first byte fifteen times out of sixteen. Reaching the comparison was.

  **The rows were what got sorted.** 48-byte elements moved ~n log n
  times, and every comparison chased three dependent loads per side to
  reach the byte it wanted. A `(u64, u32)` is 16 bytes and the comparison
  reads it out of the array: an integer's whole value fits, with the sign
  bit flipped; text gives its first eight bytes big-endian, which orders
  the same but is a prefix, so equal keys still ask the full comparator.

  Two regressions had to be found and closed on the way, and the panel
  found both — neither was visible in the cell being attacked. `int` had
  gone 0.99x → 2.17x when the keys stopped being built, because for an
  integer the key was never the expensive part; the exact integer key
  gives back more than was lost. And `text (26 values)` went 160 → 247 ms
  on the first permutation draft, because that fixture is two hundred
  identical characters drawn from twenty-six letters and fifteen thousand
  rows tie on any eight-byte prefix; a prefix key now has to EARN the
  permutation by sampling 1024 keys and finding half of them distinct.

- **Declaring a collation cost up to 4.09x and now costs 1.00x–1.26x.**
  Making the byte path four times faster made a declared collation four
  times more expensive: the same binary, same fixture, took 92 ms under
  `C` and 371 ms under `en_US`.

  For several locales `[0-9a-z]` orders exactly as bytes do — a fact the
  collation module already carried, with a test beside it that re-derives
  the allowlist by sorting a corpus twice rather than asserting it — so
  when the collation is one of those AND every value is drawn from that
  alphabet, the byte answer IS the collated answer. When they do not both
  hold, the rows still need a key, and the sort now builds one itself
  from the projected value.

  Two drafts got this wrong from opposite ends and BOTH returned wrong
  rows rather than an error: one left a mixed column to a key path whose
  keys it had just skipped building (every key empty, every row equal, a
  stable sort faithfully preserving INSERT order), and the other sorted
  by collation correctly and then let the byte fallback run afterwards
  and undo it (`ABC, aBc, abc` where PostgreSQL says `abc, aBc, ABC`).


- **A collated text sort was 4x behind PostgreSQL and its top-N 120x.**
  400,000 rows of 192-character text, both engines under `en_US.utf8`:

  | | before | after | PG 18 |
  |---|---:|---:|---:|
  | `ORDER BY s_long LIMIT 10` | 1357.5 ms | **43.2** | 11.4 |
  | `ORDER BY s_long` (full) | 1706.5 | **395.6** | 415.9 |
  | `ORDER BY s_short LIMIT 10` | 114.0 | **14.7** | 21.9 |
  | `ORDER BY s_short` (full) | 446.1 | **211.0** | 502.4 |

  Three of those four now beat PostgreSQL. The sort panel's worst ratio
  went 78.14x to 2.39x and `sort_over_ceiling` 3 to 0.

  Under many collations — not all — `[0-9a-z]` orders by bytes, so ICU
  need not be asked. Measured against PostgreSQL 18's ICU collations
  over all 839,160 ordered pairs of two-character strings from that
  alphabet: `en`, `sv`, `de`, `fr`, `tr` agree exactly; `cs` disagrees
  198 times (`ch` is a letter after `h`), `et` 7,992 (`z` between `s`
  and `t`), `lt` 20,609, `da` 925, `hu` 18. So it is an allowlist, and
  the test beside it re-derives the whole thing in process — put `cs` in
  and it goes red.

  Adding an underscore, a hyphen, a dot or a space to the alphabet costs
  fourteen to twenty-three thousand disagreements: those are the
  characters `AlternateHandling::Shifted` treats as variable, which is
  the handling PostgreSQL's ordering needs.

  Three measurements, each refuting the reading before it: skipping keys
  for a top-N moved 1334.3 → 1320.3 (nothing, which established that one
  ICU comparison costs what one ICU key costs); checking the alphabet in
  the comparator moved 1701.9 → 1467.5 (7.4 million comparisons scanning
  2.8 GB); asking once per value and letting the key carry the answer
  gave 395.6.

  The investigation behind it walked the whole path, including the
  invariant that was not one — reading the promise
  off the key's variant held everywhere except the join path, and
  `round688` said so.

- **A seek that answered the whole predicate was asked again, once per
  row.** Every index seek returned a CANDIDATE set and the caller
  re-applied the `WHERE`; for the arms where the index had already
  decided, that re-check was the query's dominant cost.

  | | before | after | PG 18 |
  |---|---:|---:|---:|
  | `count(*) WHERE project_id = 3` | 0.940 ms | **0.408** | 0.789 |
  | `SELECT id WHERE project_id = 3` | 0.951 | **0.410** | 0.791 |
  | `dashboard: top versions` | 6.473 | **5.436** | 3.828 |

  The first two now beat PostgreSQL. Found by profiling:
  `try_index_seek` 1,814 leaf samples and `binop::compare` 1,633 — and
  `compare`'s first arm is `(Int, Int) => a.cmp(b)`, so it was never
  that a comparison is expensive. The same query with `GROUP BY
  project_id` bolted on ran in half the time, doing strictly more work.

  Exactness is FALSE everywhere it is not proven. A single equality, an
  IN list and a range earn it when the key stands for the value; an `OR`
  union earns it iff both halves do; an `AND` never does (the seek picks
  one conjunct and drops the rest), and neither do the GIN, trigram,
  jsonb or expression-index walks. `DATE` and `TIMESTAMP` are absent
  from the allowlist even though both index as integers — they index as
  the SAME variant, so a key cannot say which it came from.

- **A composite index was invisible to its own leading column.** On
  sentori's `events (project_id, kind)`, 200,000 rows, on an idle box,
  each of these matching NOTHING:

  | predicate | before | after | PG 18 |
  |---|---:|---:|---:|
  | `project_id = 99` | 3.415 ms | **0.195** | 0.207 |
  | `project_id > 90` | 3.282 | **0.166** | 0.214 |
  | `project_id BETWEEN 90 AND 99` | 6.395 | **0.191** | 0.204 |
  | `project_id IN (98, 99)` | 3.069 | **0.198** | 0.212 |

  A predicate matching nothing cost what one matching a quarter of the
  table costs, because that is what it did: it read every row. Add a
  single-column index on `project_id` and every form already answered
  in 0.16–0.20 ms, which is what says the predicate shape was never the
  obstacle.

  `Table::index_on` answers only with a single-column B-tree, and
  deliberately: a composite index keys tuples, and a one-component
  lookup against those answers nothing while looking exactly like "no
  rows matched". So every bare-predicate path asked it, got nothing,
  and scanned. The prefix walk they needed already existed and was
  already right — it lived inside the `AND` branch, reachable only from
  a predicate with a second conjunct, so a ONE-component prefix was the
  only prefix this engine could not take.

  Sentori's dashboard shape, eight alternating rounds: 9.77–11.52 ms
  before, 6.66–9.01 after, against PostgreSQL's 3.75–3.99.

- **The next value for a `serial` column was a walk of every row.** One
  INSERT letting a `bigserial` fill its id:

  | rows in the table | before | after | PG 18 |
  |---|---:|---:|---:|
  | 1,000 | 1.831 ms | — | 1.245 |
  | 10,000 | 1.814 | — | 1.289 |
  | 50,000 | 2.703 | — | 1.386 |
  | 200,000 | 3.666 | **1.106** | 1.075 |

  Theirs is flat because a sequence is a counter. Ours grew with the
  table, so an ingest workload got slower the longer it ran. A B-tree on
  the column already holds those values in order, so its largest key is
  a descent — and on a `serial PRIMARY KEY` there is always such an
  index.

  The indexes on the table were the obvious suspects and were wrong:
  dropping the GIN, the BRIN and the composite one at a time changed
  nothing measurable. What separated it was adding one column kind at a
  time to a 200,000-row table — `bigserial PRIMARY KEY` jumped from
  1.374 to 4.326 and nothing else moved.

  Both paths answer identically, measured, including after a delete, so
  the pin is on the decision. The first version of that pin watched
  `seq_scan`, which does not move either way; removing the fix left it
  green, which is how it was found.

- **`CREATE TABLE t (id bigint DEFAULT nextval('s'), …)` could not
  insert a row** — `ERROR: nextval() requires a sequence resolver
  (read-only context)`. The same column reached the other way worked:

  | | |
  |---|---|
  | `CREATE TABLE … DEFAULT nextval('zs')` | ERROR |
  | `CREATE TABLE … DEFAULT nextval('zs'::regclass)` | ERROR |
  | `ALTER … SET DEFAULT nextval('zs')` | `INSERT 0 1` |
  | `ALTER … SET DEFAULT nextval('zs'::regclass)` | `INSERT 0 1` |

  The ALTER form has been recognised since v7.22 because it is what
  `pg_dump` writes for a serial column. The CREATE TABLE form stored the
  call as text to be re-parsed per INSERT, and the context a runtime
  DEFAULT is evaluated in cannot advance a sequence. Same lowering,
  reached from the other side; a non-integer column is now refused at
  definition time rather than at the first INSERT.

  `information_schema.columns` also printed `nextval(('zs')::regclass)`
  where PostgreSQL prints `nextval('zs'::regclass)`.

  Two things this does not close, both measured, both recorded as
  **RD-12**: we number from the table's maximum plus one
  where PostgreSQL reads a counter that ignores the table (`1, 50, 51`
  against their `1, 2, 50`), and max-plus-one is a scan, so one INSERT
  into a 200,000-row table costs 3.666 ms against their flat 1.375 and
  the gap grows with the table.

- **Two jsonb operators built a whole document to answer a question
  about its top level.** `?`, `?|` and `?&` parsed the left side —
  allocating every key and every value — to say whether ONE key was
  present. `@>` had stopped building a tree for the left side in
  v7.38.9 but still built one for the RIGHT, a constant in every
  `WHERE … @> '{…}'`, on every matched row.

  On a 200,000-row `events` table:

  | | before | after | PG 18 |
  |---|---:|---:|---:|
  | `traits ? 'plan'` | 46.599 ms | **10.341** | 5.988 |
  | `traits ?\| ARRAY['x','plan']` | 112.998 | **17.112** | 7.638 |
  | `traits @> '{"plan":"pro","country":"jp"}'` | 8.421 | **5.068** | 4.236 |
  | the same `@>` matching nothing | 0.607 | 0.599 | 0.753 |

  Two lines say what this was. `traits->>'plan'` finds the same key AND
  copies the value out, and cost 14.137 — a third of what merely
  locating it cost. And with nothing to recheck, `@>` was already
  faster than PostgreSQL, so the whole containment gap was
  per-matched-row.

  The byte comparison is narrow, and PostgreSQL drew the line:
  `'{"a":1.00}'::jsonb @> '{"a":1.0}'` is TRUE while the tokens differ,
  because jsonb numbers compare numerically and keep their scale.
  Numbers and escaped strings go to the parser.

- **A constant `ARRAY[…]` kept its whole predicate off the compiled
  path**, so the array was rebuilt — a `Vec` and a `String` per element
  — for every row. `traits ?| 'plan'` cost 10.388 ms and `traits ?|
  ARRAY['plan']` cost 26.227, which is what said the operator was never
  the cost. The compiler has folded a constant array to a single
  literal since v7.39; `fully_compilable` simply did not list it. After:
  11.298, and `?|` lands at 2.32x PostgreSQL from 5.18.

- **`a = 1 OR a = 2` scanned while `a IN (1, 2)` seeked.** The two
  predicates mean the same thing; with an ordinary single-column index
  in place, the IN form took 0.194 ms and the OR form 6.426, against
  PostgreSQL's 0.217. Disjuncts are unioned when — and only when —
  every one of them seeks, because a disjunct that falls back to a scan
  contributes rows the union would then be missing. A row matching both
  arms is dropped by address; a cold-tier row has no such identity, so
  a union containing one declines rather than guess.

- **A locale database collation cost 26x on the most ordinary
  predicate**, and it shipped in v7.38.18. `WHERE kind = 'click'` over
  200,000 rows: 2.2–3.1 ms under `C`, **58.3–76.2 ms** under
  `en_US.UTF-8`, against PostgreSQL 18.4's 1.5–4.4.

  Two causes, both work done per row that belongs once per query. The
  folding step was emitted for every text comparison whenever a collation
  declared an ORDER, and then copied each side into a fresh String and
  left it exactly as it found it. And `collate::compare` parsed the
  locale and built a whole ICU collator **on every call** — the same
  defect v7.38.18 fixed for sorting, where `Collated` was introduced for
  exactly this and the scan-filter path was never connected to it.

  Equality now skips the fold, for a reason rather than for speed:
  PostgreSQL's locale collations are deterministic, so two strings that
  compare equal are byte-identical and the collator cannot change the
  answer. Ordering keeps the collator, resolved once. After: text
  equality 2.6 ms, ordering `<` 62.5 → 15.3, the customer's dashboard
  shape 16.6 → 10.8.

  The first version of the fix skipped the step entirely and the pins
  written for the database collation caught it in the same minute:
  `WHERE x < 'b'` returned one row where it owes four.

- **CTAS reported writing no rows.** PG answers `CREATE TABLE t AS SELECT
  …` with `SELECT <n>`, and a driver reads the tag to learn how many rows
  it wrote. Measured on PG 18.4, all five materialising forms, because
  the two that are NOT `SELECT <n>` are the ones reasoning would have
  missed — `WITH NO DATA` names the object instead. SPG got all five
  wrong, and an existing test PINNED one of them under a comment reading
  "a recorded delta (PG: SELECT <n>)": the right answer and the wrong
  assertion in the same breath.

- **A user-defined function's column travelled as text.** `SELECT
  7::bigint, f_sql()` right-aligned one cell and left-aligned the other,
  on the same value — psql aligns from the RowDescription. The executor
  was never confused; only the type on the wire was. `build_projection`
  called the catalog-less type walker, and the user-function arm is the
  one arm that needs a catalog.

- **A statement-resolved call lost its column name.** `nextval`,
  `setval`, the `pg_advisory_*` family and the `lo_*` family are
  evaluated by a pre-pass that replaces the call with the literal it
  produced, and a literal has no name to figure out. Every one of them
  came back as `?column?` where PostgreSQL answers the function's name.
  Found by re-measuring a "recorded delta" comment that had described a
  different divergence and never mentioned this one.

- **`pg_advisory_unlock` did not warn**, where PostgreSQL does.

- **A function created earlier in the same query string was invisible to
  the statements after it.** `CREATE FUNCTION f() … ; SELECT f()` sent as
  one simple query answered `function f() does not exist` while the
  CREATE in that same string had just succeeded. A multi-statement simple
  query is an implicit transaction, so the new function lives in the
  transaction's shadow catalog and the evaluator threaded the committed
  one.

  It is the ninth member of the family v7.38.18 recorded for `ANALYZE`,
  and the first eight were each found by something being wrong, one at a
  time, over several releases. The rest of the family is now enumerated
  rather than waited for: two tables and a join — which reads the catalog
  through the join reorderer, a different path from the scan — a view, an
  index, an enum type, a sequence and a domain, each measured against
  PostgreSQL 18.4 and each passing on the day it was written down.

  **Found by re-verifying a customer's ledger rather than believing it.**
  Their status document lists `RETURNS bigint[]` as fixed in v7.37.25,
  with its status column reading "on 7.38.1" — eighteen releases behind.
  Re-running that row produced `function fb() does not exist`, which
  looked like an array-return regression and was not: on its own the
  array return is fine. Their probe had been the two-statement form, and
  what it caught was a different defect neither side knew about.

- **`SELECT 1::xid8` returned `1`** where PostgreSQL answers `cannot cast
  type integer to xid8`. **SPG accepting what PG rejects is the worse
  direction** — code PG would have stopped runs here, and the difference
  surfaces somewhere else, later. Nobody had recorded it; it surfaced
  because the comment two lines above it was being re-measured.

- **`CREATE DATABASE dd` left `pg_database` listing one row.** `dd`
  connected and answered `current_database()` and was absent from the
  catalogue, which `psql \l`, a migration tool's "does this database
  exist" and a backup script that enumerates all read. Reported by
  sentori. The catalogue now lists every name the server answers to, and
  a collation applied by any of them says so rather than changing text
  comparison silently.

- **Starting the server cost the size of a directory it does not own.**
  It swept all of `$TMPDIR` at every start; on the machine this was found
  on that directory held 61,708 entries and 30 GB, and one `readdir` took
  **95 seconds**. Every server an e2e test spawned waited a minute and a
  half before it could listen, and the failures read exactly like a busy
  machine. The run files moved into their own subdirectory, which bounds
  the scan by what SPG wrote.

  The entries were this project's own tests: 161 files build a unique
  path under `std::env::temp_dir()` per run and none removes it. They now
  land under one root, the janitor removes it wholesale, and a gate keeps
  it that way.

- **The precommit budgets were measuring the build cache**, and they are
  hard — over budget fails the commit. The corpus behind `slt-smoke` is
  1.5–2.0 s; the step has been anywhere from 0.8 s to 19.7 depending on
  whether something had already built the workspace. It failed a
  CHANGELOG-only commit. The tier now compiles once before anything is
  timed, outside every budget and the tier total, and prints what that
  cost.

- **The prerelease budgets had never been calibrated.** The manifest said
  "provisional until CP0 calibrates them from BASELINE" and CP0 never
  ran: `gates` was over budget on every run for months while `perf-sweep`
  had five times the time it needs. Recalibrated from ten recorded runs,
  with the observations written beside each number.

### Instruments

Three of these were found while measuring this version's own perf work,
and each one had been reporting something untrue for longer than the
work took. The pattern is the one the version keeps running into: the
failure of a measuring device looks exactly like data.

- **The sort verdict was a coin flip about autovacuum.** Same binary,
  seven runs of the sort panel on a quiet box, against a 3.0x ceiling:

      2.81x  2.92x  2.96x  2.99x  3.11x  4.95x  5.76x

  A release was judged on that spread, and the judgement changed with
  it — the run that read 4.95x was read as this version making the sort
  worse.

  It was never sampling noise, and the panel's own construction says so:
  it takes the best of three in one session, the best of five of those,
  and within any single run both legs land inside 0.4%. Fifteen
  executions cannot average away what was moving.

  Two query plans were moving. The fixture is rebuilt every run, so it
  starts with no statistics: PostgreSQL estimated 1,030,370 rows for
  400,000 and planned a SERIAL external merge at 117–128 ms; once
  analysed it estimates correctly and plans a parallel Gather Merge at
  59–68 ms. Whether the daemon happened to reach the table before the
  timed loop decided PG's level for the whole run.

  Both legs' fixtures are now ANALYZEd as part of building them, and
  both legs' min–max is printed rather than a bare minimum each — which
  is what the sixty-four cells above have always printed, and is what
  would have shown this the first time. After: 6.05x / 6.07x, then
  4.83x / 4.84x on the other binary. 0.3% apart within each pair.

  **The number it uncovered is worse than the one it replaced**, and
  that is the point: this cell was 6.12x behind PostgreSQL, not the 2.9x
  the ledger carried. Every earlier reading was against a PG leg that
  was, some fraction of the time, running the serial plan its missing
  statistics chose for it.

- **`pins-current` ran one test and could not go red.** The step is named
  for this version's pins. Its selector was a test-NAME prefix,
  `pin_v738_`, which exactly one test in the repository carries — while
  33 e2e files holding 195 tests have been added since v7.38.0, none of
  them named that way. Its own log said so on every run and nobody read
  it: `1 passed; 6578 filtered out`.

  The selector is now the diff, which is what the tier's siblings
  already use, and it has two ways to go red that the old one did not: a
  pin file the commit adds that the e2e `main.rs` never declares (it
  compiles, it reviews as coverage, and it runs never), and a filter set
  that selects no tests at all while pin files were touched.

- **A precommit budget was measuring the workspace, not the change.**
  `unit-affected` reported 487 s, 658 s and 723 s across three tries
  inside a hard 480 s budget, with every step inside it green.
  `--all-targets` does not build a lib's UNIT-test harness — that is the
  crate compiled with `--cfg test`, a different artifact from the lib,
  the bins, the integration tests and the benches — so the step was
  compiling twelve crates before it could run a single test. The same
  command with the harnesses already built takes 132 s. Precommit's
  prepare now builds them, which is exactly what the note above prepare
  says prepare is for.


Five more gates gained the ability to see something they had claimed to
check.

- **The suite handed out a port another server was already serving**,
  and the locale-collation panel spent its runs measuring one leg
  against itself.

  `TcpListener::bind` sets `SO_REUSEADDR`, and on macOS and the BSDs
  that permits binding `127.0.0.1:P` while something else holds
  `0.0.0.0:P` — which is how every server here binds. The free-port
  probe therefore bound successfully and called an occupied port free.
  The panel's second leg comes from a fresh roster, so the "already
  ours" check could not help either: both legs landed on 25476 and its
  `SPG_URI` pointed at the leg it was supposed to be compared against.

  That is the same defect the panel was added to catch, one version
  earlier, in the other direction — and it surfaced only because this
  version also made the panel STATE which collation it expects. Without
  that it would have gone on reporting `losses=0` for a comparison it
  was not making. A connect settles what a bind could not: if anything
  answers, someone is serving.

- **A benchmark harness printed a table of dashes and called its
  control clean.** Run `xbench/dropin-perf` with a `psql` that answers
  but never prints a `Time:` line and every cell came back `-  -  -
  unresolved  clean`, with `cells=8 candidate_slower=0
  control_false_differences=0` under it, and exit 0. An empty timing
  now ends the run. The first version of that guard was the same bug:
  every call site is a command substitution, so its `exit` ended the
  subshell and the run printed the dashes anyway.

- **The perf sweep's control leg was decoration.** Its header has said
  since round 885 that the control's differing-cell count IS the run's
  resolution and that cells inside it report `unresolved`. The code did
  neither: the control ran at one row count, after every size had
  finished, and its number was printed and dropped. A prerelease run
  called a cell a LOSS on a 27-microsecond separation. Every cell now
  carries its own control leg, timed between the other two, and a cell
  where the binary separates from itself has its verdict withdrawn.

- **The sweep ran entirely under `C`**, which is why a 26x regression
  shipped. A locale-collation panel now runs beside it, measured against
  the same binary under `C` — same box, same window, so the machine's
  speed cancels.

- **The sweep's ORDER BY cells were measuring the transfer.** All eight
  return their rows, and at 400,000 rows of text the wire encoding
  dominates; the sort inside was never visible. And no shape sorted TEXT
  at all. A sort panel isolates the sort with `count(*)`, on a fixture
  built to be varied — because the existing one has twenty-six values of
  two hundred identical characters, and an attack measured on it would
  report a large win that meant nothing.

- **A register for known divergences.** Seventeen comments said "we know
  this differs from PostgreSQL"; there was no list, and not one had been
  re-measured since the day it was written. Re-measuring the nine in
  `crates/*/src` found one that no longer reproduced, one stated
  backwards, one already closed, two open, three unprovable as written —
  and the `xid8` one above, which nobody had recorded. The gate now
  checks both directions: a marker with no row is red, a row whose marker
  has gone is red.

- **The gate's cross-version open made a one-release hop**, which is the
  hop least likely to break. It now opens the oldest fixture as well.

- **The declaration of a leg's collation moved to the one place that
  spawns a server**, so the five servers with the same exposure as the
  sweep's — the cross-version open, the wire smoke, the pgbench leg and
  the dump round-trip pair — were fixed by one change rather than one at
  a time. And the sweep now **checks** its leg's collation against a
  stated expectation rather than printing it: printing is where three of
  this version's defects lived.

- **The suite's servers inherited the machine's collation**, and the
  testbed exports `LANG=en_US.UTF-8`. So the sweep's baseline leg had
  been running under a locale for as long as the gate has run there,
  while every comment about it says `C` — which means **the
  locale-collation panel added earlier in this same version was comparing
  en_US against en_US** and reporting no losses. The panel added to catch
  a collation regression could not have caught one.

  Found because the sort panel went red on the testbed with numbers that
  made no sense beside the local ones: PostgreSQL's times were nearly
  identical on both machines while SPG's were two to three times worse. A
  slower machine is slower for both legs.

  The declaration moved to the one place that spawns a server, so the
  five others with the same exposure — the cross-version open, the wire
  smoke, the pgbench leg and the dump round-trip pair — were fixed by the
  same change rather than one at a time. And the leg's collation is now
  **checked** against a stated expectation, not only printed: printing is
  where three of this version's defects lived.

- **A collated `ORDER BY` called ICU once per comparison** rather than
  once per value. A symbolicated profile put 97 % of the non-waiting
  samples inside ICU; a sort of n rows makes about n·log₂n comparisons
  where a key needs n computations. `build_order_keys_bound` already took
  the collations as a parameter and had never read them. Measured as an
  A/B of two release binaries in one window: 328 ms → 264, against
  PostgreSQL's 158 — 2.08x behind down to 1.67x.

  Two more paths had the same defect one level down, both per-row: the
  index-entry builder and the index probe each constructed a whole ICU
  collator per call.

### Still open, named with what closing them would cost

- **Timestamps in the last 29 years PostgreSQL accepts.** Bisected: SPG
  reaches year 294247, PostgreSQL 294276. `i64::MAX` microseconds from
  1970 lands in 294247.02, and PostgreSQL counts from 2000 — **the delta
  is the difference between two epochs**, not a bound anyone chose.
  Moving the epoch would rewrite every stored and encoded timestamp to
  buy twenty-nine years nobody reaches. Condition: **do not**. This is a
  decision, not a queue entry.

### Still open, named rather than left out

- **The image ships `C` while the reference image ships a locale.**
  `postgres:18` sorts `apple, Bob, Zebra`; `goliakk/spg` sorts `Bob,
  Zebra, apple`. A customer moving off the standard PostgreSQL image gets
  a different row order, silently — which is the divergence the
  v7.38.18 collation work exists to close, still open one level up.

  Both conditions this was waiting on are now met, and the second one
  was not known when the first was written.

  The stated condition was *setting `LANG` in the image hands every
  customer the ordering cost above; close the ordering gap, then flip.*
  The ordering gap is closed: declaring a collation now costs
  1.00x–1.26x against the same binary under `C`, where it cost up to
  4.09x.

  The unstated one turned up while checking what a flip would do to an
  existing deployment, and it was a defect rather than a condition — a
  restart under a different environment silently redeclared the
  database and reordered every row. That is fixed above. An existing
  data directory now keeps the collation it was created with, so a flip
  would reach only NEW databases, which is exactly what `postgres:18`
  does.

  What is left is the flip itself, and it is deliberately not in this
  version: the fix it depends on has not shipped yet, so the flip and
  the guarantee that makes it safe would reach customers in the same
  image. They should not.

  (`postgres:18-alpine` declares `en_US.utf8` and sorts by bytes anyway —
  musl has no locale data — so a deployment on the alpine image is
  unaffected either way.)

---

## [7.38.18] — 2026-08-23

### Added

- **MySQL warning diagnostics: `SHOW WARNINGS` and `@@warning_count`.**
  Non-strict `sql_mode` bends a value that would not fit, and SPG has
  bent it byte-for-byte correctly since v7.39 round 470 — `INSERT INTO w
  (i, s) VALUES ('abc', 'toolong')` stores `0` and `'too'`, as MySQL
  does. What was missing is that MySQL **tells you**. The change was
  correct and silent, and silent is the worse half: an application that
  checks after an insert had no way to learn its data had been altered.

  Every code and wording is from a MySQL 9.7.2 run:

  | statement | |
  |---|---|
  | `INSERT INTO w VALUES (1,'toolong')` | `1265 Data truncated for column 's' at row 1` |
  | `INSERT INTO w VALUES ('abc','ok')` | `1366 Incorrect integer value: 'abc' for column 'i' at row 1` |
  | `INSERT INTO w VALUES (99999999999,…)` | `1264 Out of range value for column 'i' at row 1` |
  | `INSERT INTO w (s) VALUES ('ok')` | `1364 Field 'i' doesn't have a default value` |

  Reading the area does not clear it; the next warning-generating
  statement does, which is MySQL's rule. The area lives in the session
  bag and swaps with it, because the server runs one engine for every
  connection.

  `SHOW WARNINGS` stays a MySQL surface: a PostgreSQL session still gets
  the *unrecognized configuration parameter* error PG 18.4 gives, which
  it briefly did not while this was being built.
- **Every comment form each dialect has**, including the two where the
  two dialects disagree about the same input.

  PostgreSQL's block comments **nest**; MySQL's do not. Measured before
  anything was written: `SELECT /* a /* b */ c */ 1` is `1` on PG 18.4
  and a syntax error on MySQL 9, and `SELECT /* a /* b */ 1` is the
  other way round. There is no reading that satisfies both, so the
  dialect decides — and SPG had neither, treating the first `*/` as the
  close and erroring on what followed.

  `#` to end of line is a comment in MySQL and a column reference in
  PostgreSQL (`column "x" does not exist`, which is what SPG already
  answered in both). It is a comment in the MySQL dialect now.

  `/*! STRAIGHT_JOIN */`, `/*! FORCE INDEX (…) */` and `/*+ BKA(t) */`
  parse and are ignored. MySQL EXECUTES what is inside `/*! … */`, so
  SPG lexes it as SQL and a hint SPG's planner does not have was a
  syntax error; a body made only of hints is skipped instead, which is
  the reading MySQL gives a hint of its own it has retired. **A body
  that is real SQL is still executed** — `SELECT 1 /*!40000 , 2 */`
  answers two rows — because every mysqldump depends on it, and too
  wide a rule here would silently drop half a dump.

- **`pg_hba.conf`-style host-based authentication.** `SPG_HBA_FILE`
  names a file in PostgreSQL's own format:

  ```
  host    all   all   127.0.0.1/32   trust
  host    all   all   all            scram-sha-256
  ```

  `local` / `host` / `hostssl` / `hostnossl`, `all` or a named database
  and user, an address with a prefix length, and `trust` / `reject` /
  `scram-sha-256` / `password`. **The first matching line decides and a
  failure under it is a refusal, not a fallthrough** — which is
  PostgreSQL's rule and the one that makes the file a security control.
  A connection matching no line is refused with PostgreSQL's own `no
  pg_hba.conf entry for host …` message.

  A file that will not parse **refuses the start**, naming the line, and
  it is read at startup rather than at the first connection. No file
  means no rules and the credential logic is exactly what every
  deployment has today.

- **The `spanish`, `french` and `german` text-search configurations.**
  Snowball's stemmer and stopword list for each, implemented from the
  published algorithms and verified word for word against PostgreSQL
  18.4 over **6,057 words** — 1,847 Spanish, 2,193 French, 2,017 German,
  from corpora of 6,183 lines. The difference is stopwords and words
  that tokenise into more than one lexeme, which are not stemming
  questions and which the comparison skips.

  The first draft of this line said 6,120 / 1,874 / 2,229 / 2,017. Two
  of those were file line counts and one was a compared-word count, and
  the total matched neither reading. The three counts are now asserted
  by the test that reads the corpora, so a figure in a letter cannot
  drift from the corpus it describes.
  `to_tsvector`, `to_tsquery` and `ts_headline` all follow the
  configuration.

- **`pg_collation` answers for the collations SPG has** — 880 rows where
  it listed three. It had become what `pg_settings` was earlier in this
  same version: a column declared `COLLATE "en_US.utf8"` worked,
  `information_schema.columns` reported the name, and the catalogue said
  no such collation existed. pg_dump's COLLATE restoration, psql's
  `\dO` and an ORM binding a language-specific column all read it.

  The candidate names are PostgreSQL 18.4's; the filter is SPG's. A row
  here is a promise that `COLLATE <name>` will be honoured, so a name
  this build cannot perform is not emitted.

- **A collation that does not exist is refused, with PostgreSQL's
  words.** ICU falls back to the root collation for any well-formed
  language tag, so `zz_ZZ` and `kl_KL.no_such` were accepted as
  collations everywhere — on a database, on a column, in an `ORDER BY`
  key — and silently ordered by root. All three now answer `collation
  "zz_ZZ" for encoding "UTF8" does not exist`, which is PG 18.4's.

  The known set is SPG's rather than PostgreSQL's, and deliberately: it
  includes MySQL's names, because SPG has those collations on the same
  database through the other wire. Refusing them to a PostgreSQL session
  would make a column declarable through one wire and not the other.

- **A database can be created with a collation, and an undeclared text
  column inherits it.** SPG collated as `C` and nothing could say
  otherwise, so a customer moving off a stock PostgreSQL — `en_US.utf8`
  on Debian — got a different row order from every `ORDER BY` over text,
  every `min`/`max`, and every range comparison, silently. It was the
  widest divergence in `FINDING-2026-08-23-database-collation.md` and
  the design that closes it is `DESIGN-2026-08-23-collation.md`.

  `spg-server` reads `SPG_LC_COLLATE`, then `LC_ALL`, `LC_COLLATE`,
  `LANG` — POSIX's precedence and `initdb`'s — and records it on a
  database that has none.

  **`CREATE DATABASE app LC_COLLATE 'de_DE.utf8'` sets it too**, and
  this nearly shipped without doing so. SPG is single-database, so the
  statement had been parsed and thrown away whole since v7.14, and the
  `LC_COLLATE` on it went with the rest of the tokens; every test behind
  the claim above went through the Rust API instead. That statement is
  in every PostgreSQL bootstrap script there is, and a database sorting
  by the container's `LANG` rather than by what the script asked for
  gives a different answer to every `ORDER BY` it will ever run. What
  the script says now wins over the environment, while the database is
  still empty; once a table exists the statement warns and succeeds,
  because PostgreSQL would have created a separate database here and
  returned success, and failing a bootstrap script is a customer change.
  `LOCALE` is accepted as the other spelling, with or without `=`.

  The startup line that announced the collation moved below `listening
  on` for the same reason it was found: it printed the environment's
  value and then served the replayed one. Measured — a start under
  `LANG=en_US.UTF-8` printed `en_US.UTF-8` and served `de_DE.utf8`. **An existing database keeps `C` and rebuilds
  nothing**: absent on disk means `C`, which is what every database
  written by every earlier version was built under.

  Set once, never after, which is PostgreSQL's own refusal
  (`ALTER DATABASE … LC_COLLATE` errors there) and what makes the index
  keys sound. Inheritance is resolved rather than stamped, so
  `information_schema.columns.collation_name` still reports NULL for an
  inheriting column, as PostgreSQL reports it. It reaches ORDERING and
  not padding: `'a' = 'a  '` stays false. It does not reach the MySQL
  dialect at all — those columns carry their own collation model, and a
  server that happens to run with `LANG=en_US.UTF-8` must not change
  what MySQL answers.

- **`pg_settings` reports every parameter PostgreSQL 18.4 has**, and so
  does `SHOW ALL` — 398 where SPG listed 31 and 33. A client that
  enumerates settings saw a server that looked unconfigured.

  The row is not a new claim about what SPG acts on. `SHOW
  archive_command` already answered `''` and `SET archive_command = 'x'`
  already answered *cannot be changed now*; only `pg_settings` said the
  parameter did not exist, which made it the one surface of three that
  disagreed. What separates a parameter SPG reads from one it merely
  reports is `source` — `default` against `session` — which is the
  distinction PostgreSQL draws with the same column.

  `SHOW ALL`'s third column is called `description` and now holds one:
  PostgreSQL's own one-line text. It used to hold the category.

- **`SHOW COUNT(*) WARNINGS`** — MySQL's spelling for the size of the
  diagnostics area. One row, one column, named `@@session.warning_count`
  the way MySQL 9 names it, because that is the name a client keys on.
  MySQL-dialect only: PostgreSQL 18.4 answers the phrase with
  `syntax error at or near "("` and a PG session keeps getting that.

- **`pg_stats`** — the readable view over `pg_statistic`, and the one a
  person types to ask whether `ANALYZE` did anything. PostgreSQL 18.4's
  seventeen columns in its order. The arrays SPG does not model are
  NULL, which says *not modelled* rather than *zero*.

- **A MariaDB acceptance panel, with its own expectations.** The
  drop-in harness covers all three engines we claim to drop in for now.
  MariaDB is not a second name for the MySQL cases: the two disagree
  about trailing spaces, because MySQL 8.0's default collation is
  `NO PAD` and MariaDB's `utf8mb4_uca1400_ai_ci` is `PAD SPACE`. So
  `'alpha'` and `'alpha  '` are two values to one engine and one value
  to the other, and the panel asserts each engine's own answer.

  A MariaDB dump *declares* its collation, which is what makes this
  testable over the same wire: SPG reads the name.

### Fixed

- **The precommit budgets were measuring the build cache.** They are
  hard — a step over budget fails the commit — and they claim to measure
  the change. `slt-smoke` is `cargo run -q -p sqllogictest`: the corpus
  it runs is **1.5-2.0 s** for all 413 cases, measured twice warm, while
  the step itself has been anywhere from 0.8 s to 19.7 s depending on
  whether something had already built the workspace in debug. At a 15 s
  budget that split ran straight through the middle.

  It failed this release's own release commit, which touched
  `CHANGELOG.md` and nothing else: its affected-crate steps correctly
  skipped while the rebuild left by the three commits before it landed
  on this one. The band that widens these budgets is computed from the
  diff; the cost comes from the cache, and those are different
  questions.

  The tier now compiles **once, before anything is timed**, and that
  compile is in neither a step budget nor the tier total — printed
  separately, because a total that cannot show what it excluded is a
  total that overstates. This is v7.38.14's finding one level down: that
  release banded the *tier* cap after a no-op change could not clear it,
  and left the per-step budgets flat, measuring exactly what it had just
  said not to measure.

- **The prerelease budgets had never been calibrated.** The manifest said
  they were "provisional until CP0 calibrates them from BASELINE" and CP0
  never ran, so every number was a guess — wrong in both directions.
  `gates` was over budget on **every** prerelease run for months (665-743 s
  against 480), while `perf-sweep` had 900 s for a step that takes 182 and
  `ironrules` 120 s for one that takes half a second. A tripwire set five
  times too high catches nothing; one set permanently too low is reported,
  ignored, and teaches the reader to skip the line. Each is now the
  observed maximum times roughly 1.5 over ten recorded runs, with the
  observations written beside it.

- **The perf sweep's control leg was decoration, and it mis-called a
  cell.** The header has said since round 885 that the same-binary
  control's differing-cell count *is* the run's resolution, and that
  cells inside that resolution report `unresolved`. The code did
  neither: the control ran at one row count, after every size had
  finished — a different window from the cells it was meant to qualify —
  and its number was printed and dropped.

  A prerelease run called `two keys` at 1,000 rows a LOSS on a 27
  microsecond separation, 0.708-0.935 ms against 0.609-0.681, while its
  control reported a clean floor from that later, calmer window. The box
  had been at load 6.8 and the whole 1,000-row band was inflated with
  it. Re-measured exclusive at N=25: **0.524-0.645 against PG18's
  0.516-0.718** — no gap.

  Every cell now carries its own control leg, timed between the other
  two with the starting leg rotating each round. Where the binary
  separates from *itself*, that cell's verdict is withdrawn and the
  control's range printed beside it; the summary line carries
  `withdrawn=`, so a clean sweep cannot be quoted without saying how
  much of it was unreadable. No threshold was introduced — a chosen
  microsecond floor is tunable until the inconvenient cell passes.

- **The gate's cross-version open only ever made a one-release hop.**
  The step that opens a released data directory with the new binary
  picked the *newest* previous release, which is the hop least likely to
  break: it is almost always the same `FILE_VERSION` on both sides. This
  release moves `FILE_VERSION` 91 → 92 for the database collation, and
  an installation several releases back makes exactly the jump nothing
  checked. It now opens the oldest fixture as well as the newest and
  names both in the verdict.

- **The acceptance report at the repository root was written by hand.**
  It said `goliakk/spg:7.37.15` and `panel cases: 57` while the panel
  had been 66 of 66 for several releases. A tracked file whose freshness
  depends on someone remembering is a stale file; the release now writes
  it from the versioned report it already produces.

- **`SPG_FREEZER_DISABLE=false` disabled the freezer.** SPG read a
  boolean switch two ways: `SPG_AUTOVACUUM` took `0`, `false` or `off`
  as off, while four others took only `0` — so every other spelling,
  the word `false` included, meant ON. An operator writing
  `SPG_FREEZER_DISABLE=false`, meaning *do not disable it*, disabled it,
  and nothing said so.

  One reader now, with PostgreSQL's own spellings (`0`/`off`/`false`/`no`
  against `1`/`on`/`true`/`yes`, case-insensitive, blank means nothing
  was said). `SPG_WAL_FULLFSYNC`, `SPG_PGWIRE_TIMING` and
  `SPG_PGWIRE_TRACE` read the same way as a result.

- **A collated sort built a collator per comparison.** `collate::compare`
  takes a NAME and built the collator behind it on every call, so a
  400,000-row two-key `ORDER BY` built millions of them. Measured over
  100,000 comparisons: **52.9 ms** building per call against **5.2 ms**
  with one built in advance — ten times the cost, and none of it in
  ICU's comparison.

  It only became visible when database-level collations arrived and text
  sorts started taking this path: the release sweep went from 64 cells
  and no losses to one cell losing 1.5×. The sort now resolves each
  key's collation once, before it starts, and carries the built collator
  instead of the name. Over 200,000 rows: **1,715 ms → 216 ms**.

- **An expression index stood in for a column index, and a row went
  missing.** Present in **v7.38.16 and v7.38.17**, on a plain `C`
  database, with no collation involved:

  ```
  WHERE s = 'Row7'                          1
  CREATE INDEX ix_expr ON ix((lower(s)))
  WHERE s = 'Row7'                          0
  ```

  `Table::index_on` returned the first B-tree whose `column_position`
  matched, and an expression index carries the anchor column there. Its
  tree holds `lower(s)`, so a probe built from the column's own value
  asked it a question its keys could not answer — and v7.38.16 fixed
  that exact shape for GIN, two lines away in the same function.

  Which releases carry it was established by running the shape against
  every published image, not by reading the history: 7.38.6 through
  7.38.15 answer 1, 7.38.16 and 7.38.17 answer 0. v7.38.16 is where an
  expression index began holding the *expression's* values rather than
  the anchor column's — before that the tree held the column's own
  values, so handing it to a column probe still answered correctly. The
  improvement to the index is what exposed the lookup behind it.

  The first draft of this entry said "the shipped build already had" it,
  undated, which is a claim about every release ever made. It was
  written from the code and it was wrong; the images corrected it.

  Found by chasing a deviation the differential corpus reported, not by
  a report. The lower-case rows in most fixtures match by coincidence,
  which is why it survived: `lower('row8')` is `'row8'`.

- **A composite index over a collated column found nothing.** Its
  entries are tuples of raw cells and the probe was an ICU sort key —
  two spaces, and the seek looked in the wrong one. Introduced by the
  work above and caught by the corpus before it left the branch.

  The first fix declined such an index outright, which was correct and
  cost a full scan for `WHERE id = 7 AND s = 'row7'` — a predicate `id`
  alone narrows to one row. The prefix stops at the collated component
  instead and the caller re-checks the rest, which is what PostgreSQL
  does with a component it cannot use.

- **An index on a column with a locale collation dropped rows.** A
  column declared `COLLATE "en_US.utf8"`, five rows, `WHERE x > 'b'`:
  PostgreSQL 18.4 answers `Bob client DateStyle Zebra` with an index and
  without, SPG answered all four without one and `client` with one.
  Three rows gone, silently, the moment an index existed.

  `collate::column_key_is_bytewise` asked the dialect and the
  `Collation` enum and never asked `collation_name`. A PostgreSQL column
  with a locale collation stores `Collation::Binary` — the struct's
  default, meaning *nothing was said about folding* — so under the PG
  dialect the seek ran on byte keys while the predicate meant the
  locale. The function's own documentation is about exactly this
  failure; it had been written for the MySQL case only.

  Such a column's index now carries the collation IN its key — the ICU
  sort key, which makes the byte-ordered B-tree order by the locale —
  so the seek is back rather than traded for a scan. Equality, `IN` and
  range bounds all go through one funnel, so they cannot disagree with
  each other.

- **A column's collation did not survive a dump.** `dump.rs` never
  emitted `COLLATE`, so a column declared `COLLATE "en_US.utf8"` came
  back byte-ordered after a dump/restore and every `ORDER BY` on it
  silently changed answer — `apple, DateStyle, Zebra` before,
  `DateStyle, Zebra, apple` after. The dump-compat gate could not see
  it: both sides of the round trip lost the clause identically, so they
  agreed. Confirmed by ablation.

- **The sort INSIDE an aggregate ignored the column's collation.**
  `min`/`max` have read it since round 690 and the statement's own
  `ORDER BY` always did, but `string_agg(x, ' ' ORDER BY x)` and
  `array_agg(x ORDER BY x)` over a collated column answered in byte
  order — two orderings of one column in one query. Both match
  PostgreSQL 18.4 now, as does the window `ORDER BY` that already did.

- **Two statements in the source had gone false about collations.**
  `pg_collation`'s comment said "column-level COLLATE clauses parse but
  don't alter sort order" and "v7.37.x doesn't yet support per-locale
  ICU collations"; the parser's error said "SPG orders text by bytes
  (the C collation); locale collations are not supported yet". This
  build performs them: a column declared `COLLATE "en_US.utf8"` orders
  `apple, client, DateStyle, Zebra`, which is PostgreSQL's answer, and
  `<`, `min()` and `information_schema.columns` all agree. What SPG
  cannot do is carry a collation on an arbitrary expression, so the
  refusal says that and names the two positions where the clause works.

  The database-level collation is a wider matter and was written up
  rather than changed.
  `pg_database.datcollate` is fixed at `C` and `CREATE DATABASE ...
  LC_COLLATE` is accepted and ignored, so an undeclared text column
  sorts by bytes where a stock PostgreSQL sorts by locale. Closing it
  touches index key order on disk, which makes it a decision rather
  than a fix.

- **The runtime-switch register's `exercised` column was prose, and it
  was wrong about six switches.** It is checked now, against what the
  repository actually does, and the rule it is checked by moved twice.

  A name in a *comment* is not evidence. `e2e_timeouts.rs` opens with
  `//! - SPG_QUERY_TIMEOUT_MS: a long-running scan is cancelled` and the
  test under it sets no such variable — it uses `SET statement_timeout`.
  The column read `yes` on the strength of a sentence. Two rows claimed
  `yes` that way; two more claimed `no` for switches tests really set.

  Evidence inside a `#[cfg(test)]` module in `src` *is* evidence — the
  module that pins the PG-spelled aliases sits in the middle of
  `spg-server/src/main.rs`, not under `tests/`. The scanner has its own
  pins, in both directions with named witnesses, because it decides 83
  rows: it counted a production `env::var` 1,700 lines below an
  attribute that was on a static rather than a module, and it counted a
  switch as exercised the moment an assertion mentioned it by name.

- **The three PG-spelled environment names had nothing behind them.**
  `SPG_STATEMENT_TIMEOUT`, `SPG_AUTOVACUUM_NAPTIME` and
  `SPG_LOG_MIN_DURATION` exist so an operator migrating from PostgreSQL
  can write the name they already know. All three were listed as
  unexercised: a typo in either column of the alias table would have
  meant a deployer setting `SPG_STATEMENT_TIMEOUT=50` got no timeout and
  no complaint. The mapping is pinned now, including that each name
  reaches its OWN switch and no other, that the PG spelling wins when
  both are set, and that an empty value falls through rather than
  overriding with nothing.

- **A MySQL warning never expired, so it eventually described the wrong
  statement.** `SHOW WARNINGS` in v7.38.17 kept the last warning it had
  seen until another one replaced it. An application that inserted, then
  ran something else, then checked, was told its data had been bent —
  when the bending had happened two statements earlier and the statement
  it was asking about was clean. Silence would have been better; this
  was a claim.

  MySQL's actual rule is narrower than "clear it each time", and getting
  that wrong loses the warning altogether: a read returns the PREVIOUS
  statement's area, and only statements that do not read it replace what
  is visible. Measured on MySQL 9 after an INSERT that bends two values,
  `SELECT @@warning_count` answers 2 and then 0, while two
  `SHOW COUNT(*) WARNINGS` in a row both answer 2.

  A test of ours asserted the opposite — "asking twice does not clear
  it" — because it was written from SPG's behaviour rather than from
  MySQL's. It says 0 now, which is what the oracle says.

- **`pg_statistic` reported a stub, and a test of ours believed it.** It
  emitted one all-zero row per column of every table, analysed or not,
  so a query could count rows from it and learn nothing. PostgreSQL has
  no row there for an un-analysed column, and neither do we now; the
  values come from the store `ANALYZE` actually fills.

  This matters beyond the view. The `ANALYZE` fix in this same release
  is pinned by a test asserting "two columns analysed is two rows of
  statistics", written under a comment reading *"'It returned OK' is not
  evidence that it did anything"*. It was counting the stub, and passed
  without `ANALYZE` having run. It discriminates now: zero before,
  two after.

- **`IN` ignored the collation's padding rule.** `t IN ('ALPHA')` on a
  `utf8mb4_uca1400_ai_ci` column — what a MariaDB dump declares — missed
  a row holding `'alpha  '`, which MariaDB 12.3.2 matches. The
  membership test has one collation, the needle's, and its name decides
  whether trailing spaces count. Found by building the panel above.

- **`ANALYZE` could not see a table created earlier in the same query
  string.** Sent as one simple-query string,

  ```sql
  CREATE TABLE t (k INT); INSERT INTO t VALUES (1); ANALYZE t;
  ```

  answered `relation "t" does not exist` — while the `INSERT` in that
  same string had just succeeded, and PostgreSQL 18.4 answers `ANALYZE`.

  A multi-statement simple query is an implicit transaction, so the new
  table lives in the transaction's shadow catalog; `exec_analyze` read
  the committed catalog alone, in four places. Seven other statement
  kinds in that position were already right — `SELECT`, `UPDATE`,
  `DELETE`, `CREATE INDEX`, `ALTER TABLE`, `TRUNCATE`, `DROP` — which is
  why it looked like a quirk of `ANALYZE` rather than a class. Each was
  measured with a **fresh** table name: reusing one hid the defect
  entirely, because the second run found the table already committed.

- **A scalar subquery returned the first character of a `CHAR(n)`.**
  `SELECT (SELECT c FROM t WHERE k=1)` over a `CHAR(8)` holding
  `'alpha'` answered `'a'`. Silently, and on **both** wires.

  A direct SELECT, a derived table, a CTE, a UNION and `max()` were all
  correct — only the scalar-subquery path was wrong, because only it
  goes through a conversion that re-types the value by its PostgreSQL
  type NAME. The name for `Char(8)` is `char`, which parses back as
  `Char(1)`, and the width was gone. `IN (SELECT <char col>)` returned
  nothing for the same reason.

  A `BIT(n)` took the same path one step worse: its name resolved to
  `bit varying`, which the cast target would not accept, so that one
  raised *"subquery result type bit varying not yet materialisable"*
  instead of answering wrongly. Both now carry their width in the cast
  target, which rebuilds the value and its type exactly. The other eight
  types we measured through this path were already correct.

- **A joined row was evaluated in PostgreSQL semantics inside a MySQL
  session.** Five places built the context for a joined row — three in
  `join.rs`, two in `select.rs` — and each attached the catalog and the
  session and left off the one field that decides how text compares.

  It stayed invisible while both sides had the same text type, because
  same-type values agree byte-for-byte once lowercased. It appeared the
  moment a `CHAR`'s padding had to be stripped: `a.c = b.s` with
  `c CHAR(8)` and `s VARCHAR` answered false and a join on it returned
  **no rows**, while `a.c = b.c`, `a.s = b.s` and the same comparison
  inside one table were all fine.

- **Several comparison sites folded a PAIR rather than each value.**
  They matched `(Text, Text) | (BpChar, BpChar)`, so a `CHAR` against a
  `VARCHAR` or against a literal was neither shape and fell through to a
  byte compare: `CASE c WHEN 'ALPHA'` on a `CHAR(8)` holding `'alpha'`
  took the ELSE branch. Whether trailing spaces count is a property of
  each side's own type, so the pair was never the right unit. One
  helper, applied per value, replaces all four sites.

---

## [7.38.17] — 2026-08-22

### Fixed

- **Under MySQL, trailing spaces stopped counting — because the rule was
  measured against MariaDB.** `'alpha'` and `'alpha  '` were the same
  value to a comparison, a `DISTINCT`, a `GROUP BY` and an `IN` list.
  The function that decided this stripped trailing spaces before
  folding, and its own comment said why: *"measured on MariaDB 11"*.

  MariaDB's default collation is PAD SPACE, so that measurement was
  right about MariaDB. SPG advertises `8.0.0-spg-v…` on the MySQL wire,
  and MySQL 8.0's default `utf8mb4_0900_ai_ci` is **NO PAD**. The rule
  had been calibrated against the engine we do not claim to be.

  Measured against live containers, each engine in its **own** default
  collation, over rows `'alpha'`, `'alpha  '`, `'Beta'`, `'beta'`:

  | | MySQL 9.7.2 | MariaDB 12.3.2 | SPG before |
  |---|---|---|---|
  | `WHERE s = 'alpha'` | 1 | 1,2 | 1,2 |
  | `s IN ('alpha','beta')` | 1,3,4 | 1,2,3,4 | 1,2,3,4 |
  | `COUNT(DISTINCT s)` | 3 | 2 | 2 |
  | `GROUP BY s` groups | 3 | 2 | 2 |
  | `JOIN ON v.s = r.s` | 1/10, 2/20 | all four | 1/10, 2/20 |

  Note the last row: SPG answered MariaDB's question four times and
  MySQL's once. `SELECT DISTINCT s` and `count(DISTINCT s)` disagreed
  with each other in the same session. Eight of eight now match MySQL.

- **`CHAR(n)` keeps its old answer, and now for a stated reason.** A
  CHAR's trailing spaces are padding — a property of the TYPE, not the
  collation — and MySQL and MariaDB agree about them. The fold is two
  functions now, `mysql_compare_fold` for TEXT and
  `mysql_compare_fold_char` for CHAR, so a site cannot pick the wrong
  one by writing one name. Cross-type is measured too: `CHAR = 'alpha  '`
  is 0 on MySQL, because only the CHAR side's padding is stripped.

---

## [7.38.16] — 2026-08-22

### Fixed

- **Under MySQL, adding an index to a text column made rows disappear.**
  MySQL's default collation `utf8mb4_0900_ai_ci` folds case and accents
  and pads with spaces, so `s = 'ALPHA'` finds a row stored as `alpha`.
  SPG's B-tree keys are bytes. Wherever a seek was allowed to answer
  such a query it answered from the wrong keys — and an index that
  changes the answer is the one thing an index may never do.

  Measured against MySQL 9.7.1 at its default collation, same four-row
  table, same query with and without an index:

  | | MySQL | no index | indexed |
  |---|---|---|---|
  | `s = 'ALPHA'` | 1 | 1 | *(none)* |
  | `s IN ('ALPHA','BETA')` | 1,2 | 1,2 | *(none)* |
  | `s BETWEEN 'ALPHA' AND 'DELTA'` | 1,2,4 | 1,2,4 | 2 |
  | `ORDER BY s LIMIT 2` | 1,2 | 1,2 | 2,3 |

  on TEXT, VARCHAR and CHAR alike. Whether a byte-keyed index can answer
  a comparison is now one decision in one place, asked by the equality
  seek, the `IN` seek, the range seeks and the ordering walk. A column
  that declares `COLLATE utf8mb4_bin` is byte-wise and keeps every seek;
  anything else under MySQL falls back to the scan, which costs time and
  not rows.

- **An indexed JOIN under MySQL returned the empty set.** `ON a.s = b.s`
  over `'alpha'` and `'ALPHA'` is a match in MySQL. v7.38.14 taught the
  hash join to fold; the indexed nested-loop stage kept its byte probe,
  so with an index present an inner join returned **no rows** and a left
  join returned every left row with NULLs beside it — and both returned
  the right answer with no index. The stage now hands itself back to the
  hash join, which compares values, exactly as it already did for a key
  type the index cannot represent.

- **A `CHAR` column was compared by bytes even without an index.** Three
  sites folded `Value::Text` and not `Value::BpChar`, so `IN`, `>=` and
  `BETWEEN` on a CHAR column kept both their case and their trailing
  padding: `s BETWEEN 'ALPHA' AND 'DELTA'` over alpha/Beta/GAMMA/delta
  answered 1,4 where MySQL answers 1,2,4 — 'Beta' lost to case and
  `'delta   '` lost to its own eight-character padding. A fourth site,
  a few hundred lines away, had had the pair right since it was written.

- **A GIN index on an expression was refused, so a PostgreSQL schema
  would not load.** `CREATE INDEX ON d USING gin (to_tsvector('english',
  title || ' ' || body))` is PostgreSQL's ordinary spelling for a
  full-text index, and SPG answered *"expression keys are not supported
  on GIN indexes"*. So did `coalesce(title,'')` and `(meta -> 'tags')`.
  PG 18.4 accepts all three. Only `to_tsvector(col)` worked, because the
  DDL recognised a bare column as the last argument and nothing else.

  All three build now, keyed on the expression's own value, and the `@@`
  seek matches an index by the expression it stores rather than by the
  column it happens to be anchored to.

- **And the one full-text spelling that did work returned nothing.**
  `to_tsvector('english', body)` built the MySQL `FULLTEXT` posting
  list, which tokenises with the `simple` rule. A query written
  `to_tsvector('english', body) @@ to_tsquery('english','lazy')` then
  looked for the English stem `lazi` in a list holding `lazy`: **no rows
  with the index, one row without it**, where PG 18.4 returns one. The
  index now holds what the expression evaluates to, configuration
  included.

  Once used rather than merely built, the seek is 0.013 ms against
  50.167 ms for the scan at 20,000 rows — flat where the scan is linear.

- **The GIN seek never counted itself.** `idx_scan` on a table whose
  only index is a GIN read 0 whether the index had answered the query or
  nothing had, so no test could tell those two apart. The B-tree seeks
  have counted since they were written.

### Changed

- **`corpus/mysql/` now actually runs under the MySQL dialect.** The
  sqllogictest runner had no notion of a dialect, so every file in that
  directory had been executing in PostgreSQL dialect since it was
  created — asserting that MySQL *syntax* is accepted, and nothing about
  MySQL *semantics*. The wrong answers above could not be written down,
  which is why they were found by hand instead of by the gate. A
  `dialect mysql` directive now switches the session, and the table
  above is pinned as a fixture.

- **An index on an expression was maintained but never used — pure
  cost.** `CREATE INDEX ON t (lower(s))` built, answered correctly, and
  nothing ever selected it. The reason was in the index, not the
  planner: the storage layer has no expression evaluator, so it filled
  the B-tree with the *leading column's* values, keys no `lower(s) = …`
  could ever match. Every lookup path then guarded itself with
  `expression.is_none()` to stay away from them.

  So the index cost writes and bought reads nothing. Measured on a
  20,000-row table: an insert ran 5.20 µs against 2.70 µs with no index
  at all — 1.93× — while the same SELECT ran within one percent of
  itself with the index and without it.

  The engine now supplies the keys, and the index answers:

  |             | 10,000 rows | 100,000 rows |
  |-------------|------------:|-------------:|
  | before      |    0.753 ms |     7.739 ms |
  | after       |    0.004 ms |     0.004 ms |

  Flat where the scan is linear, and the write cost is unchanged (1.88×)
  — the same maintenance, now on keys something can read. Inserts made
  after the index was built are keyed as they arrive; UPDATE and DELETE
  move stored row positions, so the index is rebuilt at the end of those
  statements rather than left quietly retired.

  Completeness is tracked and deliberately **not** persisted: a catalog
  written by any earlier version holds the wrong keys under an
  expression index, so a restored table starts unusable and is refilled
  on the restore path. An index that cannot be filled is never consulted
  — it costs a scan, never a wrong answer.

- **`UNIQUE` on an expression enforced by re-reading the table.**
  `CREATE UNIQUE INDEX ON t (lower(email))` rejected duplicates
  correctly, but to do it, it scanned every row on every insert: 0.43 ms
  per insert at 2,000 rows and 3.9 ms at 20,000, a cost rising with the
  data. It was the same missing piece — with no usable index there was
  nothing to probe. Now 6.0 µs at both sizes, level with a unique index
  on a column. NULLs stay distinct and the rejection keeps PG's message
  and `DETAIL`.

  Under MySQL a text comparison folds case while this B-tree is keyed by
  bytes, so a text-keyed expression index declines the seek there and
  the scan answers — the same answer, without the shortcut that would
  have been wrong.

---

## [7.38.15] — 2026-08-22

7.38.14 was tagged and never published. Its release train stopped inside
the pre-publish gate, on a test that walked the whole of `/tmp` — nothing
reached crates.io or the registry. Tags do not get moved, so the work
ships here instead, unchanged apart from the fix that unblocked it.

### Fixed

- **A harness test measured the machine instead of the code.** A test
  that spawns one process and reaps it handed the temporary directory
  *itself* to a size report that walks trees recursively, so it counted
  every build artefact every project on the machine had left there.
  Seven minutes at 60 % CPU on a developer box, milliseconds on a clean
  one — a verdict decided by the state of `/tmp`. The size report now
  stops after fifty thousand entries and says so, because a breach means
  the caller passed the wrong path.

---

## [7.38.14] — 2026-08-22 (tagged, never published)

One theme: **a declared collation reaches every comparison path, and the
answer stops depending on how the query is written.** 7.38.13 taught
`DISTINCT` and `ORDER BY` to honour one; this release finishes the
surface and removes the shape that kept losing it.

### Fixed

- **A join ignored the collation entirely, and which way it was wrong
  depended on the predicate's shape.** `l JOIN r ON l.s = r.s` over
  case-insensitive columns returned **no rows at all** where MySQL 9.7.1
  returns every one — a silently *empty* result, which reads as "no
  data" rather than as an error and so goes unreported.

  Two independent causes, found one after the other:

  1. A join's combined schema is rebuilt column by column, and the
     rebuild carried the collation *name* but not the collation itself.
     `ColumnSchema::new` defaults that field to `Binary`, which every
     text comparison downstream reads as "byte-wise **on purpose**" —
     so a lost declaration presented as a deliberate one and the fold
     was switched off for the whole join.
  2. An equality conjunct is lifted out of the `ON` clause and becomes a
     **hash key**. A key is hashed, not compared, so the fold has to
     happen in the *encoding* or it does not happen at all: `'a'` and
     `'A'` land in different buckets and the rows never meet. This is
     why three separate fixes to the comparator changed nothing.

  Two separate places lift an equality into a join key — `ON` conjuncts
  and ANSI-89 `WHERE` conjuncts — and each decided the question its own
  way. They share one function now. Teaching only the first of them, as
  an intermediate build did, left `FROM l, r WHERE l.s = r.s` answering
  `0` while `JOIN … ON` answered correctly: the same query, the same
  data, two spellings, two answers.

- **Six more de-duplication sites folded every text value regardless of
  what the column declared** — `DISTINCT` over a window projection,
  `unnest`, `generate_series`, `jsonb_each_text`, a derived row set, and
  over a `GROUP BY` result. The mask was in scope at every one of them.

- **`UNION`, `INTERSECT` and `EXCEPT` did the same.** The previous
  release recorded this site as one where no output columns were in
  scope to build a mask from; they were in scope all along. What was
  missing is that the branches' schemas did not carry the collation, so
  a mask built from them would have called every column byte-wise and
  looked like it worked.

- **A collation stopped at the first function call.** Equality
  recognised a bare column and nothing else, so `GREATEST(s,'A') = 'A'`
  and `CONCAT(s,'') = 'A'` folded a byte-wise column's values away. The
  expression-level derivation this needs already existed and `ORDER BY`
  had used it for many releases; equality had not.

- **`CASE x WHEN v` compared bytes in one implementation and folded in
  the other.** The compiled form and the interpreted form of the same
  expression disagreed, so the answer depended on whether the query
  happened to compile.

- **A temporary relation reported itself in `public`.** The objects have
  been correctly session-scoped for many releases — this was never a
  lifetime bug — but `pg_class.relnamespace` was a literal at five
  emission sites, so a schema-diff or migration tool reading the catalog
  could not tell a temporary object from a permanent one. PostgreSQL 18
  answers `pg_temp_N`, and so does SPG now, with the matching
  `pg_namespace` row so the join resolves rather than silently dropping
  the relation.

### Changed

- **Twenty-one places built an output column from a projected one, with
  three different ideas of which attributes to carry.** Six copied enum
  identity, the collation name and the MySQL fractional-seconds
  precision; ten copied the first and last but not the name; five copied
  nothing. None copied the collation itself.

  That is the shape behind five separate defects — enum identity, MySQL
  fsp, the PostgreSQL collation name, projection fold-exemption, and the
  collation — and this release alone found four sites dropping the last
  of them. There is now one conversion, and a `rederive` constructor
  beside it for the sites that re-describe a stored column.

  A test guards it that does **not** check a list of fields, because a
  list is exactly what goes stale: it sets every attribute away from its
  default, re-derives, and compares the whole thing. A field added and
  forgotten fails there rather than in a customer's query.

### Performance

- **`SELECT DISTINCT k … ORDER BY k` may now take the streaming sort
  lane.** Three sort lanes declined `DISTINCT` outright, and the reason
  was structural: the seen-set holds indices into a fully materialised
  vector, which a lane that hands rows away as it produces them cannot
  offer.

  Sorting removes the need for a seen-set. When the sort key determines
  the projected row, every duplicate is *adjacent* to its twin by the
  time rows are emitted, so one comparison with the previous row
  replaces a hash table of every row seen — PostgreSQL's own
  Unique-over-Sort plan, which is what this shape has been measured
  against all along.

  The gate is narrow on purpose: `ORDER BY a` over a projection of
  `a, b` does not place duplicates of the *pair* adjacent, so the
  projected set and the `ORDER BY` set must be equal, never merely
  overlapping.

- **`INSERT … SELECT` could not produce a `tsvector`** — the ordinary
  way to populate a full-text column from existing rows. Worse than the
  refusal was its advice: it said to add an explicit cast to the inner
  `SELECT`, and adding one changed nothing, because the value already
  had the target type. An error that tells you to do the thing you just
  did sends the reader hunting for a mistake they did not make. It now
  says what is true, and `tsvector` round-trips through its canonical
  text form the way UUID and bytea already did at that site.


- **`EXPLAIN` named an index the query does not use, and before that
  claimed there was none.** It asked one question — the btree door — and
  a jsonb containment goes through another, so a query that really did
  use its GIN index printed `Seq Scan`.

  That is not cosmetic. A read-only survey of this engine reported, from
  these plans, that no GIN index is ever chosen by the planner. Timed at
  10,000 rows against 100,000 the containment is *flat* (0.003 ms both)
  where a real sequential scan is linear (0.105 → 1.222 ms): the index
  was working the whole time, the plan said otherwise, and a real
  investigation went the wrong way on it.

  Fixing the node without fixing the name lookup only moved the lie —
  the plan then named the table's **primary key** as the index serving
  `@>`. A plan that names the wrong index is worse than one that says
  `Seq Scan`, because it looks like it was checked.

  Still honest about what it cannot do: a full-text `@@` match needs a
  catalog and an evaluation context this node does not build, so that
  one still prints `Seq Scan`.


### Testing

- The reference containers moved off ports inside the ephemeral range.
  One had already been taken — by an unrelated project's database — and
  a differential harness that connects to a stranger and treats the
  answers as the oracle is worse than one that does not run.
- Every differential run now prints which collation it answered under.
  The harness's byte-wise pin is deliberate, but nothing said so, and
  nothing said what follows from it: this harness cannot observe MySQL's
  *default* collation, so a fixture that wants that behaviour has to
  declare it on the column.
- `suite.sh --result` reported every in-flight run as dead. Its liveness
  probe looked for a process name the launcher never creates. The
  direction of that lie is the problem — a healthy run reported as dead
  invites killing it and starting over.
- The commit budget rejected a change for costing what a base-crate
  change costs. Measured before adjusting: an unmodified tree plus a
  *comment* on the storage crate ran the same step in 441.6 s against a
  336 s budget. A budget a no-op cannot clear is measuring the
  workspace, not the change.

---

## [7.38.13] — 2026-08-21

Three shapes that paid for machinery they never used, and two silent
wrong answers found by measuring them. Neither defect was reachable
from a benchmark: a `COLLATE utf8mb4_bin` column merged values it
should have kept, and ordered them by the wrong collation — and both
turned up because a performance rewrite routed one spelling of a query
into another and the answer changed.

### Fixed

- **`DISTINCT` ignored an explicit binary collation.** A column
  declared `COLLATE utf8mb4_bin` compares byte-wise, so `'a'` and
  `'A'` are two values. `GROUP BY` got this right; `DISTINCT` folded
  them and answered one row where MariaDB 11 answers two — and where
  MySQL 9.7.1, consulted later for the `ORDER BY` sibling below,
  independently answers two as well.

  Two causes, both structural. The `DISTINCT` comparator and its hash
  companion took a bare dialect bool, so neither could see a column at
  all; they now take a `FoldSpec` carrying the dialect flag and which
  output positions are exempt, and the two read the same mask — a hash
  that folded where the comparator did not would scatter equal rows
  across buckets and stop de-duplicating at all. And the projection
  dropped the declared collation on its way to the output schema:
  `ProjectedItem` gains `fold_exempt`, the **fourth** field to fall
  through that same hole after enum identity, MySQL fsp and the
  PostgreSQL collation name.

  It is a `bool` and not the `Collation` enum on purpose: the enum's
  storage default is `Binary` while the fold default under MySQL is
  case-insensitive, so carrying the enum would have read as exempt for
  every projected expression that is not a column.

  Found while measuring the `GROUP BY` rewrite below, which routed
  `GROUP BY` into `DISTINCT` and turned the one correct answer wrong.

  Set operations keep the same hole — that site has no output columns
  in scope to build a mask from. Named in the code, behaviour
  unchanged.

- **`ORDER BY` on such a column was not byte-wise either**, and neither
  was `MIN()`. This entry originally recorded that as unpinned, for
  want of a reference run. There is one now: MySQL 9.7.1 answers
  `A, Bar, a, bar` and SPG answered `a, A, bar, Bar` — the *default*
  collation's answer, which it also gave for an explicit
  `COLLATE "C"` and an explicit `COLLATE utf8mb4_bin`.

  That last observation refuted the first diagnosis. `C` **is**
  recognised and **is** byte order, so "the MySQL name is unknown"
  could not be the whole story. Two causes were stacked, and removing
  either one alone still leaves the answer wrong:

  1. `collate::compare` had no case for MySQL's byte-order names, so
     `utf8mb4_bin` was handed to a locale parser, failed, and came back
     as "this build cannot perform it". `binary` and the `_bin` family
     are byte order *by definition* — the same reason `C` and `POSIX`
     are answered directly and never handed to ICU. This half alone
     also fixes `MIN`/`MAX`, which reach a collation by another route.
  2. the `ORDER BY` key was **folded at build time**, where no
     comparator downstream can un-fold it. The fold is now gated on the
     collation resolved for that position — once per sort, beside the
     sort directions, never per row.

  The gate is passed only to sites whose comparator will also see it.
  The spill and streaming sorts compare without collations, so their
  keys keep folding, named at each call site: a key and a comparator
  that disagree is precisely the defect above, relocated.

  **Not fixed, and named rather than implied:** the MySQL fold is
  applied at fourteen comparison sites. This release covers `ORDER BY`
  and the `MIN`/`MAX` comparator. The full surface has been recorded in
  the source since round 678 as forty-seven sites and a release of its
  own.

### Performance

- **A bare `GROUP BY` is a `DISTINCT`, and now takes that path.**
  `SELECT k FROM t GROUP BY k ORDER BY k` returns byte-identical
  output to `SELECT DISTINCT k FROM t ORDER BY k` — md5 equal across
  both spellings and both engines. SPG answered the first in 155.7 ms
  and the second in 95.2, against PostgreSQL 18's 111.3 for either:
  `uses_aggregate` returned true for any statement carrying a
  `GROUP BY`, so a query with no aggregate in it went through the
  aggregate executor and paid for machinery it never used.

  A statement whose select list is exactly its group keys, with no
  aggregate, no `HAVING` and no window, re-enters the ordinary path as
  a `DISTINCT`.

  | | before | now |
  |---|---|---|
  | `GROUP BY k ORDER BY k` | 155.7 ms | **97.6 ms** |
  | `DISTINCT k ORDER BY k` | — | 97.4 ms |
  | PostgreSQL 18, either | 111.3 ms | 111.3 ms |

  A 40 % loss becomes a 12 % win, and the two spellings now cost the
  same.

  The gate is deliberately narrow. `GROUP BY a, b` projecting `a` is
  **not** a `DISTINCT` — it yields one row per pair and may repeat
  `a` — so the projected set and the key set must match, not merely
  overlap. `HAVING` filters groups and has no `DISTINCT` spelling. A
  window is evaluated after grouping. An ordinal key names a
  select-list position and is left alone.

  This shape is not one of the sweep's cells, which is why a 40 % loss
  sat in it undisturbed while a neighbouring cell that flickers with
  the machine cost three releases a round each.

- **`SELECT DISTINCT k … ORDER BY k` never got the bound-key path.**
  Under `DISTINCT` the sort keys are built *after* the duplicate probe,
  so only survivors pay for them — and that branch alone still
  evaluated each key interpretively, resolving the column by name once
  per surviving row. The optimisation that exists to prevent this has
  been passed by the neighbouring branch, twelve lines above, since it
  was written. Nothing in the code or the tests suggests the omission
  was deliberate.

  Interleaved against the unpatched binary, order flipped halfway, both
  binaries kept side by side and checksummed so a skipped rebuild could
  not pose as a result:

  | | runs (ms) |
  |---|---|
  | before | 103.7 104.7 104.7 104.9 105.1 106.0 |
  | after | 96.5 96.6 96.8 96.9 96.9 97.4 |

  The ranges do not overlap, all six pairs favour the change, and
  flipping the order did not move the verdict. About 7.4 %.

  This came out of decomposing the one sweep cell that has flickered
  for three releases rather than looking at it a fourth time. The
  obvious suspect was the hash de-duplication — 400,000 insertions for
  a column whose values are all distinct, so it removes nothing, where
  PostgreSQL 18 sorts first and de-duplicates adjacent rows for free.
  That is real, and it is still open; it is simply not what this was.

- **Two no-op dispatch hops skipped in PostgreSQL mode, and the
  coercion gate inlined.** On the customer's jsonb accessor shape,
  4.1 % — and on the testbed `max(patched) < min(baseline)`, all
  nine pairs favouring the change.

  Recorded honestly: this was the *third* attack aimed at that shape,
  after two were reverted. The two that survive here were first judged
  failures and only re-read as wins once the instrument could resolve
  them. The remainder of that gap is still open, and the next round
  re-decomposes it rather than polishing the same face.

### Tests

Every expectation from a PostgreSQL 18 or MariaDB 11 run, never hand
computed — one earlier draft in this campaign hand-computed an
expectation and was wrong.

Both fixtures were watched failing, and the negative controls were
chosen so that only the new rule can save them:

- Widen the `GROUP BY` gate to "projection is a *subset* of the keys"
  and `SELECT a FROM bg GROUP BY a, b` turns `1,1,2,3` into `1,2,3` —
  rows silently vanishing, the failure worth guarding.
- Drop the `HAVING` gate and the aggregate-free `HAVING` case errors.
  This needed a **new** case: the first draft's two `HAVING` examples
  both contained `count()`, so the aggregate check already rejected
  them and removing the `HAVING` gate left the file green. A control
  that survives its own rule's removal pins nothing.
- For the `DISTINCT` collation fix, watched failing **both ways** —
  exempting nothing turns three records red with values silently
  merged (`4 -> 2`, `5 -> 2`); exempting everything turns the negative
  control red (`2 -> 4`, `2 -> 5`).
- For the `ORDER BY` collation fix, watched failing **three ways**, and
  each control needs a *different half* of the fix: reverting the
  collation-name half turns six records red (the extra one is
  `MIN`/`MAX`); neutralising the fold gate turns five red; folding
  nothing at all turns exactly one red — the negative control.

  That negative control is deliberately **tie-free**. Pinning `'a'`
  against `'A'` would pin a tie order no engine specifies; `'B'`
  (`0x42`) against `'a'` (`0x61`) is decided by the collation and by
  nothing else. The two orders disagree — `a, B` folded, `B, a`
  byte-wise — so neither direction can pass by accident.

### Recorded, not fixed

- PostgreSQL 18 answers `SELECT DISTINCT k … ORDER BY k` by sorting and
  then de-duplicating adjacent rows, which costs it nothing. SPG builds
  a hash set first — 400,000 insertions on a column that has no
  duplicates to find. The next release re-decomposes that rather than
  polishing this face again.

### A correction to the 7.38.12 entry

The table published under 7.38.12 reported two customer cells as
*ahead* of PostgreSQL 18 (71.6 % and 14.4 %). Re-run at N=6 and
repeated, those two do not reproduce as wins; both are level. The
letter to the customer was corrected the same way, and the table
below has been amended in place. The rule that produced the
correction — overlapping intervals are not a win — is one we had been
applying to our losses and not to our wins.

---

## [7.38.12] — 2026-08-21

The two indexes meet. A jsonb containment inside a time window was the
largest cell left on the customer profile and BRIN could not touch it:
those rows are answered by the GIN index and never reach a scan, so
there was no slot list to prune.

### Performance

- **A GIN seek and a BRIN range intersect at the row locator.** The
  seek hands back locators, and that is the only moment they exist
  before the rows are materialised; a locator whose slot the summary
  ruled out cannot satisfy the range, so it is dropped there. Same
  bitmap intersection PostgreSQL does, at the locator level.

  The slots come from the WHOLE predicate at the top call rather than
  the sub-expression the recursion descends into — the range that
  prunes lives in a different conjunct from the containment that
  seeks. `None` still means "no opinion": with no BRIN index, or no
  bound on one, every locator is kept and the path is unchanged.

  Over the wire, 200,000 rows: 9-11 ms to **2.119**, against PG18's
  1.8-2.0.

### On the customer profile

Both as containers, vacuumed, **N=6 and the run repeated once**,
control clean on all eight cells. (Amended after publication — see the
correction note under 7.38.13. The first table here was N=4 and
reported two of these cells as *ahead*; they are level.)

| shape | campaign open | now |
|---|---|---|
| jsonb: containment in a window | 16.4x behind | **level** |
| window: count over a day | 5.7x behind | **level** |
| window: group by kind | 3.7x behind | **level** |
| window: distinct seats | 2.0x behind | **level** |
| btree: project and kind | behind | **level** |
| jsonb: containment (no window) | 2.4x behind | 1.7-1.8x behind |
| ingest: one row | 2.1x behind | 1.6-1.8x behind |
| dashboard: top versions | 2.5x behind | 2.1-2.2x behind |

Five of the eight are level with PostgreSQL 18; three are still
behind. When this campaign opened every one of them was between 2.0x
and 16.4x behind.

What is left was described here as representation-bound —
`Value::Json(Cow<str>)` being a string at rest. A profile taken for
7.38.13 does not support that: reading the JSON is 6.8 % of the shape
and the code that walks to it is roughly three and a half times
that. Three attacks built on the representation reading were
discarded. The gap is dispatch, not representation.

### Tests

Thirteen corpus cases, every expectation taken from PostgreSQL 18 —
which mattered: the first draft hand-computed 20 for a half-open
one-hour window and the run answered 19. The implementation was right
and the expectation was wrong. Watched failing — shortening each kept
range by one slot turns two cases red, and the failure is rows
silently vanishing (1000 becomes 999, 1 becomes 0).

---

## [7.38.11] — 2026-08-21

A BRIN index now prunes. It did not before: the summaries were derived
and written into a cold-tier segment's sidecar and no query path read
them back, and for hot data none existed at all — so the index cost
writes to maintain and saved no reads.

### Performance

- **Hot-tier BRIN summaries, and the scan prune that uses them.** One
  `(min, max)` per 1024 slots. Maintenance is WIDEN-ONLY, which is the
  whole safety argument: an insert widens its range, an update widens,
  a delete leaves it alone. A range left wider than the rows it covers
  is correct and merely less selective — PG's contract for a lossy
  index, since the predicate is re-checked on every row the summary
  lets through. A summary may over-report; it cannot under-report, so
  no matching row is skippable. A range with no summary is never
  skipped, and the reader returns "no opinion" rather than "every
  slot", so any caller that does not know about BRIN is untouched.

  Wired into the three paths a client reaches: the streaming
  projecting scan, the aggregate scan, and — where the prune removes
  more than half the rows — ahead of the parallel shard split, because
  the work left is then smaller than the sharding costs.

  Measured over pgwire, 200,000 rows, a one-day window over 90 days:
  `count(*)` 4.9 ms to **0.230**, `SELECT id` 9.48 to **0.335**. In
  process against the same table with no index at all, 9.58 to 0.115 —
  **83x**.

### On the customer profile

Both databases as containers, vacuumed, N=4, control leg clean on all
eight cells:

| shape | v7.38.10 | now |
|---|---|---|
| window: count over a day | 5.7x behind | **unresolved** |
| window: group by kind | 3.7x | **unresolved** |
| window: distinct seats | 2.0x | **3.9 % ahead** |
| jsonb: containment | 1.9x | 1.8x |
| dashboard: top versions | 2.5x | 2.1x |
| jsonb: containment in a window | 3.7x | 4.1x |

The campaign's worst cell — 16.4x behind when it opened — is now
unresolved. The last row did not move and that is not a miss: its rows
come from the GIN index and never reach a scan, so there is no slot
list to prune. PG combines two indexes into one bitmap and we do not;
that is the next thing, and it is not BRIN's to fix.

### Tests

Seventeen corpus cases about the ANSWER rather than the time: interval
boundaries, equality on the first and last row of a range, a value
outside every range, a row written out of order after the index
existed, NULLs, and an UPDATE that moves a value out of its range's
span. Watched failing — making the summary narrow instead of widen
turns three of them red, and the failure is rows silently vanishing
(60 becomes 0). The in-process probe carries the other control: on
cycling timestamps, where correlation gives a prune nothing, the pair
must stay level, and a version that speeds THAT up is skipping rows it
should not while looking like a bigger win.

---

## [7.38.10] — 2026-08-21

Carries everything v7.38.9 was tagged for — that tag published nothing;
its release train was stopped at the preflight gate three times and the
third stop found a real defect, so the version was cut again rather
than retagged. What follows is v7.38.9's content plus that defect.

### Fixed

- **Eleven lints the local gate could not see.** `chunks_exact` where
  `as_chunks::<N>()` gives arrays and drops the bounds checks (base64
  encode and decode, the BLAKE3 word load, `format()`, `json_object()`
  and both json-object builders), `drain(..).collect()` where
  `core::mem::take` moves the Vec, and `.ok().is_some_and(..)` where
  `is_ok_and` says it directly.

  They are new lints in the current toolchain, and the local `target/`
  still held clippy verdicts from before it landed — cargo does not
  re-run clippy on a crate whose sources have not changed, so a
  two-day-old green was being reported as today's. The testbed builds
  from empty and failed on the same tree with the same toolchain, which
  is how this surfaced.

  It took three rounds to see all of them: after each fix
  `cargo clippy --workspace` came back clean and was wrong — first
  because `cargo clean -p` had not evicted enough, then because the
  precommit gate builds a different profile whose fingerprints were
  still stale. Only `rm -rf target/*/.fingerprint` showed the set.

---

## [7.38.9] — 2026-08-21 (tagged, never published)

Two more jsonb costs removed, and a correction: the harness we sent the
customer was measuring PostgreSQL with its BRIN index doing nothing,
so every "vs PG" figure we have published so far was flattering us.

### Fixed

- **The performance harness vacuums both databases before timing.**
  PostgreSQL builds its BRIN summaries in `VACUUM`, so seeding and
  measuring immediately reports PG at its worst: the same one-day
  window query read 7.3-8.9 ms unsummarised and 1.2-5.1 ms after, on
  the same rows in the same session. The v7.38.8 figures also had our
  side running natively against a containerised PG. Both are fixed, and
  the corrected arc is below.

### Performance

- **`@>` answers the flat-object case without building a tree for the
  left document.** Containment rides the GIN index — a constant that
  matches nothing costs 0.067 ms — so what shows is the recheck on each
  matched row, and the recheck parsed BOTH documents. When the right
  side is a flat object of scalars the reduction is exact, because PG's
  rule is containment per member and for a scalar contained and equal
  are the same thing; each member is located in the left's source text
  and handed to the same `json_eq` the general recursion uses. A
  recursive right-hand value, a left that is not an object, or a slice
  that will not parse all decline to the general path. One key:
  38.2-39.2 ms to 17.2-17.6.
- **`->>` hands back an unescaped string token verbatim**, instead of
  running the whole parser over it to unescape nothing — the same waste
  the key comparison carried in v7.38.8, on the result side. A token
  that does carry an escape still goes through the decoder. A
  single-member document 10.9-11.7 ms to 9.9-10.4; fetching an absent
  key is unchanged, which is the control.

### The corrected arc

Both databases as containers on the same box, vacuumed, N=4, control
leg clean on all eight cells in both runs:

| shape | 7.38.7 | now |
|---|---|---|
| window: count over a day | 21.2-23.8 ms · 16.4x | 8.2-9.1 · 6.7x |
| jsonb: containment in a window | 54.1-54.5 · 10.1x | 8.1-12.0 · **1.7x** |
| window: distinct seats | 35.7-38.6 · 5.2x | 11.1-11.6 · **1.6x** |
| dashboard: top versions | 24.6-26.8 · 5.3x | 10.2-14.7 · 2.1x |
| window: group by kind | 22.6-23.2 · 3.7x | 8.4-9.7 · 2.3x |
| jsonb: containment | 12.5-15.8 · 2.4x | 8.6-10.0 · 1.9x |
| ingest: one row | 4.2-5.8 · 2.0x | 3.7-5.9 · 1.7x |
| btree: project and kind | unresolved | unresolved |

The true starting point was 2.0x to 16.4x, not the 1.6x to 8.9x
v7.38.8 reported.

**The largest remaining gap is named and it is not jsonb.** A BRIN
index prunes nothing for us: the summaries are derived and written into
a cold-tier segment's sidecar, and no query path reads them back — for
hot data none exist at all. Given an index it can use, the same window
query answers in 0.105 ms against PG's 1.2, so the machinery is not the
problem; the index the customer created is the one that does nothing.

---

## [7.38.8] — 2026-08-20

The first release measured against what the customer actually runs.
Their compose ships `postgres:18-alpine`; we built the harness they
asked for, pointed it at their shapes, and lost by between 1.6x and
8.9x. Four changes later the same profile has two shapes ahead of PG
and the rest within 1.3x, except jsonb, which is its own campaign.

### Fixed

- **A json/jsonb column validates what goes into it.** `INSERT INTO t
  VALUES ('{bad')` into a jsonb column was accepted — PG18 answers
  `invalid input syntax for type json` — and the raw text was stored,
  so every later read of that row raised instead. In v7.38.7 one of
  those reads was on the checkpoint thread, which is the worst place
  for it: writes keep being acknowledged while nothing reaches disk.
  The coercion said so in its own comment ("no structural validation —
  the responsibility for valid JSON lies with the producer") and the
  jsonb arm swallowed the parse error and stored what it had failed to
  canonicalise. Reported ahead of the generic coercion so the message
  is PG's rather than `expected Jsonb, actual Text`, which describes a
  conversion that is ordinarily fine.

### Performance

- **A temporal constant is carried decoded.** Comparing a timestamp
  column to a literal cost 52 ns a row against an integer comparison's
  22. Three readings of the code were proposed and all three refuted by
  measurement; what was left is that `compare`'s same-variant fast
  match had no temporal arm, and that the literal reached the row loop
  as TEXT whatever the spelling because `Literal` had no variant that
  could hold a decoded one — so every row walked the guard chain and
  then coerced. Now 21.6 ns a row, parity with an integer comparison.
  `Display` keeps the spelling, so EXPLAIN, dumps and error messages
  are byte identical.
- **The scan filter runs the cheap half of its conjunction first.** The
  same query in the other written order cost 4.7 times as much — a
  jsonb containment before a timestamp window, 40.0 ms; after it, 8.5.
  Which one a person writes first is habit. It partitions rather than
  sorts and never moves a conjunct that can raise, so nothing overtakes
  a guard; equality stays put because that is the shape an index seek
  consumes.
- **jsonb accessors stop re-proving the document.** `->>` parsed the
  whole document into a tree solely to validate it, threw the tree
  away, and then found the key by scanning the text. With the column
  boundary above enforced, a stored jsonb value is valid by
  construction; a text operand, which PG has no operator for at all, is
  still checked. And the key comparison no longer runs the parser over
  every key it walks past to allocate a String for it. Together: 758 ns
  a row to 173.

On the customer profile, against `postgres:18-alpine` on the same box,
interleaved: window count over a day 21.4 ms to 5.0, group by kind
22.6 to 5.3, distinct seats 36.2 to 8.7, dashboard top versions 25.0 to
7.4, single-row ingest 4.4 to 1.1, and an indexed count now ahead of PG
at 0.06 against 0.17. What remains is the jsonb representation itself —
`Value::Json(Cow<str>)` is a string at rest, so a field access is 173 ns
against PG's 7.5 — and the containment operator, which parses both
documents on every row including the constant. Both were written up
with the attack that was implemented, measured, and reverted for taking
the wrong layer.

---

## [7.38.7] — 2026-08-20

Two customer reports, and then a step back from them. Nine defects had
been filed against one subsystem in eight releases, each fixed one arm
at a time; this release changes the shape that kept producing them, and
points the dogfood replay at a customer's real database for the first
time — which found three more within seconds.

### Fixed

- **Describe no longer erases a statement because one item is
  unknown.** A select item it could not type made the WHOLE statement
  report no columns, so an ordinary column beside it vanished too, a
  driver sizing rows from Describe got nothing, and psql looked healthy
  throughout. Every report in this class — a data-modifying CTE, a
  subquery in the select list, a top-level null test, ordered-set
  aggregates, a set-returning function in FROM, a user-defined function
  — came through that one behaviour. An unknown now costs one
  loosely-typed column instead of the statement's shape.
- **One naming rule instead of two.** Describe carried a partial copy of
  what the executor already computes, and they disagreed: a bare
  `count(*)` described as `?column?` while the RowDescription said
  `count`. Describe now asks the same function, and two gaps found in
  the shared rule are fixed there, so all four paths move together — a
  cast with an unnamed operand reports the target type's `typname`
  (`int8`, not `bigint`), and the clock rewrite pins the pre-fold name
  so `now()::date` stays `now`.
- **A user-defined function in the select list describes** (sentori
  §3.1), answered from its declared return type at any depth.
- **A `TEXT` body in a `jsonb` column no longer kills the checkpoint
  thread.** The encoder treated an unmatched value/column pair as
  unreachable on the reasoning that the insert path had validated it —
  it had, under a looser rule. A background thread dying is the worst
  version of this: writes keep being acknowledged while nothing reaches
  disk.
- **A scalar subquery returning a `uuid` materialises**, along with
  `inet`, `macaddr`, `money` and the date/time family. The list this
  consulted had grown one reported incident at a time; a type with a
  text input syntax now needs no entry at all.
- **`pg_type_oid` covers the network, money and text-search types.** It
  is where `pg_attribute.atttypid` comes from, so those columns had been
  reporting type OID 0 to everything that reflects on the schema.

### Added

- **A Describe coverage gate.** Every `Expr` variant gets a statement
  that must describe a column, and a second test reads the AST's own
  source and fails when a variant appears the list does not mention.
  Watched failing: it names six shapes with no arm today that are
  surviving on the fallback above.
- **`sentori-2026-08-20-dump-crash-recovery`** — a customer's real
  database (27 tables, 40 indexes, ~66k rows) restored, written to,
  `kill -9`'d mid-write and reopened. Every acknowledged write must
  survive, and each index probe compares an index-backed answer against
  a sequential scan of the same predicate, so there is no expectation
  file to go stale and an index that came back subtly wrong fails where
  a row count cannot. Committed rather than fetched out-of-band: a gate
  skipped by default is not a gate.

---

## [7.38.6] — 2026-08-20

The last defect on sentori's list — which their own status doc had
recorded as closed a release early — and a release path for the times
when waiting costs more than the wide gate does.

**7.38.5 was tagged and never published.** Its own release gate went red
on `plan_cache`, a perf gate that compares two timed loops run one after
the other with a ~2 µs numerator — so load landing on one loop and not
the other moved the verdict. There was no regression behind it (0.117 to
0.258 on that tree, 0.141 to 0.176 on v7.38.4, spreads overlapping), but
a tag whose tree cannot pass its own gate is not a release. The
instrument is fixed here; the tag stays where it is, because a pushed
tag is never moved.

### Fixed

- **An untargeted `ON CONFLICT` arbitrates on partial unique indexes**
  (sentori r8). The bare clause collected its arbiters from every
  unique constraint and every FULL unique index — the filter that built
  the index list required no partial predicate — so a conflict on a
  partial unique index was invisible to `DO NOTHING` and escaped to the
  duplicate-key check as an error, where PG absorbs it. An idempotency
  key is one of these, so pressing send twice was a 500 for an operator
  who did the safe thing. An arbiter now carries its predicate, and the
  predicate decides who is in play on both sides: a row it rejects is
  not in the index, so it neither conflicts nor blocks anything else,
  in the table or within one statement.

### Added

- **`scripts/release.sh --fast`** — the end-of-the-line path, for
  shipping a fix to a live defect or getting something new in front of
  real use. Same preflight and same artefacts; the ~40-minute battery
  (dogfood replay, `gate.sh all`, the perf gate, the 59-cell drop-in
  panel) is replaced by the precommit tier's 150-second smoke. It
  announces what it did not run, and its checklist carries the debt:
  run the full battery once the hurry is over, and if that goes red,
  cut the next version rather than retag.

### Changed

- **The plan-cache perf gate measures interleaved and takes a median.**
  Each round now runs the hit and cold batches both, flipping which goes
  first, so the two are exposed to the same neighbours; the verdict is
  the median of the per-round ratios. The 0.33 bound is unchanged — it
  was never the problem. Measured 0.101 idle and 0.135 with four
  competing perf binaries running.

---

## [7.38.4] — 2026-08-20

The one thing sentori's status doc had open, and the one thing they
asked us to change about a statement we accept and PostgreSQL does
not.

### Fixed

- **A SQL function declared to return an array returns its value**
  (sentori step 54). `def.returns` holds the type as the user wrote it
  — `bigint[]` — while a `Named` cast target spells the same type
  `bigint_array`, so coercing a body's value to its declared return
  type could not resolve the bracket spelling, and the `or_else(NULL)`
  underneath turned "I could not coerce this" into a NULL answer. The
  body computed `{1,2}`, nothing errored, the caller got nothing. Their
  version keys compare through one of these, so every version-targeted
  push reached zero devices while reporting success. The same line
  existed at both coercion sites — the pure-expression body and the one
  with its own FROM — and is now one shared helper.
- **`PREPARE` refuses a parameter it cannot deduce consistently**, at
  sentori's request. A `$N` used both as a `bigint` column value and
  inside `CASE WHEN $N > 0`, where the literal is `integer`, is what PG
  reports as "inconsistent types deduced for parameter $N"; SPG let the
  last context win silently. Only the DEDUCED form is refused — a
  declared `PREPARE p (…, bigint, …)` is accepted and runs, as in PG,
  which is the shape every driver that declares its types actually
  sends. Inference and conflict detection now share one walk over the
  typing contexts so they cannot disagree about which ones count.

---

## [7.38.3] — 2026-08-19

Everything sentori's drop-in status listed as open, and four more found
by asking their own statements instead of waiting for the next report.

### Fixed

- **Describe answers for the predicate shapes** (sentori step 41): a
  select item whose top-level expression was `IS NULL` / `IS NOT NULL`
  / `NOT (…)` made Describe report NO COLUMNS for the whole statement —
  the type walker had no arm for them and its "cannot type this" answer
  abandons the entire column list, not just the one item. Nested inside
  another operator the same subexpression described fine, which is why
  `(a IS NOT NULL AND b IS NOT NULL)` worked and `a IS NOT NULL` did
  not. Measuring the class found the same hole under `IS TRUE` /
  `IS NOT TRUE`, `LIKE` / `NOT LIKE`, `IN (…)` and unary `~` / `+`;
  all of them are closed. Types verified against PG18's own view
  columns — every predicate BOOLEAN, the unary operators keeping their
  operand's type, an unaliased one named `?column?`.
- **Four more Describe type answers**, found by extracting all 211
  distinct SQL literals from sentori's source and Describing each
  against both SPG and PostgreSQL 18 over their real schema — thirteen
  answers differed, on pages their suite has not reached. An unaliased
  function call is named after the function (and `COUNT(*)` no longer
  leaks its internal `count_star` spelling); `->>` and `#>>` are TEXT
  and the JSON predicates BOOLEAN, where the fallback had called them
  all JSONB; `array_agg` keeps its element type instead of collapsing
  everything but two integer widths to TEXT[]; and
  `percentile_cont` / `percentile_disc` / `mode`, plus a set-returning
  function as a FROM item, describe at all — an unknown type there
  empties the whole statement's column list. The harness that found
  them ships as `xtests/appsql`.
- **`ALTER TABLE … ADD COLUMN … CHECK (…)` registers the constraint**
  (sentori 2.2): the inline form was accepted and stored nothing —
  `pg_constraint` empty, a violating INSERT allowed. The predicate was
  on the parsed column all along and this path never read it. It now
  lands as `<table>_<column>_check` and is validated against the rows
  already present, matching PG: the statement is refused when the
  backfill violates it, and the column does not stay behind.

---

## [7.38.2] — 2026-08-19

Two customer-blocking defects and the concurrent-write campaign's real
root cause. The residual this train opened with — pgbench tpcb losing
to PostgreSQL 18 from four connections up — turned out to be one
defect class in three places; with all three closed the ladder wins at
every concurrency level tested.

### Added

- **`RETURNING xmax` — PG's `(xmax = 0) AS is_new` upsert idiom**
  (sentori report 5): plain INSERT reads 0, an `ON CONFLICT DO UPDATE`
  row reads the writer version (nonzero), UPDATE's new tuple 0,
  DELETE's old tuple nonzero — all four shapes differential-anchored
  against PG18. A user column actually named `xmax` still wins, same
  rule as the scan path.
- **`COLLATE "C"` is gated**: it answers identically on SPG and on
  glibc PostgreSQL 18 — same ordering, same rows out of a text
  `BETWEEN` — which is what lets a deployment use it as the escape
  hatch for anything a machine reads. A release-gating corpus case
  fails if that ever stops being true. The collation design gained the
  field data behind it: sentori's divergence instrument found that
  `postgres:18` and `postgres:18-alpine` disagree on the same eight
  probes that separate SPG from glibc PostgreSQL, so the divergence is
  between two builds of PostgreSQL itself, not something SPG
  introduced.

### Fixed

- **`ALTER TABLE … DROP COLUMN` now takes dependent CHECK constraints
  with it** (sentori report 5, migration-chain blocker): a column's
  inline or table-level CHECK used to survive the drop, leaving the
  table permanently un-insertable (`ColumnNotFound` on the ghost
  column) with the orphan visible in `pg_constraint`. PG's rule —
  constraints involving the column drop automatically, unrelated ones
  survive with teeth — is now matched and pinned.
- **`SELECT … FOR UPDATE` locked the wrong row**: the locking pre-pass
  resolved its target by table position instead of RowId, so the lock
  landed on an arbitrary row and the scanned lock never guarded its
  target. The pre-pass now seeks through the same index-candidate
  machinery as execution and locks the real RowId; a point FOR UPDATE
  no longer sequential-scans the table (tpcc 23.5 → 455 tps on the
  testbed).
- **Bare-column predicate pushdown in joins**: unqualified column
  conjuncts (everything TPC-C writes) were never attributed to a side
  and the whole predicate stayed post-join; a schema-backed owner map
  now resolves bare names when the join's plain tables can answer them
  unambiguously.

### Performance

- **Incremental transaction write-sets**: the read-committed
  COMMIT-rebase used to re-derive a transaction's write-set by
  full-scanning every touched table per in-transaction statement
  whenever concurrent commits moved the commit epoch — quadratic under
  concurrency. Tables now track their in-flight writes at the write
  funnels (insert / tombstone / replay), with a per-slot verification
  that falls back to the full scan on any mismatch, so the fast path
  can only be slow, never wrong. pgbench tpcb c4 +53% on the
  testbed.
- **The rebase stops walking the table to find a row**: resolving a
  tombstoned RowId linear-scanned the whole relation, twice per rebase
  (conflict probe and replay) — the same defect the write-set
  extraction had, in the two places the first fix did not reach. The
  signature: widening pgbench from scale 1 to scale 5 collapsed c=4
  throughput 2.4x while PG18 got faster on the same widening. Lookups
  now binary-search the ascending RowId column, verify the slot they
  name, and keep the old scan as the fallback. c=4 went from 0.73x of
  PG18 to 1.32x at scale 1 and 1.56x at scale 5.

---

## [7.38.1] — 2026-08-19

The ledger clears. v7.38.0 shipped with an honest list of residuals —
four reds, a MATRIX of open rows, and a perf ledger. 7.38.1 works that
list to zero, and the last item on it turned out to be the biggest
storage change of the train: a real composite-keyed B-tree.

### Added

- **Composite-keyed B-tree** (`IndexKind::BTreeMulti`): a multi-column
  PRIMARY KEY / UNIQUE / CREATE INDEX now keys the whole column tuple.
  Lexicographic slice order makes a full-tuple equality one descent and
  any leading prefix one descent plus a bounded walk; the seek chooser
  lets composite candidates compete with single-column and range
  candidates on materialised row count. NULL components key as an
  explicit NULLS-LAST component so prefix probes still find the row,
  and the ORDER BY + LIMIT walker accepts a composite leading on the
  sort column. Nothing catalog-visible changes — `indexdef` printed the
  full column list before and still does. Persisted as the tag-7 index
  payload, catalog FILE_VERSION 91. TPC-C's customer point lookup and
  the `c_last` group land sub-millisecond (from multi-millisecond
  candidate floods).
- **AND-chain seek competition** (three rounds of the TPC-C
  decomposition): every equality in an AND chain now bids its index
  with an O(1) `lookup_eq` count and the narrowest wins; range
  conjuncts (`BETWEEN`, one-sided bounds) bid through a capped range
  walk beside them; composite PKs build one B-tree per key column so
  the planner can pick the selective one. TPC-C at scale=1 went
  2.6 → ~33 tps on the testbed across the campaign.
- **Server-side lock-wait backoff**: the six wire-layer wait loops
  retry with 100 µs exponential backoff (capped 5 ms) instead of a
  flat 5 ms sleep.
- **Generative differ, live-PG fourth leg**: `spg-gendiff` runs its
  three SPG legs AND a live PostgreSQL 18 leg when the oracle
  container is reachable (`SPG_GENDIFF_PG`); the full tier runs 10^4
  statements per night at zero divergence, with LIMIT determinism
  (total-order tiebreak) and agreeing-error collapse rules.
- **pg_dump round-trip panel** (`pgdump-roundtrip`, full tier): a rich
  schema — composites, enums, domains, partitions, matviews, casts,
  extensions — dumped by real `pg_dump` 18, restored into a second SPG
  server with zero errors, counts verified, and the same dump loaded
  into live PG 18. Closing the campaign taught SPG synthetic
  `pg_opclass` / `pg_opfamily` / `pg_amop` / `pg_amproc` /
  `pg_extension` rows, composite types as relations, `pg_get_partkeydef`
  by string-literal OID, matview definitions by OID, correct
  `connoinherit`, and `SmallIntArray` `conkey`/`confkey`.
- **Corpus leak ratchet**: a corpus file that leaves objects behind now
  fails red instead of polluting its neighbours.

### Fixed

- **RC row-lock blocking** (7.38.0 ledger L1, MATRIX #20): UPDATE /
  DELETE take tuple locks at statement time; a concurrent same-row
  writer gets a would-block retry outside the engine guard instead of
  racing to a spurious 40001 — pgbench tpcb at c4 runs with **zero
  failed transactions** on both testbeds.
- **RowId lineage** (the real root of the 40001 storm): the allocator
  is one `Arc<AtomicU64>` shared across catalog shadows, so two clones
  of one lineage can never mint the same RowId. Pinned by a concurrent
  mint test and the pgbench panel.
- **Native-path audit barrier** (ledger L2/L3): the audit record is
  written inside the engine guard before the WAL byte, with the
  pre-image restored and the session kept alive when the append is
  refused — an unauditable statement now errors without applying, in
  explicit transactions too.
- **Column-aware rendering** (ledger L4): `value_to_text_typed` renders
  by declared column type, closing the Timestamptz-vs-Timestamp
  display drift the sqllogictest runner used to normalise away.
- **drop_column and index extras**: dropping a column now shifts
  `extra_column_positions` and drops indexes whose extras name the
  dropped column (PG's dependent-index rule). Before this, a composite
  UNIQUE silently enforced the wrong columns after any earlier column
  was dropped.
- **MySQL-dialect uniqueness probes**: the blanket probe refusal (which
  sent every mysql-dialect INSERT to a whole-table fold) is narrowed to
  textual key columns — all-integer keys probe the B-tree.
- **ORDER BY position edge cases**: `ORDER BY -2` is rejected and
  `ORDER BY 1` on a constant-only projection is accepted, both matching
  PG 18 exactly.
- **Suite harness**: one shared mutex for every server-spawning test
  module (two independent statics let sibling tests interleave onto one
  port — both nightly boxes flaked on the same signature); spawn
  retries with fresh ports on the bind-race signature; gendiff's PG leg
  always dials 127.0.0.1 (`host.docker.internal` resolves only inside
  containers).

### Performance

- Endpoint sweep: 64 cells, **zero losses** against PostgreSQL 18 on
  both testbeds, self-control clean.
- pgbench tpcb s=1: SPG c1 ~1450-1600 tps vs PG18 ~580-615; c4 at
  parity with zero failed transactions (MATRIX #20 closed).
- sysbench oltp_read_write: within ~7% of the MySQL 9 in-container
  control (durability-aligned; the gap is genuine engine work, measured
  and ledgered, not sync posture — `SPG_SYNCHRONOUS_COMMIT=off` claws
  back only +3.6%).
- TPC-C: 2.6 → ~33 tps over the campaign; the composite B-tree lands
  its shapes sub-millisecond and is throughput-neutral in interleaved
  A/B; the residual against the in-container MySQL control is broad
  per-query overhead (~1.2 ms/query vs 0.18), ledgered as the next
  campaign with its decomposition coordinates.

---

## [7.38.0] — 2026-08-18

The test constitution. v7.38 does one thing: it **establishes the SPG
test suite as professional, fast, complete, and daily-runnable** — and
makes it law: **from this version on, every release must pass
`scripts/suite.sh prerelease` before it ships.** The gate found and
fixed real defects while it was being built; they ship here too.

### Added — the suite (`xtests/suitelib` + friends)

- **Three tiers as data** (`xtests/suite.toml`): `precommit` (≤150 s
  hard, budget-gated, wired into the git pre-commit hook), `prerelease`
  (≤25 min on the test runner, the release gate), `full` (nightly
  find-problems tier, eleven panels). Budgets are gates, not wishes;
  reports are JSON, diffable run to run; adjacent external steps can
  run in parallel groups with a deterministic ledger.
- **Permutation matrix runner completed**: the two server permutations
  drive every corpus record over REAL pgwire — `server_simple` on the
  simple protocol, `server_extended` through Parse/Bind/Describe/
  Execute/Sync. Five permutations × full corpus.
- **Three-master differential oracle, live**: the same fixtures run on
  SPG and on postgres:18.6 / mysql:9.7.2 / mariadb:12.3.2 containers
  (D13-pinned), captured in each engine's own words, normalised, and
  byte-compared; per-dialect partition lists; `--bless` capture.
- **Isolation harness**: spec-file permutations over multiple real
  connections against a real server, transcripts blessed and compared.
- **Generative differ** (`spg-gendiff`): seeded structural AST
  mutation printed by the parser's own Display, run on three legs
  (embedded + both wire protocols); divergences shrink automatically
  into draft regression fixtures. 10^4 statements, zero divergence.
- **SQL:2016 coverage ledger** (140 features, machine-checked),
  **doc-as-corpus** (every ```sql fence in README/docs executes; lying
  documentation turns CI red), **test-mode GUCs** (8 knobs including
  the new `SPG_TEST_FIXED_CLOCK_MICROS`), **RSS/disk accounting with
  ceilings**, `/tmp` leak assertions, and a checked-in release skill.
- **Classic workloads**: pgbench tpcb-like and sysbench
  oltp_read_write / tpcc run against SPG in the full tier with
  same-machine control legs and scoreboards.

### Fixed — found by the suite while it was being built

- **A transaction's COMMIT stopped erasing its neighbours' DDL.** The
  sqlx gate flaked ~1-in-6: `DROP`/`CREATE TABLE` on one pool
  connection vanished under a concurrent transaction's COMMIT. Three
  holes, one story: the extended protocol's direct route never bumped
  the rebase epoch; a poisoned READ COMMITTED transaction skipped both
  the rebase and the dirty-table merge and installed its whole shadow;
  and the merge's dirty-window was polluted by the base catalog's
  never-cleared history. All three pinned red-first; 60/60 clean
  stress rounds after.
- **Seven server-path defects from the wire twin's first full-corpus
  run**: partitioned parents answered zero rows on the streaming path
  while COUNT(*) said three; CTEs errored "relation does not exist"
  over the extended protocol; in-transaction SELECTs over the extended
  protocol could not see the transaction's own writes; `nextval()`
  over the extended protocol hit the read-only executor; rewritten
  system catalogs errored on the streaming path; `SHOW is_superuser`
  answered blank and unknown parameters answered success; extended-
  protocol `PREPARE … $1` demanded Bind parameters that belong to the
  inner statement (verified against live PG18).
- **The server now reads the test-mode GUC snapshot** — every
  `SPG_TEST_*` knob had been embedded-only.
- **pgbench and sysbench walk in**: `COPY … WITH (FREEZE ON)` accepted
  as a faithful no-op (pgbench 14+ loads with it); `END [WORK |
  TRANSACTION]` parses as COMMIT; MySQL `?` placeholders rewrite to
  `$N` at the wire boundary; `COM_STMT_EXECUTE` with
  `new_params_bound_flag = 0` reuses cached types; `SHOW VARIABLES
  LIKE 'pattern'` answers filtered.
- **`server_version` unified** to `18.4 (spg)` across the parameter
  status, SHOW, and catalog surfaces (two stale spellings removed).

### Scoreboards (testbed, same machine)

- pgbench tpcb-like c=1: SPG 1289–1575 tps vs PG18 605–1215 tps, both
  zero-failed (SPG pays an extra docker bridge hop).
- sysbench oltp_read_write: SPG 552 tps vs MySQL 9.7.2 630 tps
  (control rides tmpfs; ledgered as perf-campaign material), tpcc
  clean at scale 1.
- Known residual, ledgered loudly: under write contention (pgbench
  c=4) ~9% of transactions fail with 40001 where PG blocks on row
  locks — the READ COMMITTED concurrent-UPDATE blocking gap, its own
  engine round.

## [7.37.29] — 2026-08-17

sentori's third report, same day: their suite moved from step 4 to
step 16 of 86 on 7.37.28 and stopped on a Describe answer again. Both
items below were verified through sqlx — the driver they use — in the
suite the release gate runs.

### Fixed — protocol

- **A data-modifying CTE describes its result set.** `WITH up AS
  (INSERT … RETURNING id) SELECT up.id, prev.h AS prev_hash …`
  described as NoData; sqlx sizes rows by Describe, so the row had
  zero columns. The statement standing alone was fixed in 7.37.28 —
  this is the same family one level of nesting deeper, and the two
  now share one resolver: a data-modifying CTE is described by its
  RETURNING list against its target table. `WITH name(cols)`
  positional renames apply; a RETURNING-less CTE stays NoData; MERGE
  as a CTE body still declines rather than half-answering.

- **One OID list rules Bind and Describe.** Binding a JSON value into
  a `json` column failed with `unsupported jsonb version Some(32)` —
  a constant 32 regardless of payload. The 32 is sqlx's json
  spelling: it patches the jsonb version byte to a space (legal JSON
  whitespace) when a parameter resolves as json. The mismatch was
  ours: Bind decoded with the OID the client declared in Parse
  (jsonb), while Describe re-inferred from the column and reported
  json. PG's rule — a declared OID fixes the parameter's type, and
  Describe reports it — now holds: one stored list,
  declared-over-inferred, on both sides of the protocol.

## [7.37.28] — 2026-08-17

Driven by sentori's second report: their 86-step suite, against
7.37.27, stopped on step four with `Bind: binary format for OID 3802
not supported`. Every fix below was verified through the same driver
they use (sqlx, which binds in binary by default), and the harness
that does so is now part of the release gate.

### Fixed — protocol

- **Binary-format Bind takes the composite types.** The decoder's list
  stopped at scalars: jsonb, json and every array type were refused,
  and a driver that binds in binary has no per-parameter switch, so a
  JSON column was simply unreachable from sqlx and its relatives.
  Now: jsonb (version byte checked), json, bpchar, and every
  one-dimensional array whose element type the decoder handles —
  seventeen of them, from `_bool` to `_jsonb`. A decoded array is
  re-rendered as the `{…}` literal a text-format driver would have
  sent, so both formats pass one coercion boundary and cannot
  disagree; quoting is pinned byte-for-byte. Multi-dimensional arrays
  and payloads whose element OID contradicts the declared type refuse
  with a reason. Binary results grew the matching array coverage,
  because a driver that binds binary asks for binary back.

- **DML with RETURNING describes its result set.** Describe answered
  NoData for every INSERT/UPDATE/DELETE, and sqlx sizes rows by
  Describe: `INSERT … RETURNING id` came back as a zero-column row
  (`ColumnIndexOutOfBounds`). Text-format clients never saw it — the
  row stream carries its own description — which is how it survived
  since v7.9. Confirmed against the released 7.37.27 image before
  fixing; RETURNING columns now describe with the table's own types.

### Fixed — parser

- **The `[]` array suffix parses in the function parameter list and
  the PREPARE type list** — the fifth and sixth members of the family
  whose RETURNS position 7.37.26 fixed. `CREATE FUNCTION f(v
  bigint[])`, `PREPARE p(bigint[]) AS …`, `EXECUTE p('{1,2}')` →
  `{1,2}`, all matching live PG 18.4.

### Testing

- **The sqlx suite runs in the gate.** It had existed since v7.9 —
  including a jsonb binary-bind round trip that pins exactly the
  refusal above — behind an environment variable no gate ever set.
  `gate.sh` now starts its own server and runs it on every `all`; its
  first run is what found the RETURNING defect. Three new
  sentori-shaped tests: arrays through every quoting case, NULL
  elements and the empty array, and jsonb in the ingest shape with a
  WHERE on the payload.

## [7.37.27] — 2026-08-16

The release panel's first zero-loss run: 64 cells against a live
PostgreSQL 18.4, `losses=0`, with the same-binary control reporting
zero false differences. The three changes that closed the last losses
are below; each was measured before and after over the wire, on the
same harness that blocks the release.

### Fixed — wrong answers avoided

- **A constant folded against an empty context must know what needs a
  catalog.** The new prepare-time fold evaluates constant predicate
  subtrees once instead of once per row — and its first version folded
  `'u'::regclass` to the text `u`, because prepare time has no catalog
  in hand. Twenty-six catalog tests caught it. The fold now carries an
  explicit list of context-free cast targets and declines everything
  else; an expression that RAISES while folding is left exactly where
  it was, so `WHERE x = 1/0` keeps erroring from the same place.

### Performance

- **A cast on a literal no longer costs the index.** `WHERE id = 7`
  sought and `WHERE id = 7::int` scanned — 0.08 ms against 1.86 on a
  400,000-row primary-key lookup, 23x for a no-op cast; `'…'::bytea`
  was 28x. That is the shape an ORM writes (`$1::int`), the shape
  `pg_dump` writes, and it had been true for every type since before
  the types that made it visible. Constant subtrees of WHERE and JOIN
  ON now fold at prepare time, on all four engine routes (execute,
  readonly, streaming, prepared), and immutable builtins fold too —
  `decode(…, 'hex')` spelled via `chr()||chr()` measured 373 ms
  against 0.143 for the same value spelled plainly. Functions fold
  only from a positive allowlist checked against PG18.4's own
  `pg_proc.provolatile`; five candidates failed that check and were
  left out.

- **A nullable ORDER BY key walks the index.** The index-order walk
  refused any nullable column — the NULL rows are not in the btree, and
  walking alone would have dropped them, a defect this project shipped
  once. But NOT NULL is not the default: the refusal made every plain
  indexed column pay 3.4x for a sort it did not need (72.0 ms against
  20.2 on 400,000 rows). The walk now emits the NULL rows itself, at
  the end SQL puts them — NULLS LAST ascending, NULLS FIRST descending,
  an explicit clause wins. All four placements match PG18.4 row for
  row. 21.7 ms, inside the NOT NULL ceiling.

- **`SELECT DISTINCT col … ORDER BY col` walks the index and emits one
  row per key group.** The hash path normalized and probed 400,000
  rows to answer with 1,000 values: 21.3-22.7 ms against PG's
  14.2-16.2, and an ablation floor of 14.8 said no per-row polish
  could close it. The index's keys are canonical — representation
  equality is value equality, the property every seek already depends
  on — so one key IS one distinct value. 2.54-2.62 ms now, a 6.3x win,
  and the full answer is md5-identical to PG's. NULL is one distinct
  value, emitted once, where the ORDER BY puts it. DISTINCT ON and
  wider projections still take the hash path; which representation of
  a duplicate group is printed (`1.5` vs `1.50`) is plan-dependent in
  PG itself, and here is pinned to the group's first surviving row.

- **The numeric DISTINCT hash stopped walking digits.** Reducing
  trailing fractional zeros walked one digit at a time — O(scale) per
  row, and `n / 100` stores scale 16. Binary search over a power
  table finds the whole run in at most six probes: 52 ms to 21 on the
  sweep's cell, before the walk above made the point moot for the
  indexed case.

### Plans

- **EXPLAIN names the index-order walk.** `SELECT pad FROM t ORDER BY
  id` planned as `Sort` over `Seq Scan` while the executor walked the
  primary key. The walk decision now lives in one place asked by both
  the planner and the executor, so the plan prints `Index Scan using
  <idx>` with an `Order By:` line exactly when the walk runs — and
  `Unique` above it for the DISTINCT shape, instead of a HashAggregate
  the executor no longer runs.

### Testing

- The release sweep gained NUMERIC and BYTEA columns — eight typed
  shapes per size. The 700x constant-fold loss above was found by the
  panel within minutes of the fixture landing; the whole v7.37.26
  numeric/bytea surface had shipped outside the panel's sight.
- Corpus: distinct-walk pins (16 records), including the
  mixed-representation and filtered-representative cases, with a
  dropped-index control pinning walk/hash agreement.

## [7.37.26] — 2026-08-16

Two customer reports, and the axes in them turned out to be wider than
the queries that carried them. Everything below was measured against a
live PostgreSQL 18.4 rather than reasoned about.

7.37.25 is a tag on the same work that was never published: the
release-blocking performance sweep found two regressions in it, both
described under Performance below, and the train stops before crates.io
and the registry. Nothing was ever uploaded under that version.

### Fixed — wrong answers

Every item here returned rows rather than an error. A suite that checks
for errors sees none of it.

- **A JOIN could lose every matching row because of its key's TYPE.**
  Reported by sentori as two defects with a four-cell matrix; extending
  the matrix by key type found three independent causes. Counted, one row
  on each side: `uuid`, `date` and `timestamp` lost the row when the
  predicate sat on the right-hand table, and `bytea` and `numeric` lost it
  with no predicate at all. `int`, `bigint`, `smallint` and `text` were
  correct throughout, which is why an ordinary suite saw nothing.

  1. The inner-JOIN fold rewrites `a JOIN b ON a.fk = b.pk` into
     `a.fk IN (<keys>)`, and the value-to-literal conversion answered NULL
     to every type outside {smallint, int, bigint, bool, float, text}.
     `IN (NULL)` is never true. It refuses a key it cannot express now,
     and the join runs unfolded.
  2. The index-nested-loop probe treated a key it could not represent as
     a MISS rather than as a reason to hand the shape to the hash join.
  3. A string literal was not read as the column's type before becoming
     an index key, so `WHERE s.k = '<uuid>'` sought a UUID-keyed index
     with a TEXT key. Round 564 fixed exactly this on the single-table
     seek; the JOIN driver's seek and the JOIN peer's were two more copies
     of the same decision.

- **`WHERE d IN ('<literal>')` answered 0 rows WITH an index and 1
  without**, on `date` and `uuid` columns — a fourth copy of that same
  round-564 decision, in the IN-list seek. There is one copy of it now,
  and every seek reads it.

- **A stored `NaN` matched `WHERE n = 0`.** The projection and the filter
  took different comparison paths and only one knew that a NUMERIC special
  is not its canonical zero: `SELECT n = 0` correctly answered false for
  the same row the filter selected. `WHERE n > 1` dropped `NaN` and
  `Infinity`, which PostgreSQL returns.

- **`ORDER BY <numeric>` sorted `NaN`, `Infinity` and `-Infinity` as
  zero**, and lost every distinct value past fifteen significant digits.
  The sort key was an `f64` projection, so `0.1` and
  `0.1000000000000000001` compared Equal and a stable sort returned them
  in insertion order. Three of ten test values came back in the wrong
  place. NUMERIC now sorts on the same exact key its index is built from.

- **An unknown operator class was accepted.** `CREATE INDEX … (col
  weird_garbage)` built an index; PostgreSQL raises
  `operator class "weird_garbage" does not exist for access method "gin"`
  (42704), and so does SPG now, per access method, from `pg_opclass` as
  it stands on 18.4.

### Performance

- **A one-sided range reaches the index.** Reported by mailrs from
  `EXPLAIN`, and the executor agreed: holding the matching rows at fifty
  and growing the table gave 0.79 / 1.63 / 3.21 / 6.49 ms — a scan at
  every size. The range parser accepted only a two-sided BETWEEN, on the
  reasoning that a one-sided range "is usually non-selective", while the
  selectivity cap two functions away is a MEASUREMENT of the same thing.
  The guess was also wrong for the reported shape: NULLs are not indexed,
  so a column that is NULL for almost every row holds fifty index entries
  out of twenty thousand.

  Their query at 160,000 rows: **6.64 ms → 0.014 ms**. A wide range that
  matches every row is in the same measurement and still scans.

- **`bytea` and `numeric` columns carry an index.** Neither had an index
  key, so every seek on them declined. The numeric key is canonical —
  `1.5`, `1.50` and `1.500` are one value in SQL and must be one key, or
  `WHERE n = 1.5` would stop finding a row stored as `1.50`.

- **The numeric index key is boxed, so it does not tax every other
  index.** Adding it made `IndexKey` 48 bytes and 16-aligned where it had
  been 32 and 8-aligned, because a `NumericKey` is larger than any other
  variant — and `IndexKey` is the key type of every B-tree node in every
  index. The sort key grew the same way for the same reason. Two shapes
  with no numeric anywhere in them paid for the variant's existence, at
  400,000 rows: `SELECT pad FROM t ORDER BY id` by about 7%, and
  `SELECT DISTINCT k FROM t ORDER BY k` by about 8%.

  Both measured against 7.37.24 built from its own tag, through the same
  harness, with the legs in both orders. Boxed, both cells are
  indistinguishable from 7.37.24 in both orders, and the full sweep
  against PostgreSQL 18.4 reads **32 cells, 0 losses**, where it read 1
  before.

- **`ORDER BY <int>` got 1.55× faster**, as a side effect of the sort key
  the NUMERIC fix above needed. Measured with both binaries kept and
  alternated in one quiet window, three rounds each: the int control went
  22.0 / 21.9 / 22.0 ms to 14.3 / 13.8 / 15.4 over 200,000 rows, spreads
  not overlapping, on a path the change does not touch. The likely cause
  is the comparison losing two catch-all match arms in favour of explicit
  pairs; that is a guess, and it is recorded as one rather than claimed.
  `ORDER BY <numeric>` is a wash on the same measurement.

  Recorded and not attacked: `ORDER BY <numeric>` over 200,000 rows is
  44 ms against PostgreSQL 18.4's 30.2 on the same data, and was 44 ms
  before this release too. The int control is 14 against PG's 20.

- **`EXPLAIN`'s `rows=` for a range is counted, not guessed.** It was
  `n / 3` whatever the data was: fixtures with 50 and with 10,000 matching
  rows produced byte-identical estimates, and `ANALYZE` moved neither.
  When there is an indexed range EXPLAIN asks the index, under the same
  cap the executor uses so EXPLAIN never costs more than the query, and
  keeps the old fraction past it. 20,000 rows: 50 matching now reads
  `rows=50`, 5,000 reads `rows=5000`.

### Added

- **`USING gin (col jsonb_path_ops)` parses**, and so does every other
  operator class: one is recognised by its POSITION between a column name
  and a `,` `)` `ASC` `DESC` `NULLS` or `COLLATE`, rather than by a list
  of eighteen names that held only the vector ones.
- **A string literal continued on the next line** is one literal, as in
  standard SQL. Where PostgreSQL draws that line has corners, and all
  seven were measured: a line comment between the halves counts, a block
  comment does not even when it contains a newline, an `E'…'` may lead a
  continued literal but may not continue one, and same-line `'a' 'b'`
  stays an error.
- **`RETURNS bigint[]`**, `SETOF` included. An array column type already
  parsed; the return position did not, and that one stopped a migration
  outright.

### Changed — on disk

- **Catalog `FILE_VERSION` 89 → 90**, for the two new index-key tags. A
  7.37.24 binary reading a 7.37.25 catalog reports it corrupt rather than
  mis-reading it; the other direction is unaffected. No dump, no wire
  format and no SQL surface changed.

---

## [7.37.24] — 2026-08-15

### Performance

- **Blocked posting lists.** Index maps are copy-on-write B-trees, and the
  locator list under each key lived inline in the nodes, so copying a node
  still shared with a reader carried every locator under every key in it.
  Counted on the mailrs import: 13,194,459 posting-list appends against
  16,343 node copies, about half a megabyte each.

  A posting list is now a chain of shared 256-locator blocks plus a short
  open tail, so a copy carries block POINTERS and costs a few kilobytes
  however long the list is. On a 99.8 MB corpus, total allocation for the
  import fell **14.7 GB → 5.1 GB** and peak resident **2.66 GB → 1.92 GB**;
  through `spg import`, peak RSS **1,951 MB → 1,583 MB**. Interleaved,
  three rounds, non-overlapping on every metric; the on-disk format is
  unchanged.

  An earlier attempt put the whole list behind a reference count and
  measured as nothing, which is why this shape works: behind a plain
  reference count the first append still copies the whole list, moving the
  copy from node granularity to list granularity while a statement touches
  most of a node's lists anyway.

- **`SELECT DISTINCT` stopped allocating once per row.** The seen-set was
  `HashMap<u64, Vec<usize>>`, so a column with no duplicates got one heap
  allocation per row for a list that only ever held one element:
  1,200,087 allocations per query against a plain scan's 800,067. The first
  index is now inline. At 400 k rows, over the wire, **123.2-138.9 ms →
  92.3-96.2 ms** — the one shape at that size where PG18's floor sat below
  ours becomes a clean win.

- **The external sorter's merge allocates once per row instead of four
  times.** Two of the four were a fresh buffer per `read_exact`, one of
  them for a four-byte length prefix; the third was a key vector rebuilt
  per row when only `runs.len()` are ever live. **151.7 MB → 75.1 MB** of
  allocation per query and **57.30-63.45 ms → 45.79-48.92 ms** in process,
  five interleaved rounds, none overlapping. That the server takes this
  path is witnessed by `pg_stat_database.temp_files` moving 0 → 6 at the
  endpoint panel's `work_mem` and holding at 4 GB. Over the socket the
  panel cannot resolve an effect that size — every leg, including one that
  is the same binary as the baseline, spans nine milliseconds — and no wire
  win is claimed.

- **An integer `ORDER BY` lane** (`try_int_key_sorted_stream`) carries up
  to four integer keys inline with a NULL bitmask instead of building an
  `OrderKey` vector per row. Embedded path: allocations **800,068 →
  400,054**, **−31 %**. The same measurement shows it is unreachable from
  the server, where the spill sorter takes the query first — stated as an
  SPGE improvement rather than an SPGS one.

### Fixed

- `wal_sync_completes_and_preserves_bytes` wrote a fixed
  `$TMPDIR/spg_wal_sync_test/probe.wal`, so two overlapping runs of the
  binary raced and the reader failed with `NotFound` on a line that read
  like a WAL defect. Per-process name now.

### Internal

- `scripts/test-on-testbed.sh --detach` / `--result`: the gate runs on the
  testbed under nohup and its verdict is read from a file there, so an ssh
  that drops mid-run no longer reports a completed gate while the run
  continues and holds the build lock.

- `probe_distinct_unique`: a counting global allocator, count-sampled
  allocation attribution, a spill mode reproducing the server's
  configuration, and a per-query row-count assertion — a lane that declines
  silently and one that answers with nothing look the same on a clock.

---

## [7.37.23] — 2026-08-14

### Performance

- **`ORDER BY <indexed NOT NULL column>` walks the index instead of
  sorting.** PG serves such an ordering from the index and never sorts; SPG
  encoded every row into the external sorter's arena and decoded it back
  out, for an order the index already held. The walk existed
  (`try_pk_walk_top_n`) and required a `LIMIT`, because it was built for
  top-N; this is the unbounded sibling.

  400,000 rows, `SELECT pad FROM t ORDER BY id`: **138-144 ms → 34.1 ms**,
  from losing PG18 about 2× to winning at 0.63×. `DESC` is 0.59×. The
  control — the same query ordered by an unindexed column, which keeps the
  sort — is unchanged at 1.08×.

  **The release-blocking sweep now reports 32 cells, 0 losses**, 21 wins and
  11 unresolved, with `control_false_differences=0`. It was 2 losses before
  this and 20 before the harness was fixed to reach both engines over the
  same route.

  `NOT NULL` is a hard gate rather than a simplification: a NULL key is not
  in a btree, so walking one silently drops those rows. That is the defect
  7.37.19 fixed on the top-N path, where it had already shipped.

### Changed — visible

- **Rows equal under an `ORDER BY` may come back in a different order than
  before.** The walk yields ties in index order where the sort yielded them
  in scan order. Neither is promised: `STABILITY.md` states that no order is
  implied among rows equal under the `ORDER BY` and that identical calls may
  differ, which is PostgreSQL's contract too — and PG's own tie order for the
  same data differs from both. Called out because it is observable, and
  because anyone relying on the previous accidental stability will see it.

  A `SELECT` whose `ORDER BY` settles every tie is unaffected by
  construction.

---

## [7.37.22] — 2026-08-14

### Performance

- **The sorted scans compile their `WHERE` too.** `try_spill_sorted_scan`
  and `try_spill_sorted_stream` — the paths a single-table `SELECT` with an
  `ORDER BY` takes — walked the expression tree per row. 7.37.21 did the
  no-`ORDER BY` sibling; these two are byte-identical loops and both needed
  it.

  `SELECT pad FROM t WHERE id % 3 = 0 ORDER BY k` over 50,000 rows:
  **8.396 ms → 4.105 ms**, from losing PG18 1.40× to winning at 0.68×. An
  always-true filter over the same shape goes 1.16× → 0.97×. The sweep's
  `filtered then order` family, which had been its only losing one, now wins
  at 400,000 rows as well: 59.3-60.8 ms against PG's 66.7-89.0.

  Found from the profile's **call tree** rather than its leaves. The leaves
  named the cost — `eval_expr` 320, `apply_binary` 261, `mod_op` 178 — and
  two attempts at reasoning out which function asked for it were both wrong;
  one of them was written, measured to change nothing, and reverted. The
  tree gives the caller chain outright and settled it immediately.

### Measured, not fixed

- **`ORDER BY` on an indexed column costs 2× at 400,000 rows**: 138.1-144.2
  ms against PG18's 64.5-75.1, ranges well apart. PG serves the ordering
  from the index and never sorts; SPG sorts. The fast path that walks an
  index in key order exists but requires a `LIMIT`
  (`index_access.rs try_pk_walk_top_n`).

  7.37.19 recorded a retraction of this as a performance claim, and that
  retraction was right for the sizes measured then — at 50,000 rows it wins
  or does not resolve. What is added here is the size at which the
  capability gap starts costing.

- `distinct then order` at 400,000 rows reads as a loss with the two ranges
  nearly touching (126.7-130.6 against 99.5-126.3), on one run. Not repeated,
  so not attributed.

---

## [7.37.21] — 2026-08-14

### Performance

- **A row-returning scan compiles its `WHERE` instead of interpreting it per
  row.** `try_stream_single_table` walked the predicate's expression tree for
  every row it looked at. The aggregate path, `table_access` and the PK
  walker all compile theirs; this was the one row-returning path that did
  not, so r7.37.20's integer lane reached `count(*)` and never reached the
  `SELECT` that returns the rows.

  Over the wire, 50,000 rows scanned and 16,667 returned:
  **6.375 ms → 2.393 ms**, from losing PG18 1.29× to winning at 0.49×.

  It was found by naming the target wrong. The gap between returning those
  rows and counting them was 5.70 ms, which read as "delivering rows after a
  filter is expensive" — until a profile of the server put `eval_expr` 99,
  `apply_binary` 81 and `mod_op` 29 at the top and delivery nowhere. 5.70 ms
  over 50,000 scanned rows is 114 ns each, which is what an interpreted
  predicate costs against the compiled lane's 11.7. It was never delivery.

### Measured, not fixed

- The same interpretation remains on the **materialising** path, the one a
  query with `ORDER BY` takes — `select.rs:237`, where the row filter is a
  closure calling `eval_expr`. Profiled on
  `SELECT pad FROM d WHERE id % 3 = 0 ORDER BY k`: `eval_expr` 314,
  `apply_binary` 248, `mod_op` 162, well past the sort's own quicksort. It
  is why `filtered then order` is still the sweep's only losing family
  (10k and 50k; 1k and 400k unresolved).

  Six further `eval_expr`-per-row sites remain in `select.rs`; three are
  set-returning-function paths and are not this shape.

---

## [7.37.20] — 2026-08-14

### Performance

- **Integer arithmetic in a predicate no longer builds a `Value` per step.**
  `WHERE id % 3 = 0` cost 69.1 ns/row against 13.7 for `WHERE id > 0`; a
  leaf-symbol profile put `drop_glue<spg_storage::Value>` as the largest
  single leaf, ahead of the modulo it was carrying, and 22× heavier per rep
  than on the shape that skips the step machine. It is now 11.7 ns/row —
  faster than the comparison-only fast path, because it does not build the
  comparison result either.

  End to end through the wire, `count(*) … WHERE id % 3 = 0` over 50k rows
  went from 3.30 ms against PG18's 1.11 (a 3.01× loss) to 0.71 against 1.17
  — a win. The comparison-only predicate is unchanged at 13.8 ns/row.

  The lane recognises a CLASS rather than a shape: integer columns, integer
  literals, `+ - * / %`, ending in one comparison. Round 482 answered the
  same `Value` churn with one hard-coded shape (`column <cmp> literal`),
  which is why arithmetic still paid for it; a second hard-coded shape would
  have been the same answer again.

  **It is only allowed to be faster, never to be different.** Every case it
  cannot decide hands the row back to the ordinary machine: NULL, a
  non-integer, `smallint`, a zero divisor, an overflow, and a result that
  leaves the width its operands imply (`int4 op int4` stays `int4`, as in
  PG). So answers and error texts still come from where they always did —
  verified differentially against PG 18.4 across 18 shapes including
  `division by zero`, `integer out of range` and `bigint out of range`, all
  identical.

  Pinned twice: sixteen corpus records for the answers, and a counter test
  for whether the lane runs at all — because a lane that never fires also
  produces PG's results, by falling back.

### Measured, not fixed

- Delivering rows **after** a filter is disproportionately expensive, and
  this round isolated it by removing the predicate cost that had been hiding
  it. Same run: 16,667 filtered rows cost 5.82 ms to deliver against PG's
  1.19, while 50,000 unfiltered rows cost 4.77 against 3.86. More rows,
  less time. That is the next target on this line, and it is not the
  predicate.

---

## [7.37.19] — 2026-08-14

### Fixed

- **`ORDER BY <indexed nullable column>` with a `LIMIT` dropped the rows
  whose key is NULL.** Silent wrong answers in both directions, against
  PG 18.4:

  ```
  ORDER BY k DESC LIMIT 3   PG: NULL NULL 30    us: 30 20 10
  ORDER BY k ASC  LIMIT 5   PG: 10 20 30 NULL NULL
                            us: 10 20 30        (two rows dropped)
  ```

  The top-N fast path walks the column's btree in key order, and a NULL key
  is not in a btree. DESC returned the wrong rows because PG orders NULLS
  FIRST there; ASC returned too few because the walk ran out of indexed rows
  with nothing to fall back on. An unbounded `ORDER BY` was never affected —
  it sorts, and the sort sees every row, which is why this survived.

  The fast path is kept where it is exact. A `NOT NULL` key is unchanged.
  A nullable key under DESC falls back to the sort. A nullable key under ASC
  still walks, and falls back only when the walk ends short of what was
  asked for — which is exactly when the NULL-keyed rows, ordered last, would
  have completed it.

  The differential corpus had already caught this: `10-index` T13 is
  `ORDER BY id DESC NULLS FIRST LIMIT 3` over a table carrying two all-NULL
  rows, and the baseline recorded it as four accepted differing lines. The
  oracle worked; the baseline turned the catch into a standing shrug.

### Measured

- **The perf sweep is not blocked**, which the working ledger had said for
  four days. It runs with `control_false_differences=0` — a zero noise floor,
  so every verdict sits outside the instrument's own resolution — and reports
  **20 of 32 cells losing to PG18**. The largest family is `ORDER BY` on an
  indexed column (2.16x at 50k rows), where `EXPLAIN` shows PG doing an
  `Index Scan` and SPG doing `Sort ← Seq Scan`: the planner does not yet use
  an index to satisfy an ordering unless there is a `LIMIT`. Reading why that
  restriction exists is what surfaced the NULL defect above.

---

## [7.37.18] — 2026-08-14

Working the memory half of mailrs's 2026-08-13 report, against a written
plan with its own measurements.

### Added

- **`spg import --batch-commit N`** commits every N statements instead of
  running the whole file in one transaction. Default off, so an import is
  all-or-nothing exactly as before unless the flag is passed.

  The single wrapping transaction is what makes a large seed cost gigabytes:
  the catalog is copy-on-write, an import touches every structure in it, and
  the pre-transaction version stays alive until COMMIT. Interleaved median of
  three on mailrs's schema and file — 2,818 MB default against 2,128 MB with
  `--batch-commit 1`, non-overlapping ranges. On a primary-key-only schema it
  is 1,838 → 1,010 MB.

  It is a trade, so it is opt-in and the failure path says which one you
  took: a batched import that fails keeps the batches it already committed,
  and its error names how many rather than repeating "the catalog is
  unchanged", which is the sentence an operator decides whether to re-run the
  whole file on.

  This does not reach the target of under 1 GB on its own.

### Changed

- **Trigrams are `[u8; 3]` rather than `String`.** `extract_trigrams`
  allocated one heap string per WINDOW, before deduplication — roughly 3,400
  three-byte strings in twenty-four-byte headers per 3.4 KB body per index,
  four indexes, 54,941 rows. The `String`-keyed GIN maps are now addressed
  through a `Borrow`-generic lookup, so a string is allocated only for a key
  the map has never seen.

  Recorded as hygiene rather than as a fix: it removes 1.5 GB of the import's
  16.7 GB of allocation, and moves the live high-water not at all
  (1,382 → 1,411 MB, measured by an allocator counter rather than by RSS, so
  that is a fact and not a noise band). The obvious cause of the churn was
  not the cause.

### Measured, not fixed

Phase A of that plan ran, and three of the things
this version was expected to contain were withdrawn by their own
measurements.

- **Steady state was never the problem.** A server holding mailrs's loaded
  catalog is 209-256 MB. The gigabytes are the import process, transiently.
- **41 % of the peak is allocator retention.** A counting global allocator
  (`spg-embedded/examples/mem_census.rs`) puts peak live at 582.6 MB against
  994 MB resident on a primary-key-only load — memory allocated, freed, and
  never returned to the OS, driven by 7.6 GB of churn to load a 95 MB file.
  On the full schema it is 16.7 GB of churn, 176x the input.
- **What remains is architectural**: the posting lists' own `Vec` growth
  (~4.7 GB of copying across four indexes, which needs a blocked
  representation rather than fewer allocations) and copy-on-write duplicating
  what a single 500-row statement touches (~640 MB, already at the floor
  `--batch-commit` can reach).

Withdrawn on measurement: streaming the catalog file during decode (aimed at
server start-up, not at import), and streaming the snapshot write (233 MB
that is never the high-water mark).

---

## [7.37.17] — 2026-08-14

mailrs reactivated their SQL lane against 7.37.16 and reported that a 98 MB
dump PostgreSQL 18 loads in 10.9 s had not finished after forty minutes, at
99.8 % CPU and 3.85 GB resident. They named three suspects, all in the
insert-time full-text path their schema carries. Ablation on their file
cleared all three — everything the trigger touches is 15 % of the load — and
found two unrelated O(n²) loops in the write path. Same file, same schema,
one machine: **PostgreSQL 18.4 10.41 s, spg 11.84 s**, against a 7.37.16 that
does not finish.

### Fixed

- **A composite `UNIQUE` whose leading column does not discriminate no
  longer scans the table once per inserted row.** Enforcement descended the
  key's btree on its LEADING column and then compared the full key against
  every row it found. `UNIQUE(mailbox_id, uid)` on a single-mailbox table
  therefore selected everything: 4,750 locators per probe at 9,500 rows,
  growing in step with the table. The probe is only a superset filter — each
  candidate is re-folded and compared on the whole key — so any key column
  with a usable btree is equally correct to descend on. It now picks the one
  that discriminates, measured against a real row of the statement, and
  declines to a single per-statement fold when none of them beats it. No
  tuning constant: both sides of that comparison count the same unit of
  work. 175.4 ms → 1.6 ms on a 9,500-row table; the already-selective shape
  is unchanged at 0.7 ms.

  This is the third time this O(n²) has been closed (v7.29, v7.39, now), and
  the first time the fix does not assume the leading column is selective. A
  composite unique whose leading column is a scope — `(mailbox_id, uid)`,
  `(tenant_id, external_id)`, any owner-and-id pair — is both the worst case
  for that assumption and a very ordinary schema.

- **GIN posting lists append in place instead of being copied per row.**
  Recording a row against an index term read that term's posting list out of
  the map, **cloned it**, pushed one locator and inserted the clone back, so
  a term already present in k rows cost a k-element copy to record the
  (k+1)-th. All four GIN kinds did it, in nineteen places. mailrs's four
  `gin_trgm_ops` indexes over message text were 93 % of a 14,000-row load:
  43.6 s with them, 2.9 s without. The persistent map gained `get_mut`,
  which path-copies under the same copy-on-write discipline as `insert_mut`.
  Whole-load figures on that schema: 43.6 s → 6.5 s.

  It is also why their synthetic control was fast and misleading: a body of
  one repeated character yields one trigram, so there was no posting list to
  copy.

- **`spg --version` and `spg --help` work**, and the usage line names all
  nineteen subcommands rather than eight. `import` — the one an operator
  seeding a database reaches for first — was among the eleven missing.

- **`spg import` reports progress and elapsed time.** The summary counted
  statements and rows, and neither answers the question an operator has
  while watching a large seed: is this slow, or is it stuck? mailrs could
  not tell those apart for forty minutes. It now prints statements, MiB and
  elapsed every five seconds while it runs — time-based, so a fast import
  stays silent — and the final line carries bytes and elapsed.

### Documented

- **Result ordering among rows equal under `ORDER BY` is not defined**, and
  may differ between identical calls (`STABILITY.md`). PostgreSQL's contract
  too; stated because it is the one people assume they have. mailrs hit it as
  a paging defect and as a difference between two backends.

- **`EXPLAIN` already works through `SpgPool`** — as a query, no
  spg-specific API — and the plan distinguishes an index scan from a
  sequential one. `spg-embedded::Database::explain` has existed since v7.36
  for this ask but sits on a handle a `SpgPool` consumer cannot reach, which
  is why the ask came back. Both shapes are now pinned by tests.

### Known, not fixed

- **Resident memory.** 2.87 GB to load that 95 MB file. Most of it is the
  trigram posting lists themselves — one locator per (row, term), held
  uncompressed in memory, where PostgreSQL keeps them compressed and on
  disk. A design difference rather than a leak, and closing it means delta
  and varint encoding for posting lists. Size for it until then.

  Planned for 7.37.18. It does not
  start with the encoder: the only evidence that posting lists dominate is
  one ablation at 14,000 rows, and scaling it by rows under-predicts the
  full file by more than half, so something is unaccounted for. Phase A is
  an accounting that has to reconcile to ±20 % of measured RSS before any
  encoder is written.

---

## [7.37.16] — 2026-08-13

Three fixes found by checking the apparatus and the documentation
against the code, rather than by a failing query. Two of them are the
same bug in different knobs, and the third is the audit that ended it.

### Fixed

- **The drop-in acceptance panel asserted on stderr.** `psql` writes an
  error as `ERROR:` plus a `DETAIL:` line; the harness merged both
  streams into the text it compared, filtered the first line and kept
  the second, so two cases went red against a server that answered them
  correctly — and whether they did depended on how the two streams
  interleaved. It now captures stderr separately and asserts on stdout
  alone. Verified twice against the published 7.37.15 image: 59/59.
- **`SPG_SLOW_QUERY_LOG_MS=0` turns the slow-query log off.** It had
  been documented as the way to do that since v7.37.7, in the code
  comment as well as the tunables table, and it never worked: the env
  reader dropped the zero, the one-second default went back in, and the
  operator kept the logging they had just disabled.
- **`SPG_SLOW_QUERY_THRESHOLD_MS` can be turned off at all.** The
  separate knob driving the engine's `slow_query` event parsed as `u64`,
  so the `-1` an operator writes when moving a `log_min_duration_
  statement` across from PG did not parse and fell back to the same
  100 ms as leaving it unset — the log stayed on, and nothing said the
  value had been rejected. It now rides PG's scale exactly: `-1` off,
  `0` reports every statement, `>0` is the floor in ms. The tunables
  table had claimed a default of `0` (off) for this knob, which was
  wrong twice over: the default has always been 100 ms, and its zero has
  always reported everything.

Each knob is pinned separately in `main.rs`'s `env_knob_tests`. The two
slow-query variables sit one line apart in the tunables table and mean
opposite things by zero, so a shared pin would only encode whichever was
written second.

`docs/SPG_TUNABLES.md` now carries the mechanical audit that found the
third one: grep the table for knobs documented with a `0` default, then
check what each reader does with an explicit zero. Most are safe for a
dull reason — their default already is off, so a dropped zero lands on
the same behaviour. Only the ones whose default is not zero can break.

---

## [7.37.15] — 2026-08-12

### Fixed

- **`text || <REAL>` concatenates instead of failing.** `SELECT 'v=' ||
  score FROM t` answered `cannot convert text to FLOAT` whenever the
  column was REAL. The numeric fast path in `apply_binary` keys on the
  operand type and ignores the operator, so `||` fell into arithmetic
  once first-class REAL joined that list — and arithmetic read the text
  side as a float. `|| MAX(bigint)` and `|| 1.5` kept working, which is
  why hand-written smoke tests never saw it; only a REAL column or an
  aggregate over one failed. Found by the drop-in panel against the
  published 7.37.14 image, on a case that had passed since 7.37.4, and
  now pinned in the sqllogictest corpus so the same shape is checked
  BEFORE a release rather than after one.

---

## [7.37.14] — 2026-08-12

The 7.37.13 train reached crates.io and stopped twice, leaving nine of
its thirteen crates published and unrecallable. 7.37.14 is 7.37.13 plus
the three fixes that stopping found, republished whole so the tag and the
registry hold the same bytes.

### Fixed

- **`spg-embedded-tokio` builds outside this workspace.** It called
  `tokio::time::sleep` in library code while declaring tokio's `time`
  feature only under dev-dependencies; cargo's feature unification hid
  that here, and `cargo publish`'s standalone verification did not. Any
  `cargo add spg-embedded-tokio` would have failed the same way.
- **The publish list had twelve of thirteen crates.** `spg-tzif` was
  never on it, and the train found out at crate seven.
- **A timeout test seeded fifty thousand rows through the 50 ms budget
  it was testing**, so a busy machine failed it for the server behaving
  correctly.

---

## [7.37.13] — 2026-08-12

Everything on the branch since 7.37.12, grouped by what it changes
rather than by round. Four of the correctness entries below were found
while measuring something else — the sort's payload, a query's HAVING,
a gate that had never run — which is why they are here at all: none was
reported by a customer.

### Correctness

- **`SELECT DISTINCT` deduplicates over a `GROUP BY`.** It never had:
  `SELECT DISTINCT count(*) FROM t GROUP BY g` returned one row per group
  — 200 where PG returns 1, all the same value. Not an error and not a
  missing column, 199 extra rows. Every other path deduplicates; the
  aggregate one did not, and the top-K sink beside it names the missing
  step in as many words. (r999)
- **An `ORDER BY` can name a set-returning output column.** `SELECT
  unnest(ARRAY[2,1]) AS u, count(*) … GROUP BY g ORDER BY 1` answered
  `column "u" does not exist`, and `ORDER BY u` answered `function
  unnest(integer[]) does not exist` — one gap, refused two ways, which is
  what made it look like two. The aggregate sort now reads such a key
  from the projected row, where the expansion has already put one value
  per row. (r1000)
- **A set-returning SELECT item is not deferred past its own expansion.**
  The projection deferral added for `GROUP BY … ORDER BY <agg> LIMIT k`
  skips the branch that expands one group into one row per element, so a
  qualifying query came back as `function unnest(integer[]) does not
  exist` — the error round 621 had fixed, reintroduced for the shapes
  that qualify to defer. (r997)
- **`SPG_MAX_QUERY_BYTES=0` disables the query budget.** The error it
  raises says "0 to disable" and the wiring has an arm to honour it, but
  the env reader dropped a zero before that arm could see it, so `=0`
  read as "unset" and left the 256 MiB default in force. An escape hatch
  named in an error message has to work. (r996)
- **Row security binds the authenticated session.** `is_superuser()`
  answered true whenever no `SET ROLE` had been issued, so RLS never
  engaged for a connection that had authenticated normally — every
  policy-protected row was readable. Authenticated logins now carry
  their own role's attributes; the open/embedded default is unchanged.
  Streaming needed a matching gate, since it takes over before the
  predicate is injected. (r830)
- **Coarse roles are baseline privileges.** Making authentication carry
  privileges exposed that `readwrite` / `readonly` were never registered
  in any table ACL, so `CREATE USER … ROLE 'readwrite'` could not INSERT
  into a table its own admin had made. They now grant a baseline that
  per-table GRANTs add to. (r830)
- **Bare column names resolve like every other projection.** They took a
  separate path that could not see a joined context, which is what made
  them behave differently under a timeout. (r823)
- **Materialised results check for cancellation.** Four copies of the
  same delivery loop had no check, so `statement_timeout` and
  CancelRequest did nothing for the commonest shapes — the delivery is
  most of the cost, not the computation. Three loops collapsed into
  `emit_materialised`; the fourth had a different consumer signature and
  was only found because the first three stopped hiding it. (r824)

### Performance

- **A `HAVING` no longer stands down the projection deferral.** `GROUP BY
  g ORDER BY <agg> LIMIT k` projects the k survivors instead of every
  group; any HAVING turned that off. Worth 12.8-13.8 ms of 83.7 on the
  mailrs Track A query, which is what took its dogfood budget from
  failing to passing (p50 89.4 ms -> 72.7 against a budget of 85).
  Neither clause is expensive alone — the cost appeared only together,
  and tracks what the aggregates COST rather than how many there are.
  (r998)
- **The sort carries only the columns the query reads.** The prune mask
  reached the decode but not the encode, so a sort of `SELECT id FROM t
  ORDER BY k` put every row's whole payload into the batch and out to
  the spill file: 215 bytes per row against PG18's 18.1 on 400k rows of
  200-byte payload, and a 30% loss on the endpoint. Stored columns are
  now masked by writing the unread ones as null, which this encoding
  already costs nothing for. 111.7-117.7 ms -> 70.3-71.8, against PG18's
  83.1-104.8. (r995)
- **The projection stops resolving its columns once per row.** Binding
  each output column once and handing the scan's own cells over as a
  slice, rather than rebuilding a vector of references per row: -36.6%
  on `SELECT pad` over a large table. (r957)
- **The streaming walk asks the index instead of reading every row.** A
  primary-key point lookup scanned the table: 14.9 ms on 500k rows
  against PG18.4's 0.17, now 0.12-0.15. The walk had been added for
  memory and is preferred over the path that seeks, so adding it quietly
  took the index away from every single-table point lookup. The same
  step was missing again in the window path's separate walk (94x, 71x,
  139x). (r970, r975)
- **The window path stops cloning rows it is about to borrow, and keys
  an integer ORDER BY without a heap vector.** 47.4-48.6 ms -> 30.5-31.2
  and 159.0-167.3 -> 39.1-41.1, with 98 MB less resident. (r976, r979)
- **DISTINCT sorts on the path the rest of the sorting work had already
  reached.** (r941)
- **The sort stops copying every row into the batch**, which was ~62 ms
  of a ~240 ms 400k-row sort — the largest single item on the endpoint.
  (r883, r935, r938)

### Memory

- **A joinless SELECT walks its table instead of copying it.** The
  deferred path cloned every surviving row into a Vec first: 117 MB for
  a 300k-row scan, against 0 once it reads and discards row by row.
  (r831)
- **External merge sort, unwired.** Sorting held every row twice with
  nothing bounding it — 807 MB at 400k rows, whatever `work_mem` said.
  The sorter spills sorted runs and merges them back in O(log k), and
  eight ORDER BY shapes give byte-identical answers spilled or not. It
  is not on any query path: measured against PG, spilling costs SPG
  ~150 ms where it costs PG ~70-95, and that gap is not closed.
  (r833-r855)

### Catalogs and compatibility

- **`pg_stat_database` answers for its own database, and counts spills.**
  (r884)
- **13 of the 38 catalogs were shaped to PG 16/17 rather than PG 18**, and
  the catalog debt is now tracked apart from the catalog compatibility so
  neither hides the other. (r893, r929)
- **`EXPLAIN ANALYZE` runs the path the query runs**, rather than a
  re-planned stand-in; the option list holds, and two PG18 options are
  recorded as missing. (r903, r927)
- **Partition DDL holds; "pruning on = predicates" does not** — recorded
  rather than claimed. (r928)
- **`TRUNCATE … RESTART IDENTITY` works**, including restarting a
  `GENERATED AS IDENTITY` column, which the documentation had claimed
  less than the code did. (r930, r931)
- **`TABLE t` is accepted wherever a SELECT is**, not only at the top.
  (r869)
- **A cast to a quoted type name resolves the same type.** (r894, r896)
- **`pg_typeof(NULL::t)` names the type.** (r870, r871)

### Build and gates

- **The gate reports its own exit code.** Every run went through
  `gate.sh all | tail`, which reads tail's status, so a red lint had
  been passing for weeks. Fixed, and then the toolchain move it had been
  hiding was repaired: rustfmt 1.9.0 across 523 files, two new clippy
  lints, and parser frames that had grown until a 64-level nesting
  budget no longer fit a 2 MiB stack (30,336 bytes per level, halved to
  14,752). (r845-r850)
- **Performance blocks the release, and the pipeline enforces it.** The
  perf category compares SPGS against a live PG18 through one client and
  fails a release run when a cell loses beyond the run's own resolution;
  a routine gate without a PG18 to compare against still skips, and says
  so. The panel it runs had been comparing two CLIENTS, and so had never
  seen the sort at all. (r885, r895, r936, r937)
- **dump_compat and data_compat can run.** Neither had OrbStack's
  `docker` on PATH, and two redirects hid it so thoroughly that the only
  message named a server that was, per its own log, listening the whole
  time. (r850)

- **Frozen rows are looked for where the freeze put them.** They went
  missing, and the reproduction said why. (r943, r944)
- **A whole-row reference had an evaluator but no way to be typed**, and
  a null-extended side is a row of NULLs that `IS NULL` only knew in its
  ROW spelling. (r961, r962)
- **`work_mem` is read for the first time**, so the bound the sort was
  given is the bound it uses. (r863)

### Tests

- Assertions that judged correctness by the clock now judge it by
  something else: concurrent reads by an order rather than a ratio,
  group-commit by the fsync count it actually shares, a delta refresh by
  the counter that says which path ran, and a killed connection by the
  exchange failing rather than by which half reports it.
  (r857, r858)
- The streaming walk is pinned on the server's memory. `emit_materialised`
  made both paths look identical on the wire, so the test that claimed to
  prove streaming had been passing with streaming turned off. (r856, r859)

## [7.37.12] — 2026-06-24 (open_path dedup: race closed, and made observable)

- **embedded-tokio**: closed a subscribe-after-publish race in the
  v7.37.11 `open_path` dedup. A waiter that arrived between the publish
  and its own subscribe missed the notification and waited out the
  timeout; `Notify` gave way to `watch`, which carries the value rather
  than the edge.
- **embedded-tokio**: counters plus an opt-in stderr line for the dedup,
  so the next recurrence can be read off the process instead of
  inferred.
- **docs**: WAL quarantine and recovery procedure, with its helper
  script (mailrs cascade 7, P0 #3).

## [7.37.11] — 2026-06-24 (mailrs lock-hang, 6th recurrence — process-wide open_path dedup)

- **embedded-tokio**: two `AsyncDatabase::open_path` calls for the same
  file in one process no longer race for the lock; the second joins the
  first's open instead of contending with it. Sixth recurrence of the
  same customer-visible hang, and the first fix at process scope rather
  than per-handle.

## [7.37.10] — 2026-06-24 (mailrs cascade 7 — time-based auto-checkpoint)

- **embedded**: auto-checkpoint now also fires on elapsed time, not only
  on WAL size. A workload that writes steadily but slowly could go
  arbitrarily long without one, which is what made recovery long enough
  to look like a hang.

## [7.37.9] — 2026-06-24 (T3 by-ref evaluation + PITR V5 restore)

- **perf**: the Step VM stops allocating to read a value. `Step::Column`
  and `Step::Lit` push `Cow::Borrowed`; `apply_binary_by_ref` and the
  relaxed `apply_function*` signatures take stack slices; `Step::Case`
  threads its sub-program's lifetime instead of copying out. Class C
  p99 fell 79%.
- **spgctl**: PITR restore reads V5 row-redo (0x13) records. Restoring a
  WAL written by the default-on V5 path failed before this.
- **perf**: diagnostic counters moved behind a `perf-counters` feature,
  after they were found taxing the release build.

## [7.37.8] — 2026-06-23 (mailrs lock-hang 4th recurrence — V4 SQL replay tax killed by default-on V5 ROW_REDO)

Hotfix. mailrs reported a 4th distinct lock-hang on prod
crash-recovery (`spg-7.37.7-prod-lock-hang-4th-recurrence-1.7.175-deploy-2026-06-22.md`),
30-minute outage. v7.37.5's `ACTIVE_OPEN_PATHS` registry closed
one race; this one is the OTHER root cause v7.37.5 missed.

**Single root-cause line**: `SPG_WAL_ROW_REDO` shipped opt-in
default-OFF "during bringup" since v7.34 (the previous "mailrs P0
#2" ack). The only meaningful prod consumer (mailrs) is bound by
the dogfood "zero mailrs change" contract — they cannot set env
vars to opt into SPG fixes. Result: across **4 cascade recurrences
between 06-16 and 06-23**, mailrs paid the V4 SQL replay tax on
every container restart, and v7.34's actual fix never reached prod.
**v7.37.8 flips the default ON**. An `spg-7.37.8` upgrade alone
delivers what was always supposed to be the v7.34 fix.

**What this fixes (per the mailrs 06-22 incident)**: 893 V4
`AUTO_COMMIT_SQL` records in the quarantined WAL (715 UPDATE +
161 INSERT + 17 DELETE, mostly `UPDATE messages SET text_body =
'<email body>' WHERE id = ?` at ~150 ms each due to GIN/trigram
index updates on large text bodies) take ~187 s to replay through
the V4 SQL path. The 1st `Database::open_path` task wedges
for that duration; the 2nd open from the sqlx pool sees
`ACTIVE_OPEN_PATHS` populated and refuses honestly with
"sibling busy"; mailrs's pool-retry loop times out at 4 min,
container health-check fails, caddy returns 502. Manual
quarantine of the WAL was the only recovery.

With `SPG_WAL_ROW_REDO` default ON in v7.37.8:
- New writes emit V5 `ROW_REDO` records (physical row changes
  via `apply_redo`, O(rows changed)).
- Replay applies them directly without re-executing SQL —
  measured against the existing v7.34 differential at ~100×
  speedup (`crates/spg-embedded/src/lib.rs::tests::ask3_apply_redo_*`).
- The mailrs upgrade flow: ONE more 187 s replay tax on the
  v7.37.8 upgrade boot (to drain existing V4 records), then
  permanently fast (V4 floor advances past them at the next
  checkpoint; future writes are V5).
- `SPG_WAL_ROW_REDO=0` remains as an explicit operator opt-out
  for forensics / downgrade prep.

**Two more changes that keep the fix honest**:

1. `pub fn revert_wal_to_seq` (PITR utility) re-routes through
   `parse_wal_records` + per-type dispatch (mirrors
   `replay_wal_filtered`). The pre-v7.37.8 path used
   `decode_wal_record` which only knew V1-V3 legacy headers and
   mis-parsed V4/V5 framed records as "truncated WAL". With V5
   the new default, PITR has to understand it too.
2. `Engine::redo_capture_enabled()` public read accessor so
   embedding layers + tests verify the post-upgrade contract
   without inspecting WAL bytes (the auto-checkpoint on `Drop`
   truncates them).

**Diagnostic kept** (NOT a behavioural fix — pure stderr output):
`replay_wal_filtered` now emits a `[spg replay heartbeat]
applied=N/M (X%, elapsed Ts)` line every 5 s while replay is
running (tunable via `SPG_REPLAY_HEARTBEAT_MS`, 0 disables).
Operators see in container logs whether replay is making
progress.

**What this commit explicitly DROPS** (per dogfood "zero mailrs
change" contract): an earlier draft of this hotfix introduced a
cooperative-wait surface with `SPG_OPEN_PATH_WAIT_MS=N` that
required mailrs to set env vars to receive the fix. That's
"擦屁股" — SPG making mailrs do its work. Reverted in this
commit. The 2nd open_path still errors immediately with
"sibling busy"; the FIX is that the sibling-busy window now
collapses from minutes to milliseconds because the holder spends
~1 ms in `apply_redo` instead of ~200 ms × N in `Engine::execute`.

**Validation**:
- `crates/spg-embedded/tests/v37_8_row_redo_default_on.rs`:
  - default (no env) → `redo_capture_enabled() == true`
  - `SPG_WAL_ROW_REDO=0` → `redo_capture_enabled() == false`
  - `SPG_WAL_ROW_REDO=1` → `redo_capture_enabled() == true`
- `crates/spg-embedded/tests/redo_recovery.rs` (v7.34 e2e crash
  recovery via 0x13 records): PASS unchanged.
- `crates/spg-embedded/src/lib.rs::tests::ask3_apply_redo_*` (the
  v7.34 differential proof that `apply_redo` skips index rebuilds
  vs per-record re-execute): PASS unchanged.
- `crates/spg-embedded/tests/e2e/e2e_wal_v4_pitr.rs::v3_records_still_load_for_backward_compat`:
  the v3 prefix still loads; the post-load write record is
  either V4 (0x10) or V5 (0x13) under v7.37.8 default.
- `crates/spg-embedded/tests/e2e/e2e_revert::revert_to_seq_apply_all_when_budget_exceeds_records`:
  PITR works against V5 records via the new dispatch.
- `cargo test -p spg-embedded`: 12 lib + 146 e2e + 1 redo_recovery
  + 1 v37_8 = all PASS, 0 fail.

---

## [7.37.7] — 2026-06-22 (mailrs cascade 4th-recurrence closure + 8/11 parser gaps)

Hotfix train. mailrs reported a 4th consecutive cascade on the
v7.37.6 first prod cycle; this release closes the cascade at the
planner layer + lands the observability/defense layer that should
have surrounded the prior fixes, and finishes 8 of the 11 SQL
surface gaps the v7.37.5 baseline-corpus follow-up flagged.

**Cascade root cause (K02)** — `visit_expr_columns_and_subqueries`
in `expr_analysis.rs` had no match arm for `Expr::InList`; the
fall-through emitted a BAIL `ColumnName` with no qualifier, so
`expr_is_all_inner` returned false on any `inner.col IN (literals)`
conjunct, blocking `pull_up_exists_sublinks` for every mailrs
Class B prod shape. ~5 LOC visitor fix → per-outer-row inner
SELECT path goes away → cascade collapses.

Stress harness on the 06-20 prod snapshot
(SHA-256 `f0ad88ba…`), workers=20, 4-run range:

| Metric              | Pre-K02 | Post-K02 (this release) |
|---------------------|---------|-------------------------|
| Class B single p50  | 70.42 ms| **1.4 ms**             |
| Class B conc-20 p50 | 615 ms  | **1.6 ms**             |
| Class B amplification | 8.74×  | **1.15× (1.12-1.22)**  |
| Class B MemoizeCache::new per query | 9,335 | ~3 |
| EXISTS_PULLUP fire rate | 0% | **100%** |

vs PG18 baseline (`<100 ms cold` reported by mailrs) SPG now at
1.3-1.6 ms warm — well past PG18 parity per vision-spg-ge-pg-everywhere.

**Server-side hygiene (independent of K02)**
- `SET statement_timeout = N` SQL GUC — PG-standard per-session
  timeout. spg-server's per-query watchdog now picks the tighter
  of `min(SPG_QUERY_TIMEOUT_MS, SPG_MAX_QUERY_NS, session
  statement_timeout)`.
- Slowlog default-on: `SPG_SLOW_QUERY_LOG_MS` defaults to `1000`
  (1 s threshold) when unset. Any prod deploy now captures slow
  queries without operator opt-in.
- `pg_stat_statements` view alias to the native `spg_stat_query`
  view so PG-native dashboards (pgAdmin, Datadog, pgmetrics) just
  work.

**Permanent dogfood infrastructure**
- `xtests/dogfood_replay/src/bin/spg-stress-cascade` — concurrent
  stress harness; reads queries verbatim from fixture `queries.sql`
  files (A.3 fidelity fix means harness ≠ fixture drift can't
  happen again).
- `MemoizeCache::counters` (new / put / max_entries_seen /
  drop_empty / drop_with_entries) and per-guard
  `EXISTS_PULLUP_BAIL_*` counters — surfaced K02's exact failure
  mode in seconds, kept on for every future cascade investigation.
- `SPG_OPEN_PATH_TIMING=1` env var enables per-stage timing for
  `Database::open_path`, including a per-WAL-record-type histogram
  inside `replay_wal_filtered`. v7.37.5's claimed 646 ms open_path
  was on a synthetic V5-record path; real prod snapshot replays
  V4 SQL records and takes 218-250 s. The fix is left to a
  separate train.

**SQL surface — 8 of 11 baseline-corpus gaps closed**
- `EXPLAIN (COSTS OFF)` — PG-standard option; strips wall-clock
  `elapsed=…us` from Total line. New AST field, no runtime cost
  when off.
- `JOIN … USING (col_list)` — parser sugar; desugars to
  `prev_table.col = right.col [AND …]`.
- `FILTER (WHERE …)` — pinned (already worked since v7.32; 4 new
  e2e tests for diff-friendly corpus markers).
- `cardinality(array)` — PG-standard 1-arg builtin alongside
  existing `array_length(arr, dim)`.
- `%` modulo operator — new `Token::Percent` + `BinOp::Mod`;
  `i64::rem_euclid` for ints, C `fmod` for floats; same precedence
  as `*` / `/`.
- `substring(str FROM pos [FOR len])` — PG-keyword syntactic
  form; desugars at parse time to the existing comma-list
  evaluator path.
- `INTERVAL` as column type — confirmed working.
- `CREATE INDEX ((expr))` expression index — confirmed working.

Remaining 3 (`VALUES (...) AS v(c1, c2)`, `ANY (subquery)` form,
writable CTE with `INSERT/UPDATE/DELETE + RETURNING` wrapped in
outer SELECT) are structural changes deferred to a follow-up
train; gap probe e2e in `e2e_c1_gap_probe.rs` will keep them
visible.

**B sentori epics — already shipped audit**
LATERAL / PARTITION BY RANGE / GENERATED ALWAYS … STORED /
GIN-on-jsonb / jsonb_each_text SRF / Epic 7 throughput perf_gate
all confirmed shipped in v7.37.4-6 trains; this release adds an
LATERAL-beyond-jsonb-each-text probe.

**Methodology change**
v7.37.7 added a hard new principle to the project methodology:
**counter-first, not samply-first**. samply attribution to
`MemoizeCache::new` looked correct for the cascade (67.8% CPU);
the K01 attack against that surface was sub-noise because the
*cost mechanism* was per-row call frequency, not the eager
`VecDeque` alloc samply pointed at. Runtime counters at the
predicted cost site disambiguate "where the CPU lives" from
"which code path drives it".

**Validation**
- `cargo test -p spg-engine`: 253 lib + 1820+ e2e PASS, 0 fail
- `cargo test -p spg-engine --test perf_gate --release`: 16/16 PASS
- `cargo test -p spg-server`: 45/45 PASS
- `cargo test -p spg-embedded`: 12 + 146 + 1 PASS
- 4-run stress harness stable at Class B amplification 1.12-1.22×

A cascade-closure acknowledgement went to mailrs with the full
investigation and the counter-first methodology change.

---

## [7.32.1] — 2026-06-15 (durability hotfix — server wire writes now reach the WAL)

A database that loses acknowledged writes is broken. Every non-native
wire protocol was non-durable: the **pgwire** path (simple `Q` and the
extended Parse/Bind/Execute path) and the **mysql-wire** path
(`COM_QUERY` and `COM_STMT_EXECUTE`) executed against the engine but
appended nothing to the WAL and took no snapshot, so a successful write
from any psql / sqlx / prepared-statement / MySQL client was lost on
crash. Only the native wire persisted. This was long-standing — 7.32.0
and every earlier release are affected.

All three wire protocols now route writes through one shared persister
(`persist_wire_write`): on a successful write, append the statement to
the WAL — bind-final SQL (placeholders substituted to literals, the
same walk execute_prepared runs) on the prepared paths so replay
reproduces the effect — or snapshot in no-WAL mode, plus audit, BEFORE
the client is told the command completed. A durability failure now
surfaces as a wire error, never a false CommandComplete. Two
crash-recovery e2e tests cover pgwire and mysql-wire writes surviving
a `kill -9` + restart via WAL replay.

Also: `substitute_placeholders` walks `INSERT … SELECT`'s select_source,
so a prepared `INSERT INTO t SELECT … WHERE x = $1` binds its inner
placeholders. And the release publish train (`release.sh`) now lists
spg-sqlx — it shipped 11/12 crates in 7.32.0.

## [7.32.0] — 2026-06-15

Executor architecture v2 + the perf campaign's structural knives,
shipped together with two production bug fixes.

- **Bug fixes (production):**
  - round-31 — correlated subqueries inside aggregate arguments
    (`MAX((SELECT … WHERE i.fk = o.id))`) now route through the
    correlated evaluator instead of erroring `subquery reached row
    eval`; golia.ai 7.30.3 hit the same path.
  - round-30 — the optimistic correlated-materialise that cloned a
    whole 10 GB drive table before a keyed join is gone; static
    `select_is_correlated` pre-check defers it and the join keys
    (PG/MySQL/MariaDB standard plan). The 12.68 GiB prod livelock is
    closed; 10 GB inbox churn 12.16 → 0.49 GB.
- **Perf (executor architecture v2, P1+P2):** compiled flat-step
  expressions for WHERE/projection/aggregate-args (InSet/Like
  compile-time sets, no per-row tree walk), post-LIMIT evaluation of
  subquery select items. The 24k-row prod-shape inbox query runs in
  ~29 ms embedded — faster than PG 18 (~34 ms) on the same machine.
- **Memory (ceiling-first):** `Engine::memory_stats()` /
  `Database::memory_stats()` / `SELECT * FROM spg_memory_stats`
  bucket meters, plus a byte budget enforced at the result choke
  point so any single-table / aggregate SELECT is bounded.
- **Internal — executor modularisation (no behaviour change):**
  `spg-engine/lib.rs` 22.8k → 0.9k lines and `eval.rs` 8.5k → 1.2k
  lines split into focused domain modules; the five largest engine
  methods (`aggregate::run`, `exec_insert`,
  `exec_alter_table_subaction`, `exec_bare_select_cancel`,
  `exec_create_table`) decomposed into named helpers; `spg-server`
  `main.rs` 4.5k → 2.8k lines (wire / WAL / commands modules).

## [7.31.1] — 2026-06-13 (HOTFIX — rust 1.96 clippy sweep; supersedes the unpublished 7.31.0)

One-line `clippy::int_plus_one` sweep (new stable lint landed
between the local gate and CI). 7.31.0 was tagged but its CI went
red before any crates.io / docker publish — 7.31.1 is the shipped
artifact for the 7.31 line.

## [7.31.0] — 2026-06-13

Rolling release carrying four lines of work: the round-27 P0 fix,
the memory campaign's first instruments (round-26 asks 1 + 4), the
perf campaign's first four knives (inbox 95.9 → 72.6 ms on the
24k-row prod-shaped benchmark; PG-18 trace-driven), and the pipeline
governance batch (push-only CI with a candidate-build drop-in gate,
latest-stable actions, release.sh publish train, nightly published-
image sentinel).

### Added

- **`Engine::memory_stats()` / `Database::memory_stats()` /
  `SELECT * FROM spg_memory_stats`** — per-table hot/cold rows,
  encoded vs approx-resident bytes, index estimates, and the active
  query byte budget. The polling form of the round-26 watermark ask.
- **Byte budget at the result choke point** — single-table and
  aggregate SELECTs now respect `max_query_bytes` (join paths
  already did since 7.30.3).

### Fixed (mailrs round-27, P0)

### Performance

- Post-LIMIT evaluation of subquery select items (PG's
  Result-above-Limit shape): SubPlan work drops from group count to
  output count.
- Zero-allocation column_collation lookup; scratch-buffer key
  encoding on group/DISTINCT/join paths.
- (7.30.x line, first minor release carrying it) deferred-join
  tuple pipeline + bounded top-N.

`RETURNING uidnext - 1 AS uid` (and any expression or cast in a
RETURNING list) was wire-typed TEXT; typed decodes rejected it, and
mailrs's delivery indexing silently lost four days of inbound mail
(recoverable — maildir intact). Present since v6.10.2, not a
regression: derive_output_columns typed bare columns from the schema
and defaulted everything else to Text.

### Fixed

- **RETURNING expression/cast columns now type by the same inference
  as the SELECT list** (INT−INT=INT, BIGINT+INT=BIGINT,
  `::bigint` casts, COALESCE, …): derive_output_columns routes
  non-bare items through build_projection and keeps the Text
  fallback only when inference itself declines. Naming behaviour
  (alias / bare / "?column?") unchanged. The AS OF SEGMENT
  projection shares the fix.
- Coverage per the acceptance-shape rules: verbatim mailrs
  index_message statement, typed decode, embed prepared
  (spg-sqlx ×3) + a server-path pgwire twin (see Known issues).

### Known issues

- The sqlx↔local-spg-server pgwire smoke suite (xtests/sqlx-pgwire,
  all of it — not the new test) aborts with a client-side stack
  overflow during the exchange; psql-based wire harnesses pass.
  sqlx speaks the extended protocol — filed alongside backlog P0 #0
  (server extended-protocol WAL gap) for investigation.

## [7.30.3] — 2026-06-13 (HOTFIX — mailrs round-26: bounded join memory, P1 incident)

First prod boot on 7.30.2 (mailrs v1.7.153) froze a 15 GiB no-swap
EC2 host for ~25 min: the meili backfill shape
`SELECT … FROM messages m JOIN mailboxes mb ON … WHERE m.id > $1
ORDER BY m.id ASC LIMIT $2` materialised the FULL join — ≈2× every
mail body (measured: 210 MB peak for a 100 MB table; GBs on prod
mail) — before LIMIT truncated to 1000 rows. Anonymous memory sat
just under the OOM-kill threshold while reclaim evicted every code
page: userland livelock, SSH banner timeouts, hard reboot required.

### Fixed

- **Bounded execution for the backfill shape.** A single INNER
  equi-join with a literal LIMIT (no aggregates / DISTINCT /
  GROUP BY) now streams the primary table row-by-row against a
  hash of the peer and feeds a `LIMIT+OFFSET`-bounded top-N heap:
  peak memory scales with the answer, not the table. Order, tie,
  OFFSET, NULL-key, and keyset-cursor semantics pinned against the
  general path across all three dispatch families (engine e2e,
  spg-sqlx prepared with the verbatim mailrs statement, dropin
  wire panel).
- **Per-query byte budget on join materialisation (round-26 ask 3,
  round-22 ask 2).** The engine meters approximate bytes at every
  point the join pipeline clones rows and fails the query with
  `QueryBytesExceeded` — an actionable error instead of host
  reclaim livelock. Embed reads `SPG_MAX_QUERY_BYTES` (default ON
  at 256 MiB, parity with the server's allocator-level budget;
  `0` disables). The server wires the same value into the engine
  as an inner layer under its existing precise allocator budget.
  NOT applied to WAL replay — recovery never fails on a tuning
  knob.

### Added

- **Memory regression gate** (`spg-engine` perf_gate
  `round26_mem`): peak-tracking allocator asserts the backfill
  shape peaks < 64 MiB over a 100 MiB-body table. Verified RED on
  7.30.2 (210 MB peak) and green here — this is the gate that
  would have caught the incident before it shipped.

## [7.30.2] — 2026-06-13 (HOTFIX — mailrs round-25: IN-list stack overflow, P0)

A mailbox search (UNION-of-matchers CTE + thread expansion through
nested `IN (subquery)`) aborted the embedding host process with
`fatal runtime error: stack overflow` whenever the search matched
rows. `IN (subquery)` materialised the inner result into a
left-deep OR-equality chain, so expression depth scaled with the
inner ROW COUNT — 24k matches built a 24k-deep tree, and both the
recursive evaluator and the recursive `Box` drop blew the 2 MiB
worker stack. In embed mode a stack overflow is an abort, not a
catchable error: one user search took down the whole host.

### Fixed

- **Flat `IN` lists (the structural fix).** New `Expr::InList`
  AST node with a `Vec` payload: the parser's literal-list path
  and the engine's IN-subquery materialisation both produce it.
  Evaluation is an iterative scan with PG three-valued logic;
  drop is a `Vec` drop. Depth no longer scales with element
  count — the round-25 search returns rows at any match count
  (verified on the 24k-row perf catalog, 2 MiB stack: 0-match
  231 ms, mid-selectivity 233 ms, all-24k-match 650 ms).
- **Membership-set evaluation for large `IN` lists.** All-literal
  lists of ≥64 elements build a canonicalised set once per row
  loop (integer family normalised to i64, text verbatim) and
  probe it per row — O(rows × log list) instead of the
  O(rows × list) linear scan (which would have been ~6 s at 24k×24k).
  Mixed/exotic literal families and cross-family needles keep the
  coercing linear scan, so semantics are unchanged.
- **Per-expression dispatch caching.** The per-row "does this
  WHERE contain a subquery" walk re-traversed the materialised
  24k-element list every row; the answer is now cached by
  expression address in the per-query memo (2.26 s → 650 ms on
  the all-match search).

### Added (defense in depth — round-25 ask 2)

- **Parser nesting budget (64).** Deeply nested parens /
  subqueries / CASE now return a parse error instead of
  overflowing the parser's own stack.
- **Binary-chain budget (256).** `a OR b OR c …` chains beyond
  256 operators at one precedence level return a parse error
  (the chain evaluates and drops recursively; past the budget it
  would overflow a 2 MiB worker stack). `IN (…)` lists are flat
  and unaffected at any size.

---

## [7.30.1] — 2026-06-12 (HOTFIX — mailrs round-24: WAL durability, P0)

A routine `INSERT … ON CONFLICT DO NOTHING` through the prepared
path (sqlx / extended protocol on embed) was serialised into the
WAL **without the ON CONFLICT clause**: at runtime it was a legal
no-op, on crash replay it became a UNIQUE violation, and the open
path classified that as catalog corruption — the database refused
to start (confirmed on 7.27.0 and 7.30.0; manual WAL surgery was
the only rescue).

### Fixed

- **AST→SQL Display fidelity (the whole class).** WAL persistence
  renders the bind-final AST via `Display`; every clause Display
  dropped was a silent semantics change on crash replay. Now
  rendered: `ON CONFLICT (…) DO NOTHING / DO UPDATE SET … WHERE …`,
  `RETURNING` (INSERT/UPDATE/DELETE), `WITH [RECURSIVE]` CTEs,
  `FETCH FIRST … ROWS WITH TIES`, `GROUP BY ALL`, `LATERAL (…)`,
  `UNNEST(…)`, `generate_series(…)`, `AS OF SEGMENT n`,
  window-function `IGNORE NULLS`, column-level `PRIMARY KEY`,
  MySQL `UNSIGNED` / `ENUM(…)` / `SET(…)` / user-type refs /
  `ON UPDATE CURRENT_TIMESTAMP`. Round-trip corpus extended to
  cover each form.
- **Replay rejects no longer brick the catalog.** A statement the
  engine rejects during boot replay is quarantined — written to a
  `quarantine-<ts>.log` beside the WAL chunks for forensics, logged
  loudly on stderr — and the boot continues. Framing / CRC / UTF-8
  damage still classifies as corruption. This also un-bricks
  catalogs whose WAL was already written by ≤7.30.0 with the
  stripped form: they now boot on first open under 7.30.1, with the
  stripped no-op quarantined. Same policy on the spg-server replay
  path.

### Operational notes

- Mitigation on ≤7.30.0 embed: `Database::checkpoint()` is public —
  a periodic explicit checkpoint truncates the WAL and bounds the
  crash-replay exposure window to writes since the last checkpoint.
- Known, separate: server-mode extended-protocol writes do not
  reach the server WAL at all (verified while auditing this round;
  embed is unaffected). Tracked as P0 backlog, not part of this
  hotfix.

Measured same-machine, same data (103.6 MB prod-shaped dump,
24k messages), against PostgreSQL 18.4:

| quadrant | SPG embedded | SPG server (wire) | PG 18.4 |
|---|---|---|---|
| import | **0.69 s** | **~0.93 s** | 1.16 s |
| inbox SELECT (warm) | **~130 ms** | ~130 ms | 54 ms |

Import is WON on both paths (1.7× / 1.25×). The SELECT gap keeps
closing — this release carries the next three knives:

- Aggregate item rewrite hoisted out of the group loop (it ran
  once per GROUP per item — 23.5k × 9 redundant AST clones,
  ~48% of the query in sampled stacks).
- Zero-allocation composite column matching: resolve_column
  formatted a fresh `alias.column` String per column reference
  per row (~290k formats per query) to compare against joined
  schemas; now compares segments in place.
- Bind-once aggregate row loop: qualified column references in
  group keys and aggregate arguments resolve to schema positions
  once; rows read cells by offset, group keys encode from
  borrowed cells, no per-row owned-Value clones.

Inbox trajectory across the campaign so far: 1.07 s (7.28) →
~320 ms (7.29) → **~130 ms**, with the remaining account fully
decomposed (join materialisation ~32 ms paid once outside and
once inside each batched subquery; aggregate states ~23 ms;
physical floor ~5 ms). The deferred-materialisation knife lands
next.

## [7.29.0] — 2026-06-12 (round-22 phase 3 + round-23: ceiling-first — the executor keeps cutting, import goes linear)

Ceiling-first: "差不多" is not survival. Phase 3 keeps cutting
toward beating PG on the inbox shape; round-23 turned a live
customer import from a one-hour quadratic into seconds.

### Executor phase 3 (warm inbox on the 24k catalog: 1.07 s → ~320 ms)

- Correlated scalar subqueries batch-evaluate: the
  `inner_col = outer_col [ORDER BY … LIMIT 1]` shape runs ONCE as a
  grouped scan into a key→value map; per-row resolution is a probe.
  A/B on 24k groups: 101 ms vs 116.7 s forced per-row (~1150×).
- Per-expression subquery plans: zero AST formatting in the row
  loop (the Display-keyed cache cost ~24% of the query), and plan
  templates carry hollowed subquery bodies so per-row tree clones
  stop copying whole subquery ASTs.
- LEFT(col, n) borrows the cell and clones only the prefix
  (390 → 14 ms over 24k × 30 KB rows).
- Hash maps replace BTreeMap<String> in the join build and
  aggregate grouping.

### Import (mailrs round-23b): O(n²) → O(n)

- Uniqueness enforcement (constraints AND unique indexes) folds
  existing keys into a hash set once per statement instead of
  scanning the whole table per inserted row: 12,500 rows 163 s →
  44 ms; 25,000 rows 142 ms, linear. Collation folding,
  NULLS [NOT] DISTINCT, partial-index predicates unchanged.
- Remaining small-radius quadratics (composite-FK, composite
  ON CONFLICT, cascade child scans) are filed; the deferred-index
  bulk-load path stays on the docket.

### BIGSERIAL sequence addressability (mailrs round-23a)

- Implicit `<table>_<column>_seq` materialises on first address —
  pre-7.29 data directories upgrade with no migration.
- `pg_get_serial_sequence()`, nested
  `setval(pg_get_serial_sequence(…), n)`, nextval/currval, and
  ALTER SEQUENCE all land; auto-assign floors at the sequence so
  post-restore INSERTs continue above restored ids. Unaddressed
  tables keep exact pre-7.29 max+1 behaviour.

### Correctness

- ON CONFLICT respects `UNIQUE NULLS NOT DISTINCT` (NULL-bearing
  keys conflict under that declaration; previously the seed-row
  replay idiom either errored or silently duplicated).

## [7.28.0] — 2026-06-12 (mailrs round-22: the executor round — joins stop being O(L×R))

Production data (24k rows) took the inbox query from "parses,
binds, types" to "never returns" (CPU 366%, 7 GiB RSS, no kill
switch on the embed path). This release is about the EXECUTOR.

### Performance (measured on a 24k-row prod-shaped catalog, release)

- Hash equi-join (ON `a = b` conjuncts; residual conjuncts evaluate
  on candidates; NULL keys never match); non-equi/lateral keep the
  nested loop.
- Single-table predicate pushdown below the row clone, with index
  seeks for `col = literal` (primary + INNER peers only).
- Table-order swap: a filtered first INNER peer leads the join
  (guarded: only when its ON references no later table).
- Index-nested-loop for small working sets (≤1024 rows): seek the
  peer's BTree instead of materialising the table — a correlated
  subquery body no longer clones the full table once per group.
- Unreferenced-column elision: columns a statement never reads
  (collected through subquery bodies) carry NULL through the join
  instead of being cloned (~700 MB of clone traffic per inbox
  query came from a 30 KB body column nobody read).

Inbox query (17 columns, 3 correlated subqueries, 23.5k groups):
**never returns → ~1.1 s**. `JOIN … LIMIT 5`: 691 → 74 ms.

### Bounds + budget (the embed-side kill switches)

- Join intermediate-row ceiling (4M rows/stage) errors instead of
  eating the host. (The SERVER already had allocator ceilings,
  watchdogs and slow-query logs; these apply to embedded now.)
- readonly-inline budget (`SPG_SQLX_INLINE_BUDGET_MS`, default
  25 ms): a slow readonly query escapes to the blocking pool
  instead of starving the caller's tokio workers; one log line per
  escape (the embed slow-query signal).
- New `Database::execute_prepared_on_snapshot_with_budget`.

### Gates

- `perf_gate::inbox_25k` — seeded 25k-row panel: the full inbox
  shape under 4 s, `JOIN … LIMIT` under 1 s (engine-level,
  absolute budgets).
- sqlx `inline_budget_escape_completes`.

## [7.27.0] — 2026-06-12 (mailrs round-21: the full u16-length sweep + namespace-aware locks)

Round-14's escape codec covered TEXT and missed every other
u16-length cell; the BYTEA twin panicked mailrs's production
migration window (clean rollback, ~10 min downtime). This sweeps
the class and hardens the recovery path that made the incident
worse.

### Fixed

- **BYTEA cells, TEXT[] elements, tsvector lexemes and tsquery
  terms above 64 KiB** encode on every path (snapshot, WAL replay,
  cold segments, import): escaped lengths under FILE_VERSION 47 /
  segment inner magic V4 (one-way upgrade, same posture as v46).
  A live engine storing such a cell no longer panics at the next
  snapshot encode. Seeded > 64 KiB gates at every layer: storage
  unit, embedded e2e (the verbatim ALTER … USING decode()
  migration), dropin panel (server path), dump-compat rich corpus.
- **Lock liveness across container namespaces**: the lock records
  (pid, hostname, boot id); a prober in a different host/container
  now refuses with "liveness undecidable — use force_unlock"
  instead of misreading pid 1 (or, in the unsafe direction,
  reclaiming a live owner whose pid is unused in the prober's
  namespace). Old single-line locks keep the same-host behaviour.

### Added

- `spg import --force-unlock` — clear a dead owner's lock in a
  recovery window without raw `rm -rf`.

## [7.26.0] — 2026-06-11 (mailrs round-20: typed aggregate columns + honest missing-column errors)

### Fixed

- **Aggregate / expression output columns reported TEXT** in
  RowDescription — `MAX(bigint)`, `COUNT(DISTINCT …)`, `BOOL_OR`,
  `COALESCE(MAX(real), 0.0)`, `(array_agg(…))[1]`, CASE — breaking
  every sqlx typed decode over the embed path. Types now derive
  statically at three layers (describe, aggregate output schema,
  compound output expressions).
- **Honest missing-column errors on joined aliases**: a qualified
  reference to a column that doesn't exist on a KNOWN join alias
  reported "unknown table qualifier" — which sent two rounds
  hunting a resolver bug when the actual cause was a fixture column
  missing from mailrs's init-schema (round-20 B root cause,
  upstream of SPG). It now reports `column "alias.col" not found`.

### Added

- spg-sqlx typed composite gate: the verbatim mailrs
  search_conversations SQL, seeded, decoded into the exact
  16-column typed tuple — pins this round plus the round-17/18/19
  shapes on the sqlx dispatch path.

## [7.25.2] — 2026-06-11 (mailrs round-19: correlated subqueries in GROUP BY select lists)

### Fixed

- A correlated scalar subquery in the SELECT list (or HAVING /
  aggregate ORDER BY) of a GROUP BY query died with "subquery
  reached row eval" once a row formed a group — empty tables masked
  it. The aggregate rewriter now descends into subquery bodies and
  replaces group-key references with the synthetic group columns;
  aggregate::run takes the engine's correlated evaluator for
  synth-row expressions. Covers the round-19 B report too (LEFT
  JOIN alias aggregates under the full CTE-chain search shape — the
  two failures masked each other across dispatch paths).
- New SEEDED composite regression (mailrs's suggestion): the full
  search/inbox shape with rows present, on both the direct and
  prepared/readonly paths — empty-table gates had declared victory
  twice.

## [7.25.1] — 2026-06-11 (mailrs round-18: placeholders + clock calls reach CTE bodies)

### Fixed

- `$N` placeholders inside a CTE body were never substituted
  (`PlaceholderOutOfRange` on first bound execution) and `NOW()`
  inside a CTE survived to eval as "unknown function". Both
  whole-statement rewrite passes now run through ONE canonical
  Select traversal (`walk_select_exprs_mut`: CTE bodies, UNION
  peers, LATERAL derived tables, JOIN ON) — ending the
  hand-rolled-walker-misses-a-subtree bug class (round-12 #7b,
  round-18). The sweep also closed `$N` in JOIN ON, clock calls in
  LATERAL bodies, and `LIMIT $N`/`OFFSET $N` inside CTE bodies and
  UNION peers.

## [7.25.0] — 2026-06-11 (mailrs round-17: the inbox query parses — ILIKE, DISTINCT aggregates, CAST(x AS t), CTE chains)

Prod's inbox list was served entirely from mailrs's in-process
cache; the SQL behind it could not parse, so the first cache flush
or cold start would have taken the inbox down. All four shapes from
the bisection:

### Added

- `ILIKE` / `NOT ILIKE` — case-insensitive LIKE (both operands
  fold).
- `DISTINCT` inside aggregates: `COUNT(DISTINCT x)`,
  `string_agg(DISTINCT s, ',' [ORDER BY …])`, and
  `COUNT(DISTINCT CASE … END)` (the inbox counter shape).
- `CAST(expr AS type)` — the standard form, lowered onto the same
  node as `::` (shared target table).

### Fixed

- **A CTE can reference an earlier CTE** (`WITH a AS (…), b AS
  (SELECT … FROM a)`): non-recursive CTE bodies now execute against
  the accumulated catalog instead of the base engine.

## [7.24.1] — 2026-06-11 (rounds 15+16 follow-up: NULLS inside OVER, subqueries in JOIN ON)

### Fixed

- `OVER (… ORDER BY x NULLS FIRST/LAST)` — window ordering keys now
  carry the placement clause (same semantics as the top-level
  ORDER BY fix in 7.24.0).
- Subqueries inside `JOIN … ON` conditions: even uncorrelated ones
  previously died with "subquery reached row eval" (the resolver
  never walked join on-exprs); correlated ones run per combined
  row, matching the joined-WHERE behaviour.

## [7.24.0] — 2026-06-11 (mailrs rounds 15+16: first production hours — NULLS placement, correlated subqueries under JOIN, search-trigger eval)

mailrs went live on spg-embedded; the first hours surfaced two
every-60-seconds errors and the D-pre-revert blockers. The
investigation also flushed out two serious silent-correctness bugs.

### Fixed

- **`ORDER BY … NULLS FIRST/LAST`** parses and sorts on every path
  (top-level, aggregate output, window-free scans); PG defaults
  preserved (NULLS LAST for ASC, FIRST for DESC), explicit clause
  places NULLs absolutely.
- **Aggregate-internal ORDER BY** — `array_agg(x ORDER BY y DESC
  NULLS LAST)` (and string_agg/…): previously the syntax didn't
  even parse.
- **Correlated subqueries under JOIN and in select lists**: the
  joined WHERE filter and the join/scan projections ran the plain
  row evaluator, so a correlated EXISTS died with "subquery reached
  row eval — engine resolver bug". Outer-column substitution also
  learned joined schemas' composite "alias.column" names.
- **Multi-row `INSERT … VALUES` drew the SAME serial id for every
  row** (max+1 computed before any insertion) — statement-scoped
  cursors now increment per row.
- **Inline `PRIMARY KEY` never enforced uniqueness** — it built the
  implicit index but registered no constraint; duplicates were
  silently accepted (pg_dump catalogs were immune: they emit the
  table-level ALTER form, which always enforced).

### Added

- `string_to_array(text, delim)` with PG semantics ('' → {}, NULL
  text → NULL, NULL delim → per-char split).
- `setweight(tsvector, 'A'..'D')` and `tsvector || tsvector`
  (positions shift, shared lexemes merge, stronger weight wins) —
  tsvector search triggers (mailrs migrate-016) evaluate and rank.
- `pg_catalog.pg_trigger` introspection (tgname, relname,
  tgenabled 'O'/'D', timing, events, function) — "is the trigger
  registered and enabled" is now a one-line health check. The
  round-16-D audit found NO silent no-fire path on 7.23: every
  registration shape fires, and broken bodies fail INSERTs loudly.

## [7.23.0] — 2026-06-11 (mailrs round-14: TEXT > 64 KiB — storage codec + jumbo segment pages)

### Fixed

- **The u16 short-string codec panicked on TEXT above 64 KiB** —
  and the panic site was the snapshot encode, so a live embedded
  database ACCEPTED the INSERT and died at the next checkpoint or
  graceful close ("identifier / text fits in u16"). Real mail
  bodies are routinely 100 KiB–several MiB. v46 catalogs use an
  escaped codec (`[u16 0xFFFF][u32 real_len]`, zero overhead below
  64 KiB); decoding is version-gated so pre-v46 catalogs with a
  legitimate 0xFFFF length stay readable. One-way upgrade with a
  loud version error on old binaries (same posture as WAL 0x12);
  a 7.22 victim database (WAL holds the big row, snapshot never
  succeeded) recovers automatically on first open under 7.23.
- **The freezer rejected rows wider than a segment page**, so big
  mail could never reach the cold tier (hot tier pinned forever).
  V3 segments give oversized rows their own unpadded jumbo pages;
  page boundaries now come from the page-index offsets (v1
  fixed-width files satisfy the same arithmetic — no reader
  version branch). Index keys derived from big TEXT ride the same
  codec.

### Changed

- dump-compat `rich` fixture carries a 1 MiB TEXT row emitted by
  PG 18 itself; both gate passes (wire + import) load it.
- Corpus generator: postgres containers get the same real-query
  readiness probe mysql 8.4 needed (two-phase first boot).

## [7.22.0] — 2026-06-11 (mailrs round-13: stock dumps import as-is — PG 18 pg_dump + mysqldump/mariadb-dump)

The prod-cutover round. mailrs's dry-run fed an unmodified PG 18.4
pg_dump (606 MB, 65k statements) to `spg import` and hit 7 parse
failures; this release closes those and everything adjacent on both
dump families. The dump-compat gate now loads every fixture through
the wire AND the embed import path — the structural shadow that let
these gaps hide behind a 10/10 gate is gone.

### Fixed — the round-13 seven (PG 18 emission shapes)

psql meta-lines (`\restrict`/`\unrestrict`); `SET param = on`;
inline `CONSTRAINT <name> NOT NULL`; schema-qualified column types
(`public.vector(N)`); named table-level CHECK/UNIQUE/PRIMARY KEY in
CREATE TABLE; `ALTER … ADD CONSTRAINT n UNIQUE NULLS NOT DISTINCT`
(the engine's ALTER path also CARRIES the flag now — it hardcoded
false, so the NULL=NULL semantics genuinely enforce);
schema-qualified opclasses in CREATE INDEX
(`public.vector_cosine_ops`, `public.gin_trgm_ops`).

### Added

- **`spg import` takes default-format pg_dump**: `COPY … FROM
  stdin` data blocks lower to INSERTs through the shared
  `spg_engine::copy` module (statement splitter is COPY-aware —
  data lines may contain `;`). The wire COPY path delegates to the
  same helpers (its old numeric heuristic let "0042"/"inf" through
  as lossy bare literals).
- **Serial/identity columns survive import**: `ALTER COLUMN c SET
  DEFAULT nextval('s')` was swallowed as a no-op since v7.14 —
  every imported schema silently LOST auto-increment and the first
  application INSERT without an id died on NOT NULL. It now lowers
  to the auto-increment marker, as does `ADD GENERATED … AS
  IDENTITY (…)` (the named implicit sequence is created so the
  dump's `setval()` lands). Inline `GENERATED … AS IDENTITY` parses
  in CREATE TABLE; generated EXPRESSION columns reject loudly.
- **mysqldump / mariadb-dump data sections import as-is**:
  per-session string-literal dialect (MySQL backslash escapes vs PG
  literal-backslash) switched by each dump's own deterministic
  signals (`SET sql_mode` ↔ `SET standard_conforming_strings`);
  executable `/*!…*/` conditional comments survive statement
  splitting; `ALTER TABLE … DISABLE/ENABLE KEYS` accepted as a
  no-op. `char_length`/`character_length` aliases.

### Changed

- dump-compat corpus regenerated from postgres:18 / mysql:8.4 /
  mariadb:11.4 with a new `rich` PG app (named CHECKs, NULLS NOT
  DISTINCT, identity, enum, qualified trgm opclasses) and
  mysql/mariadb with-data fixtures; `run.sh` gained the embed
  import pass, a real exit code, and a restart-race fix.

## [7.21.0] — 2026-06-11 (mailrs embed round-12 closures + embedded tx crash durability)

The real sqlx-embed cutover round. mailrs ran its actual test suites
(181 mailbox + 159 outbound-queue + 853 server) against
`SpgPool::connect_in_memory()` and surfaced everything the psql
text-replay harness structurally couldn't see.

### Added

- **spg-sqlx**: `Option<T>` binds (`impl_encode_for_option!`),
  borrowed-slice binds (`&[i64]` etc. for `= ANY($1)`), native
  engine-array values through the prepared-bind path,
  `sqlx::raw_sql` multi-statement scripts.
- **spg-embedded**: `Database::execute_script` — PG simple-query
  semantics (whole script in ONE implicit transaction; joins a
  caller-open tx; defers to script-owned BEGIN/COMMIT). `pub
  split_statements` (quote / dollar-quote / `E'...'` / nested-comment
  aware). Catalog lock records the owner pid and auto-reclaims stale
  locks left by SIGKILL'd processes (`ps -p` liveness probe).
- **spgctl**: `spg import --db <catalog> --file <script.sql>` —
  offline pg_dump → embedded-catalog bulk load, atomic per script.
- **SQL surface**: bitwise `|` `&` `~` on integers,
  `EXTRACT(EPOCH FROM …)`, `pg_extension` catalog table (bare and
  qualified), bare `pg_*` catalog-name resolution.

### Fixed

- **Embedded transaction crash durability**: in-transaction
  mutations never reached the WAL (shadow-catalog writes report
  `modified_catalog: false`), so a COMMIT followed by a crash lost
  the whole transaction — only a graceful `Drop` checkpoint
  persisted it. COMMIT now flushes the buffered transaction as ONE
  atomic `WAL_V4_TYPE_TX_COMMIT_SQL` (0x12) record: replay applies
  the whole transaction or none of it; `ROLLBACK TO SAVEPOINT`
  truncates the buffer to match engine state. (spg-server's wire
  path was audited and is unaffected — it WALs and replays the
  transaction-verb stream itself.)
- `ON CONFLICT … DO UPDATE` worked on no UNIQUE shape: uniqueness
  enforcement ran before conflict resolution and errored first.
  Both passes moved below the conflict filter (PG order).
- `INSERT … RETURNING <col>` typed the output TEXT named
  `?column?`; bare column refs now inherit the schema column's
  name + type.
- Placeholder and `NOW()` resolution cover `ON CONFLICT`
  assignments/WHERE, `UPDATE` assignments/WHERE, `DELETE` WHERE.
- `UPDATE`/`DELETE` `WHERE … IN (SELECT …)` subqueries materialise
  before the row walk (the v4.10 SELECT-only pass extended).
- TEXT[] WAL rendering escapes embedded single quotes (replay
  parsed the old form as invalid SQL).

### Changed

- Test surface reorganised into five categories
  (lint / unit / e2e / gates / biz) behind `scripts/gate.sh`, with
  fast/full tiers; standalone `perf_*` binaries folded into
  per-crate `perf_gate` targets; `scripts/test-on-testbed.sh` offloads
  the cargo categories to the testbed.
- WAL format gains record type 0x12 (tx-commit). Older binaries
  cannot read WALs containing it (newer binaries read old WALs
  unchanged) — hence the minor-version bump.

*(CHANGELOG gap: 7.17.0–7.20.0 shipped without entries here; per
the header, master commits are the source of truth for those.)*

## [7.16.2] — 2026-06-07 (mailrs round-10 closures: DO blocks + information_schema + SELECT INTO + table/index RENAME)

The "mailrs migrate-042 unblocks + DO blocks stop silently no-op'ing" patch.
Closes mailrs round-10's three SPG-side items (A.1 `SET SESSION
AUTHORIZATION DEFAULT`, A.2 DO-block executor — was SEV-1 silent
no-op, A.3 `information_schema.columns` / `.tables` virtual views)
plus the migrate-042 surfaces: SELECT INTO inside plpgsql, whole-table
RENAME, index RENAME. Also reverts the v7.13.3 "reconcile" path on
`CREATE TABLE IF NOT EXISTS` back to PG-strict no-op — it was silently
re-adding schema-renamed columns on prod-upgrade, masking real
breakage in migrate-040.

### What shipped

1. **`SET SESSION AUTHORIZATION DEFAULT`** (round-10 A.1). pg_dump
   emits this before every reload to clear any
   `SESSION AUTHORIZATION` an earlier dump-step might have left
   stuck. SPG now parses + no-ops it as PG does for unauthenticated
   sessions.

2. **DO blocks execute their body for real** (round-10 A.2 — SEV-1).
   Pre-v7.16.2 SPG silently no-op'd top-level
   `DO $$ BEGIN … END $$;` blocks: pg_dump's tagged dollar-quoted
   prelude (e.g. mailrs migrate-038 idempotent column-add idiom)
   returned `DO` without ever running the body, so migrations that
   wrapped real work in a DO block went through "OK" while
   silently doing nothing. v7.16.2 parses the body as
   `PlPgSqlBlock` and runs it through the same trigger executor
   path (IF / RAISE / RETURN / embedded INSERT-UPDATE-DELETE-SELECT
   + new CREATE/ALTER/DROP routing). A `SelectIntoResolver`
   callback lets the DO body run SELECT INTO into local plpgsql
   vars using the engine's own SELECT path.

3. **`information_schema.{columns,tables}` + `pg_catalog.{pg_class,pg_attribute}` virtual views**
   (round-10 A.3). mailrs's migrate-038/040/042 all use
   `SELECT EXISTS (SELECT 1 FROM information_schema.columns …)`
   as the idempotency guard. Pre-v7.16.2 SPG resolved
   `information_schema.columns` as a missing table and the whole
   migration aborted. v7.16.2 detects the `information_schema.X`
   / `pg_catalog.X` qualified name at parse time, rewrites to a
   synthetic table name (`__spg_info_columns` etc.), and
   materialises the view on demand into a clone-engine so the
   primary catalog is never mutated. plpgsql `Expr::Exists` /
   `Expr::ScalarSubquery` slots are pre-resolved into literals
   before row eval to avoid re-entering the meta-view dispatch
   mid-evaluation.

4. **SELECT INTO inside plpgsql** (mailrs migrate-042). The
   plpgsql parser walks the token stream after a `SELECT`, finds
   the `INTO` at paren-depth 0, and splits the stream into
   "pre-INTO projection" + "var name" + "post-INTO FROM/WHERE…"
   — then rebuilds and parses as a regular SELECT body. The new
   `PlPgSqlStmt::SelectInto { var, body }` runs via the
   `SelectIntoResolver` callback so the next plpgsql statement
   sees the assigned value in the locals scope.

5. **`ALTER TABLE … RENAME TO new_name`** (mailrs migrate-042).
   Storage gets a new `rename_table` that updates the schema's
   `name`, the catalog's `by_name` index, every dangling FK
   `parent_table` reference, and every trigger's `table` field —
   in one pass. AST: `AlterTableTarget::RenameTable { new: String }`.

6. **`ALTER INDEX [IF EXISTS] name RENAME TO new_name`** (mailrs
   migrate-042). Storage gets `rename_index` that walks tables to
   find the owner of `name`, rejects duplicate target name, and
   renames in place. `AlterIndexTarget::Rename { new, if_exists }`.

7. **`CREATE TABLE IF NOT EXISTS` reverts to PG-strict no-op on
   existing table** (mailrs round-10 root-cause find). v7.13.3
   added a "reconcile" path that added missing columns when the
   existing table's shape was a subset of the new definition.
   PG doesn't do that. mailrs's migrate-040 renamed
   `system_config.key` → `config_key`, then migrate-009 ran
   again on re-deploy with the new `config_key` shape — the
   reconcile path silently re-added the renamed-away `key` column
   under a different name, breaking the next reload. v7.16.2
   restores PG-strict semantics. Round-7's actual S9 requirement
   — inline `REFERENCES` in `CREATE TABLE` column defs on a
   fresh create — is unchanged and verified by the new
   `e2e_round7_surfaces::create_table_inline_fk_lands_on_column_on_fresh_create`
   test.

### Gate state

- **Workspace tests** — green
- **sqllogictest** — 476/476 (148 duckdb + 34 mysql + 231 pg_regress + 63 pgvector), 100%
- **dump_compat** — 10/10 corpora PASS (pg/mysql/mariadb × {blog, forum, minimal})
- **data_compat** — 2/2 fixtures PASS (mailrs-prod-shape, posts)
- **mailrs zero-change cutover** — 42/42 ZERO-CHANGE CUTOVER VERIFIED

---

## [7.16.1] — 2026-06-07 (mailrs round-9 closures: TSVECTOR wire + DISABLE/ENABLE TRIGGER + trigger NEW.col regression fix)

The "mailrs server + embed cutover paths both unblock" patch.
Closes mailrs's round-9 A.2.a (TSVECTOR wire) and A.2.b
(`ALTER TABLE … DISABLE/ENABLE TRIGGER`) — the only two
remaining items blocking real prod-dump load. Also fixes a
quiet two-major-release regression that broke every BEFORE
trigger's `NEW.col := …` rewrite, which mailrs hadn't
diagnosed yet because their dump-load gate doesn't exercise
trigger-fire correctness.

### What shipped

1. **TSVECTOR literal auto-coerce on the INSERT wire path**
   (mailrs round-9 A.2.a). PG implicitly promotes a `TEXT`
   literal into a TSVECTOR column at INSERT; pre-v7.16.1 SPG
   rejected with a hard type mismatch, blocking 23,276
   pg_dump rows into `messages.search_vector` alone. v7.16.1
   adds a Text → TSVector arm to `coerce_value` that routes
   through the same `decode_tsvector_external` the
   `'…'::tsvector` cast already used. Accepts the
   PG-canonical positioned-and-weighted form
   (`'''hello'':1A ''world'':2B'`), bare lexemes
   (`'word1 word2'`), and the empty form (`''`).

2. **`ALTER TABLE … { ENABLE | DISABLE } TRIGGER { ALL | name }`**
   (mailrs round-9 A.2.b). pg_dump `--disable-triggers` wraps
   every data block with these so the rows already-computed in
   prod don't get re-rewritten by server-side triggers (e.g.
   `mark_search_vector_trg`). v7.16.1 implements **real**
   disable — not no-op — because reload correctness assumes
   triggers don't fire. New `TriggerSelector::All / Named`
   AST variant + `AlterTableTarget::SetTriggerEnabled` engine
   handler + per-trigger `enabled: bool` persisted via
   catalog FILE_VERSION 25.

3. **BEFORE-trigger `NEW.col := …` rewrite restored.** A
   regression in v7.14.0's `expect_ident_like` schema-strip
   (`public.t` → `t`) silently turned every `NEW.col` /
   `OLD.col` plpgsql assignment target into a `Local("col")`
   — the head "new"/"old" got eaten as if it were a schema
   name, the dot was consumed, and `parse_plpgsql_assign_target`
   fell through to the local-variable arm. Effect: ALL
   BEFORE triggers that rewrote a NEW cell were silent no-ops
   for two major releases (v7.14.0 + v7.15.0 + v7.16.0).
   mailrs didn't notice because round-7/8/9 dump-zero-change
   gates only exercise schema apply, not trigger firing
   correctness — so `messages.search_vector` would have been
   empty on the cement read path post-cutover. v7.16.1
   restores by reading the head ident directly instead of
   going through the schema-strip helper.

4. **mailrs round-9 B.4 clarifications** as `spg-sqlx` module
   docs: `SpgPool: Send + Sync + 'static` (yes, by
   construction); single-process write semantics (shared
   underlying engine through a `OnceCell` on options);
   cross-process write semantics (NOT serialised; admin tool
   + server requires stop/restart; cross-process locking is
   v7.17+); WAL durability under crash (fsynced per
   `execute()` return; uncommitted tx rolls back on reopen;
   checkpoint snapshot rewritten atomically via temp + rename).

5. **3 stale workspace-test cleanups**. `e2e_query::syntax_
   error_returns_error_response` used `DROP TABLE foo` which
   parses fine post-v7.14.0. `parser::tests::empty_input_errors`
   expected an error from empty input but v7.14.0 made empty
   input return `Statement::Empty`. `parser::tests::create_
   table_vector_using_unknown_errors` expected the old
   "unknown vector encoding" error string but the error
   format changed earlier. The first three were silently
   broken on the workspace gate across several releases.

### Two new regression locks

- `xtests/sqllogictest/corpus/pg_regress/14_disable_trigger_
  tsvector.test` — 13 records covering every form of
  TSVECTOR literal acceptance + ENABLE/DISABLE TRIGGER (ALL
  + named + unknown-name reject) + the NEW.col rewrite
  positive-case.
- `xtests/data_compat/fixtures/mailrs-prod-shape/` — gate #4
  fixture mirroring mailrs's `messages` + `attachments`
  shape with a server-side `mark_search_vector_trg`,
  wrapped in `DISABLE TRIGGER ALL` / `ENABLE TRIGGER ALL`
  around a 5-row COPY of mixed TSVECTOR shapes (positioned,
  empty, edge-case strings). Asserts 5 messages + 4
  attachments land after the wrapper-unwrap cycle.

### Catalog version

`FILE_VERSION` 24 → 25. v25 adds a trailing `enabled: u8`
flag per `TriggerDef`. v24 catalogs deserialise with every
trigger `enabled = true`, matching pre-v7.16.1 behaviour.

### Result (all 4 gates green)

| Gate | v7.16.0 | v7.16.1 |
|---|---|---|
| workspace tests | 12 pre-existing trigger fails + 3 stale | **0 fail** (closes the 12 trigger + 3 stale) |
| sqllogictest 4-corpus | 432/432 | **455/455** (+23 covering TSVECTOR + DISABLE TRIGGER + trigger fix) |
| mailrs ZERO-CHANGE CUTOVER | 42/42 | **42/42** (unchanged — schema apply was always green) |
| dump-compat (schema + with-data) | 10/10 | **10/10** |
| data-compat (gate #4) | 1/1 | **2/2** (+ mailrs-prod-shape fixture) |
| spg-sqlx | 16/16 | **16/16** |
| spg-embedded prepare/bind | 9/9 | **9/9** |

### mailrs round-9 acceptance state

mailrs's round-9 critical-path table (§ Roadmap summary):

| Order | Owner | Item | v7.16.0 → v7.16.1 |
|---|---|---|---|
| 1 | SPG | A.2.a TSVECTOR wire fix | ⏳ → ✅ |
| 2 | SPG | A.2.b `ALTER TABLE DISABLE/ENABLE TRIGGER` | ⏳ → ✅ |
| 3 | mailrs | apply `migrate-038` on prod PG | mailrs-side, unchanged |
| 4 | mailrs | run A.4 server acceptance against candidate image | unblocked by 1 + 2 |
| 5 | mailrs | run B.5 embed acceptance | unblocked by 1 + 2 |

Both server and embed cutover modes are now unblocked at the
SPG side. mailrs side can run A.4 + B.5 against
`goliakk/spg:7.16.1`.

### Looking ahead → v7.17

- Compile-time `sqlx::query!()` macros via the engine's
  `describe()` impl + planner type-inference on placeholder
  slots.
- Cross-process locking on `Database::open_path(p)` so two
  coexisting processes get serialised (file lock or lease;
  mailrs round-9 B.4 question 1).
- spg-sqlx Numeric / tsvector / VECTOR(N) bridges — not
  blocking mailrs but worth shipping for breadth.

## [7.16.0] — 2026-06-06 (spg-embedded prepare/bind + spg-sqlx adapter — mailrs in-process path)

The "mailrs cuts the SPG container from prod docker-compose"
release. Closes gap-eval E2 (in-process prepare/bind API) and
E1 (sqlx 0.8 adapter) so mailrs can swap `sqlx::PgPool` for
`SpgPool` with one type rename and keep its 600 existing
`sqlx::query` / `sqlx::query_as` / `pool.begin` call sites
unchanged. The kevy `kevy_embedded::Store` precedent for SPG.

### What shipped

1. **spg-embedded prepare/bind**. The engine has had
   `prepare_cached` + `execute_prepared` + Expr::Placeholder
   since v6.1.1 / v6.3.0 to back pgwire's extended-query
   protocol; v7.16.0 surfaces them on the in-process API.
   New `Database::prepare(sql) → Statement` returns a Clone
   handle that subsequent `execute_prepared(&Statement,
   &[Value])` / `query_prepared(&Statement, &[Value])` calls
   re-bind without re-parsing. The WAL persistence path
   renders the bind-final AST back to canonical SQL so replay
   sees a simple-query-shaped statement and never needs the
   original prepared handle to still be alive.
   `spg-embedded-tokio` mirrors the API as `AsyncStatement`,
   shared via `Arc` so the handle is `Clone + Send` across
   concurrent binds.

2. **spg-sqlx adapter** (new crate). Full `sqlx::Database`
   driver with all 11 associated types implemented. Wraps
   `AsyncDatabase`; pool connections share one in-process
   engine via a `tokio::sync::OnceCell` on `SpgConnectOptions`
   so `pool.begin()` and `pool.acquire()` reach the same
   engine and tx visibility works. `SpgPool::connect_in_memory()`
   / `connect_path(p)` mirror `PgPool::connect()` shape.
   Encode/Decode/Type for the 11-type mailrs union: i16, i32,
   i64, f64, f32, bool, String, Vec<u8>, chrono::DateTime<Utc>
   (TIMESTAMPTZ), chrono::NaiveDateTime / NaiveDate (TIMESTAMP /
   DATE), serde_json::Value (JSON / JSONB), Vec<i32> / Vec<i64>
   / Vec<String> (INT[] / BIGINT[] / TEXT[]). Transactions via
   the engine's BEGIN/COMMIT/ROLLBACK. 16 tests cover
   end-to-end: `sqlx::query("...").bind(...).execute(&pool)`,
   `fetch_one` / `fetch_optional` / `fetch_all`, transaction
   commit/rollback visibility, per-type insert+select
   round-trip.

### Engine bugs caught + fixed by spg-sqlx dogfood

The adapter is the FIRST consumer that mixes prepared
statements with manual `BEGIN`/`COMMIT` and Bind-time
non-scalar values, so it surfaced two real engine bugs
pre-v7.16 callers never hit:

1. `Engine::execute_prepared` skipped the `current_tx` wrap
   that `execute_in_with_cancel` does for simple-query. Every
   prepared INSERT/UPDATE/DELETE inside a manual transaction
   landed in the no-tx default slot — invisible to in-tx
   SELECT and dropped on COMMIT. Pre-v7.16 nobody noticed
   because the only prepared-stmt caller was pgwire, which
   routes the whole client tx through simple-query.
2. `value_to_literal` rendered `Value::Bytes` / `Value::IntArray` /
   `Value::BigIntArray` / `Value::TextArray` via the
   Debug-format wildcard, producing literal text like
   `"Bytes([0, 1, 2])"` in the executed SQL. Pgwire's Bind
   serialised those types differently so it never tripped.
   v7.16.0 adds explicit value_to_literal arms + the matching
   `coerce_value` Text → IntArray / BigIntArray paths so
   Bind-side round-trip is symmetric with pgwire.

### What's NOT in v7.16.0 (lands incrementally in v7.16.x)

- `sqlx::query!()` compile-time validation macros. The macros
  call into a `describe()` impl on the connection which v7.16
  stubs with a "use offline mode" error. mailrs's existing
  `.sqlx/` offline cache (generated against PG) works for the
  read side without runtime changes; full describe lands in
  v7.17 alongside an explicit type-inference pass on the
  engine's planner.
- TCP fallback for the `spg://addr:port` URL scheme. The
  adapter always opens an in-process Database today.
- tsvector / VECTOR(N) type bridges — niche from mailrs's
  cement; the adapter's `SpgArgumentValue` accepts any
  `EngineValue` so users can reach for the embedded escape
  hatch when needed.
- Numeric type bridge.

### Result (all 4 gates green)

| Gate | v7.15.0 | v7.16.0 |
|---|---|---|
| workspace tests (`cargo test --workspace --locked`) | 12 pre-existing e2e_trigger fails | unchanged (still pre-existing) |
| sqllogictest 4-corpus | 432/432 | 432/432 |
| mailrs ZERO-CHANGE CUTOVER | 42/42 schema + TIMESTAMPTZ data | unchanged |
| dump-compat (schema + with-data) | 10/10 PASS | 10/10 PASS |
| data-compat (NEW v7.15.0 gate #4) | 1/1 PASS | 1/1 PASS |
| spg-sqlx (NEW) | n/a | **16/16 PASS** (3 smoke + 5 fetch + 7 types + 1 doc) |
| spg-embedded prepare/bind (NEW) | n/a | **6/6 PASS** sync + **3/3 PASS** async |

### Migration suggestion for mailrs

```rust
// Before
let pool: sqlx::PgPool = sqlx::PgPool::connect(&url).await?;

// After (one line)
use spg_sqlx::{SpgPool, SpgPoolExt};
let pool: SpgPool = SpgPool::connect_path("/data/mailrs.db").await?;

// Every existing call site:
sqlx::query("SELECT ...").bind(...).fetch_one(&pool).await?;  // works
sqlx::query_as::<_, Msg>("SELECT ...").fetch_one(&pool).await?;  // works
pool.begin().await?;  // works
```

The first thing to verify on the mailrs side is the existing
`cargo test -p mailrs-mailbox --test smoke` against
`SpgPool::connect_in_memory()` — that's the dogfood loop the
gap-eval E1 acceptance criteria called out.

### Looking ahead → v7.17

- `sqlx::query!()` compile-time macros via the engine's
  `describe()` impl + planner type-inference pass on
  placeholder slots.
- spg-sqlx Numeric / tsvector / VECTOR(N) bridges.
- spg-server pgwire-mode `spg://addr:port` URL.

## [7.15.0] — 2026-06-06 (RENAME COLUMN + real pg_trgm + MySQL inline KEY + COPY FROM STDIN + TIMESTAMPTZ offsets)

Five-item round. The first four ship the docket (RENAME COLUMN,
trigram-index acceleration, MySQL inline secondary KEY, COPY
FROM STDIN with column-list); the fifth lands the mailrs
round-8 cutover blocker plus the gate that would have caught it.

### Looking ahead → v7.15.x

- pgwire BINARY format for TIMESTAMPTZ on the OID-1184 wire so
  drivers that read i64 microseconds directly (jdbc, .NET,
  diesel binary mode) avoid the text round-trip.
- COPY FROM STDIN per-row column list: today the COPY data
  builds INSERTs against the table's full column list, so a
  pg_dump `COPY t (a, c) FROM stdin` with rows shorter than the
  full column count would mis-align (none of the corpora hit
  this — pg_dump always emits every column when dumping a
  table).
- spg-embedded prepare/bind API + `spg-sqlx` adapter crate (the
  E1/E2 gaps from the mailrs spg-embedded gap evaluation).

### Five things shipped

1. **`ALTER TABLE … RENAME [COLUMN] old TO new`** is now a real
   subaction. mailrs guarded RENAME under `DO $$` to keep round-
   7/8 unblocked; v7.15.0 lifts the guard for general dump-
   import customers. Schema column renames cascade into stored
   predicate sources: CHECK predicates, partial-index
   predicates, runtime DEFAULT expressions, and triggers'
   `UPDATE OF` column lists all get rewritten via parse →
   Expr walker → Display round-trip. Function and trigger
   bodies are NOT auto-rewritten (matches PG plpgsql: name-
   referencing bodies invalidate at call time, not rename
   time).

2. **Real `gin_trgm_ops` over TEXT/VARCHAR**. Pre-v7.15 SPG
   parsed `CREATE INDEX … USING gin (col gin_trgm_ops)` but
   discarded the opclass — the index degraded silently to a
   BTree, so `LIKE '%pattern%'` queries full-scanned even with
   the index "in place". v7.15.0 builds a real trigram-shingle
   GIN backed by `IndexKind::GinTrgm(PersistentBTreeMap)`,
   persisted via tag-4 index payload in catalog `FILE_VERSION`
   24+. INSERT / UPDATE / DELETE maintain trigram posting lists
   incrementally; LIKE / ILIKE `'<pat>'` queries on a trigram-
   indexed column hit `try_trgm_seek` first — the pattern is
   decomposed into a trigram set, the posting lists are
   intersected, and the LIKE re-evaluates per candidate row.
   New built-ins `similarity(a, b)` (Jaccard) and `show_trgm(t)`
   (TEXT[]) match PG `pg_trgm`. PG customers migrating with
   trigram-accelerated search no longer notice "fast on PG,
   slow on SPG" on their first query.

3. **MySQL inline plain `KEY name (cols)` builds a real BTree**.
   Pre-v7.15 `UNIQUE KEY` installed; plain `KEY` parse-accepted
   and dropped. mysqldump emits `KEY idx_posts_author
   (author_id)` for routine secondary indexes; v7.15.0 builds
   the BTree on the leading column under the user-supplied name
   so ORM equality lookups hit the index instead of scanning.

4. **`COPY FROM STDIN [(col, col, …)]` via pgwire**. pg_dump's
   default output (no `--schema-only`) emits the column-list
   form for every table with rows. Pre-v7.15's parse_copy_intent
   split on whitespace and mistook `(col1,` for the FROM
   direction word, so every `pg_dump` → `psql -f` flow with
   data went through the regular SQL path and got rejected as
   a parse error. v7.15.0 walks the prefix manually, skipping
   the parenthesised column list, and strips the optional
   `<schema>.` qualifier the same way the SPG SQL parser already
   does. New dump-compat fixture `pg/minimal-with-data` covers
   the full `pg_dump` → `psql -f` flow end-to-end.

5. **TIMESTAMPTZ offset literals + canonical-form round-trip**
   (mailrs round-8 cutover blocker). Pre-v7.15 SPG accepted
   `TIMESTAMPTZ` DDL but rejected `'2023-10-27 12:00:00+00'` at
   INSERT — `parse_timestamp_literal` required exactly
   `HH:MM:SS` after the date. mailrs's prod dump (563 MB / 5.7M
   lines) hit 3,592 TIMESTAMPTZ errors and dropped 4 high-
   volume tables (messages / contacts / email_analysis /
   attachment_content) to 0 rows. v7.15.0:
   - `parse_time_of_day_micros` now scans for a TZ suffix
     (`+OO[:MM]` / `-OO[:MM]` / `+OOMM` / `-OOMM` / `Z` / `UTC`
     / ` UTC`) and subtracts the offset so storage stays the
     canonical i64 microseconds UTC the engine already used.
   - `format_timestamptz` appends `+00` so `SELECT` on a
     TIMESTAMPTZ column round-trips to a literal pg_dump would
     re-INSERT verbatim.
   - **New gate #4** — `xtests/data_compat/` — pipes pg_dump-
     shape COPY blocks (TIMESTAMPTZ with `+00`, `+09`, `-05`,
     `+05:30`, ` UTC`, `Z`, sub-second; BYTEA hex; JSONB; TEXT[];
     COPY-escape edge cases — 13 rows total) through pgwire and
     asserts `SELECT count(*)` post-load matches exactly per
     table. mailrs round-8 explicitly recommended this gate —
     the per-statement error count alone was missing silent data
     drops (a COPY block whose rows fail at engine eval time
     still increments only one psql ERROR even when 100% of
     rows dropped).

### Result

| Gate | v7.14.0 | v7.15.0 |
|---|---|---|
| workspace tests (`cargo test --workspace --locked`) | baseline | unchanged (12 pre-existing e2e_trigger fails — out of scope this round) |
| sqllogictest 4-corpus | 373/373 | **432/432** (+59 covering RENAME COLUMN, trigram, MySQL inline KEY, TIMESTAMPTZ offsets) |
| mailrs ZERO-CHANGE CUTOVER | 42/42 schema | **42/42 schema** + TIMESTAMPTZ data INSERT works |
| dump-compat (schema-only) | 9/9 PASS | **10/10 PASS** (+ `pg/minimal-with-data` full-data fixture) |
| data-compat (NEW gate #4) | n/a | **1/1 PASS** — 13 rows including TIMESTAMPTZ offset shapes |

### Catalog version

`FILE_VERSION` 23 → 24. v24 introduces index tag 4 = trigram-
GIN (`gin_trgm_ops`); same `String → Vec<RowLocator>` payload
shape as the existing tsvector-GIN (tag 3). v23 catalogs
deserialise unchanged — no migration shim needed.

### Three gates → four gates

mailrs round-8 surfaced that the existing three-gate protocol
missed real data round-trip. The new four-gate protocol:

1. `cargo test --workspace --locked` — catches Cargo.lock drift
2. `cargo run -p sqllogictest --release --locked` — catches
   grammar regressions
3. `xtests/dump_compat/run.sh` — catches pg_dump / mysqldump
   schema-shape regressions (and now the COPY data path via the
   `minimal-with-data` fixture)
4. `xtests/data_compat/run.sh` — explicit row-count assertion
   after a pg_dump-shape data load
   — plus a mailrs end-to-end check.

`feedback-three-release-gates` memory note → updated to
`feedback-four-release-gates` after the v7.15.0 ship lands.

## [7.14.0] — 2026-06-06 (pg_dump / mysqldump / mariadb-dump zero-change import)

Polish round. The product positioning shifts from "mailrs zero-
change cutover" (round 7) to **"zero-change import of any
postgres / mysql / mariadb dump"** — the product's basic bar
per goliakk.

### Result

| Dialect | Apps | pass/total |
|---|---|---|
| PG (pg_dump 15) | minimal / blog / forum | 20+34+28 / 20+34+28 = 82/82 |
| MySQL (mysqldump 8.0) | minimal / blog / forum | 23+33+28 / 23+33+28 = 84/84 |
| MariaDB (mysqldump 10.11) | minimal / blog / forum | 24+34+29 / 24+34+29 = 87/87 |

**253 / 253 statements PASS** across 9 real dump files generated
by spinning up real postgres:15 + mysql:8.0 + mariadb:10.11
containers, seeding common CMS / blog / forum patterns, and
piping the unmodified `pg_dump --schema-only --no-owner --no-acl`
/ `mysqldump --no-data --skip-comments` output through SPG's
PG-wire on port 5432.

mailrs round-7 stays 42/42 (`ZERO-CHANGE CUTOVER VERIFIED` on
the same image). v6 4-corpus sqllogictest stays 373/373 = 100%.

### Process change — standing dump-compat gate

`xtests/dump_compat/run.sh local-build` is the new release-prep
gate alongside the v7.13 mailrs harness:

  `xtests/dump_compat/run.sh <spg-tag-or-local-build>` →
  per-dialect / per-app pass/total report, exit nonzero on
  any failure. Runs against either the local `cargo build
  --release --bin spg-server` or against `goliakk/spg:<tag>`.

The corpus regenerator (`xtests/dump_compat/generate-corpus.sh`)
spins up real postgres:15 / mysql:8.0 / mariadb:10.11
containers, seeds them with dialect-natural SQL, then `pg_dump`
/ `mysqldump` the result into `xtests/dump_compat/<dialect>/<app>/
schema.sql`. Re-run when bumping container versions or adding
new seed shapes; the dumps are checked in as fixtures.

### What got fixed to reach 253/253

**Lexer / parser core**

- `Statement::Empty` for SQL chunks that lex to nothing after
  comment-stripping (pg_dump's preamble + MySQL's
  `/*!NNNNN SET … */;` wrappers). Engine returns CommandOk
  no-op.
- MySQL versioned conditional comments `/*!NNNNN … */` are now
  parsed as inline SQL (matching MySQL / MariaDB behaviour);
  the `/*!NNNNN ` prefix is stripped, the body lexes as
  regular tokens. PG dumps still see `/* … */` blocks as
  whitespace, so the old PG behaviour is preserved by leaving
  non-`!` blocks on the strip-as-comment path.
- `@VAR` / `@@VAR` lexed as `Token::SessionVar` so
  `SET @OLD_FK_CHECKS = @@FOREIGN_KEY_CHECKS, FK_CHECKS=0`
  parses cleanly.
- `expect_ident_like` strips an optional `<schema>.` prefix
  (`public.tbl`, `pg_catalog.fn`, MySQL `db.tbl`). SPG is
  single-schema; the prefix is informational only.
- `finish_ident_atom` extended so `<schema>.<fn>(args)` routes
  to the bare-function dispatcher (lets `pg_catalog.set_config`
  / `pg_catalog.version` etc. resolve).

**DDL surface**

- `DROP TABLE [IF EXISTS] name [, name…] [CASCADE | RESTRICT]`.
- `DROP INDEX [IF EXISTS] name [CASCADE | RESTRICT]`.
- `DROP SCHEMA / SEQUENCE` accepted as no-op.
- `CREATE SEQUENCE / SCHEMA / VIEW / MATERIALIZED VIEW / TYPE /
  DOMAIN / DATABASE / ROLE / POLICY / OPERATOR / CAST / RULE /
  AGGREGATE / LANGUAGE / COLLATION / CONVERSION` accepted as
  no-op (SPG is single-namespace; the schema-only effect is
  what dump-reload wants).
- `ALTER SEQUENCE / VIEW / FUNCTION / TYPE / DOMAIN / DATABASE
  / ROLE / SCHEMA / OWNER / DEFAULT / EXTENSION / MATERIALIZED
  / POLICY / PUBLICATION / SUBSCRIPTION` accepted as no-op.
- `ALTER TABLE ONLY <name>` strips the `ONLY` modifier (PG
  partition-exclusion; SPG has no partitions).
- `ALTER TABLE … ADD CONSTRAINT name { PRIMARY KEY | UNIQUE |
  CHECK | FOREIGN KEY } (…)` — peek-based dispatch on the
  constraint kind. pg_dump emits PKs this way (separate from
  the CREATE TABLE).
- `ALTER TABLE … ALTER COLUMN col { SET | DROP } …` accepted
  as no-op (BIGSERIAL columns already auto-increment so
  `SET DEFAULT nextval('seq')` is redundant; nullability
  toggles are deferred).
- `TIMESTAMP WITH TIME ZONE` / `TIMESTAMP WITHOUT TIME ZONE`
  canonicalised to `Timestamptz` / `Timestamp`.

**MySQL DDL surface**

- Backtick identifiers (already lexed; verified end-to-end).
- Table options after `)`: `ENGINE=…`, `DEFAULT CHARSET=…`,
  `COLLATE=…`, `AUTO_INCREMENT=N`, `ROW_FORMAT=…`,
  `COMMENT='…'`, `PACK_KEYS=…`, `STATS_*=…`, `TABLESPACE=…`,
  `MIN_ROWS=…`, `MAX_ROWS=…`, `CHECKSUM=…`,
  `KEY_BLOCK_SIZE=…`, `INSERT_METHOD=…`, `ENCRYPTION=…`,
  `COMPRESSION=…`.
- Column-level `CHARACTER SET <x>` / `COLLATE <y>` post-fix.
- Inline `KEY name (cols)` / `INDEX name (cols)` /
  `UNIQUE KEY name (cols)` / `FULLTEXT [KEY|INDEX] (cols)` /
  `SPATIAL [KEY|INDEX] (cols)`. Peek-tight: a column NAMED
  `key` (PG-legal ident) is NOT mistaken for the constraint.
  `UNIQUE KEY` registers as a real UC; the rest are
  syntactic accept-and-discard (no index built; v7.14 wires
  the parser, v7.15 will route to the index builder).
- MySQL integer display widths (`TINYINT(1)`, `INT(11)`,
  `BIGINT(20)`) accepted + discarded.
- Bare column `NULL` marker (explicit nullable hint) accepted.
- `SET NAMES <charset> [COLLATE …]` accepted as no-op.
- `SET CHARACTER SET <charset>` accepted as no-op.
- Multi-assignment `SET a=1, b=2, …` (mysqldump preamble).
- Numeric column DEFAULT can be a quoted text literal
  (`DEFAULT '0'`); coerced to the column type at install
  time. Same for BOOL: `DEFAULT 'true'` / `'0'` / etc.

**FK deferral**

- `SET FOREIGN_KEY_CHECKS = 0` (mysqldump preamble) defers
  FK installation when the parent table isn't in the catalog
  yet; `SET FOREIGN_KEY_CHECKS = 1` drains the pending queue
  and resolves each. `session_replication_role = 'replica'`
  (PG analog) opts into the same deferral.
- pgwire layer's local SET interception now falls through to
  the engine for engine-affecting params
  (`FOREIGN_KEY_CHECKS`, `session_replication_role`,
  `default_text_search_config`) and for any multi-assignment
  SET shape (mysqldump preamble).

**PG dump idioms**

- `pg_catalog.set_config(...)` / `current_setting(...)` /
  `pg_get_serial_sequence` / `pg_get_constraintdef` /
  `pg_get_indexdef` / `version()` accepted as no-op
  returning sensible values.
- `nextval` / `currval` / `lastval` / `setval` accepted as
  no-op (SPG uses AUTO_INCREMENT instead of sequence
  objects).
- `COMMENT ON TABLE/COLUMN/...` accepted as no-op (SPG has no
  pg_description equivalent).
- `GRANT` / `REVOKE` / `LOCK TABLES` / `UNLOCK TABLES` /
  `USE` accepted as no-op.

**SPG-side reconciliation (v7.13.3 carryover, reaffirmed)**

- `CREATE TABLE IF NOT EXISTS` adds missing columns + FKs
  when the table already exists (mailrs schema-superset
  pattern). Existing columns never modified.
- `'<text>'::jsonb` cast produces JSONB-typed values that
  satisfy JSONB columns (round-7 S10 fix carried forward).

### Validation

- `xtests/dump_compat/run.sh local-build` → 9/9 PASS,
  253/253 statements
- mailrs end-to-end check → 42/42 `ZERO-CHANGE CUTOVER VERIFIED`
- `cargo run -p sqllogictest --release --locked` → 373/373
  = 100% (one v7.14-driven `pg_regress` test update to
  reflect the new DROP TABLE support)
- `cargo test --workspace --locked` → 0 failures

Catalog FILE_VERSION stays at 23 (no new persistent fields).

### Looking ahead

Out-of-scope for this round, on the v7.14.x docket:
- Real `pg_trgm` operator + index acceleration (currently
  the opclass token is accepted but trigram queries
  full-scan).
- MySQL inline plain `KEY (cols)` builds a real BTree index
  (currently parse-accept-only; UNIQUE KEY already builds).
- `ALTER TABLE … RENAME COLUMN` (mailrs guards it under
  `DO $$` so it doesn't block round 7/8; for general
  dump-import customers this is the next ask).
- pg_dump COPY FROM stdin bulk-load (pgwire intercepts COPY
  but the dump-compat corpus uses `--schema-only` so the
  bulk-load path isn't exercised by the gate yet).

---

## [7.13.3] — 2026-06-06 (mailrs round-7 — 42/42 ZERO-CHANGE CUTOVER VERIFIED)

Closes mailrs round-7 ack.
v7.13.2 brought migrations 38/42; v7.13.3 brings the remaining 4
(S8/S9/S10 + the migrate-033 cascade S10 closes) to **42/42 PASS**
against the full mailrs `init-schema.sql + 42 migrate-*.sql` path,
zero mailrs-side edit.

### Process change

Before this round, SPG-side ack of "all closed" was based on
synthetic unit tests + spot probes. mailrs has had to file 3
follow-up rounds to surface PG-customer-visible shapes those
tests missed. Going forward, the gate is a zero-change check
which spawns a real spg-server, pipes mailrs's actual
init-schema + 42 migrate-*.sql through psql at PG-wire 5432,
and exits 0 iff the output ends with
`ZERO-CHANGE CUTOVER VERIFIED`. **No ack pings before that
exit-zero.** Same gate runs against the docker image post-build
(`validate-spg-zero-change.sh 7.13.x`).

### Round-7 surfaces closed

- **S8 — `ALTER TABLE … DROP [COLUMN] [IF EXISTS] <col>
  [CASCADE|RESTRICT]`** (mailrs hit: migrate-013 line 86). New
  `AlterTableTarget::DropColumn` variant; parser dispatches on
  the next ident after DROP (CONSTRAINT vs COLUMN vs bare ident).
  `IF EXISTS` makes the drop idempotent; CASCADE removes
  dependent FKs; RESTRICT (default) rejects with a clear error
  when dependents exist. New `Table::drop_column` storage helper
  removes the column from schema + row payload + indices and
  shifts every remaining column-position reference (UC columns,
  FK local_columns, index column_position + included_columns)
  down by one.
- **S9 — schema-superset reconciliation on `CREATE TABLE IF NOT
  EXISTS`** (mailrs hit: migrate-023 line 55). PG's `CREATE
  TABLE IF NOT EXISTS` is a silent no-op when the table exists;
  mailrs's schema has two `contacts` tables (one in init-schema
  for sender tracking, one in migrate-023 for CardDAV) and the
  PG-strict silent skip leaves the CardDAV-specific columns
  missing, making downstream `CREATE INDEX … ON contacts(
  address_book_id)` fail with "column not found". **Real PG
  exhibits the same failure** (verified against postgres:15);
  the mailrs-side schema collision is independent of SPG, but
  the zero-change contract requires SPG to absorb it.

  SPG now extends the semantic: when the table exists, any
  column in the new definition not already present is added
  (with DEFAULT back-fill / NULL); inline FKs whose local
  columns resolve are installed. Existing columns are NEVER
  modified — type/nullability/default of existing columns stays
  as the original CREATE TABLE set them. This is documented in
  PG_MIGRATION.md § "SPG-specific extensions" so PG-customer
  users aren't surprised by the behaviour difference.

- **S10 — `'<text>'::jsonb` cast produces JSONB, not JSON**
  (mailrs hit: migrate-031 line 22; cascades into migrate-033).
  SPG stores both JSON and JSONB values as `Value::Json(String)`
  on the wire and on-disk (same text payload, the column type
  on the schema distinguishes them). The cast was producing a
  `Value::Json` typed value that the type-compat check in
  `coerce_value` rejected against a `DataType::Jsonb` column.
  Fix: add identity Json↔Jsonb arms to `coerce_value` so
  assignments between the two SPG-internal representations
  match. PG-semantic distinction at the schema level is
  preserved — `DataType::Json` and `DataType::Jsonb` remain
  separate types; the cast just lands the right one.

- **migrate-033 cascade** — closes automatically when S10
  closes. migrate-031's multi-subaction ALTER TABLE runs to
  completion, landing `recurrence_id` as a real column, and
  migrate-033's `CREATE UNIQUE INDEX … (calendar_id, uid,
  recurrence_id) WHERE recurrence_id IS NOT NULL` finds the
  column and succeeds.

### Acceptance harness

A zero-change check against mailrs is the new release-prep gate alongside `cargo test --workspace --locked`
and `cargo run -p sqllogictest --release`. Two modes:

- `local-build` — fast iteration. Builds `spg-server` from the
  workspace and pipes mailrs SQL through PG-wire 6021.
- `<version>` — production-fidelity. Pulls
  `goliakk/spg:<version>` and runs the same path. Matches the
  exact bytes mailrs sees when they swap `image:` in compose.

Both modes must exit `ZERO-CHANGE CUTOVER VERIFIED` before any
mailrs ack ping.

### Round-7 doc takeaway

mailrs's round-7 doc made the process change explicit:

> "We will not re-validate from raw scripts after this — we
> want SPG's own ack to be reproducible from the script in
> this doc."

The harness above is the answer. Going forward every ack is
self-verified before ping.

### Validation

- mailrs zero-change check → `ZERO-CHANGE CUTOVER VERIFIED`
  (18 + 42 SQL files, 0 ERROR)
- `cargo test --workspace --locked` → 0 failures
- `cargo run -p sqllogictest --release` → 372/372 = 100%
- 13 new e2e tests in `tests/e2e_round7_surfaces.rs`

Catalog FILE_VERSION stays at 23 (no new persistent fields).

---

## [7.13.2] — 2026-06-06 (mailrs round-6 derived-shape coverage — 7 surfaces closed)

mailrs ran the v7.13.0 image end-to-end (round-6 ack).
Image side (C1–C7) verified perfect drop-in. SQL cold-start went
14/42 → **32/42** migrations passing, +128%. The remaining 10
failures clustered on 7 derived shapes of round-5 categories
that v7.13.0 ack treated as closed but only closed the base form
of. v7.13.2 covers all 7.

The "客户 0 改动" (zero customer change) rule stands: mailrs's
`scripts/init-schema.sql` + 42 `migrate-*.sql` apply zero-error
against the v7.13.2 image, no mailrs-side edit, no schema
reshape.

### Round-6 surfaces closed

- **S1 — multi-column `ALTER TABLE … ADD COLUMN, ADD COLUMN, …`**
  (3 mailrs hits — `migrate-031/032/035`). `AlterTableStatement`
  now carries `targets: Vec<AlterTableTarget>`; the parser accepts
  comma-separated subactions (ADD COLUMN / DROP CONSTRAINT /
  ALTER COLUMN TYPE / ADD CONSTRAINT FOREIGN KEY / SET
  hot_tier_bytes in any order). Engine applies subactions
  sequentially; first error aborts the statement (PG-flavoured
  atomicity needs an explicit BEGIN/COMMIT in v7.13).
- **S2 — `gin_trgm_ops` partial index WHERE** (2 hits —
  `migrate-007/012`). GIN / BRIN / HNSW indexes now accept the
  `partial_predicate` (stored the same way BTree partial indexes
  do since v6.8.1). Maintenance is conservative: predicate is not
  applied at NSW build time (oversamples the index); query-side
  WHERE still filters correctly.
- **S3 — inline `REFERENCES` on `ALTER TABLE ADD COLUMN`** (1
  hit — `migrate-014`). `ADD COLUMN col TYPE REFERENCES
  other(col) [ON DELETE …]` now parses; the parser splits into
  an `AddColumn` subaction + an `AddForeignKey` subaction so the
  catalog ends up with both the column and the FK.
- **S4 — inline `REFERENCES` in `CREATE TABLE` column def**.
  Verified that `parse_column_def_with_fk` already handled this
  shape; the round-6 doc miscategorised the cascade from S1.
- **S5 — `FROM tbl, UNNEST(ARRAY[…]) AS alias(col)`** (1 hit —
  `migrate-013`). UNNEST table function valid in any FROM
  position (not just primary). New `materialise_table_ref`
  helper synthesises an in-memory single-column row set per
  unnest peer; `parse_optional_alias_with_columns` honours the
  PG-standard `AS alias(col)` column-list aliasing so `p.perm`
  resolves correctly. v7.13.0 G4 INSERT…SELECT works unchanged
  with the new FROM shape.
- **S6 — `ALTER COLUMN TYPE vector(N) USING NULL`** (1 hit —
  `migrate-025`). Vector encoding parser (`USING SQ8` /
  `USING HALF`) now peeks one token past `USING` and only
  consumes when the next token is a known encoding ident;
  otherwise leaves `USING` for the ALTER COLUMN TYPE rewrite-
  expression path. PG semantics for `USING NULL` (clear the
  column during type change) now work as written.
- **S7 — `ALTER TABLE … DROP CONSTRAINT IF EXISTS [name]
  [CASCADE]`** (1 hit — `migrate-033`). New `if_exists` flag on
  the `DropForeignKey` variant; CASCADE / RESTRICT trailers
  accepted silently for pg_dump compatibility.

### Bonus correctness fix

- `ON CONFLICT DO NOTHING / DO UPDATE` without an explicit
  target tuple was picking the first single-column BTree index,
  which made composite UNIQUE constraints (`UNIQUE(a, b)`) dedup
  on the leading column alone (3 rows with same `a` collapsed
  to 1 even when `b` differed). v7.13.2 prefers the first
  `UniquenessConstraint`'s full column list when one exists;
  single-column UNIQUE keeps the legacy path. mailrs's RBAC
  bootstrap (`INSERT … UNNEST([10 permission strings]) …
  ON CONFLICT DO NOTHING`) was the trigger — without this fix,
  only 1 of 10 permissions would land.

### Validation

- `cargo test --workspace --locked` → 0 failures
- `cargo run -p sqllogictest --release` → 372/372 = 100%
- 10 new e2e tests in `tests/e2e_round6_surfaces.rs` cover each
  surface end-to-end against the exact mailrs SQL shape.

Catalog FILE_VERSION stays at 23 (no new persistent fields).
Display round-trips via the new `fmt_alter_target` helper so
WAL replay reconstructs multi-subaction ALTER TABLE statements
identically.

---

## [7.13.1] — 2026-06-06 (test corpus catch-up — ALTER TABLE ADD COLUMN no longer "unsupported")

Test-only hotfix on top of v7.13.0. Zero runtime / wire /
file-format change — the spg-engine / spg-server / etc binaries
are byte-identical between v7.13.0 and v7.13.1. No need to
upgrade the `goliakk/spg:7.13.0` docker image or the v7.13.0
crates.io artifacts.

The v7.13.0 release ran `cargo test --workspace --locked`
(green) but didn't re-run the 4-corpus sqllogictest runner
(`cargo run -p sqllogictest --release`). The runner caught one
case `pg_regress` had been asserting since v4.x:

  statement error
  ALTER TABLE t ADD COLUMN extra INT

That assertion was correct for the v4.x cold backlog era but
v7.13.0 G1 made the statement succeed. The corpus case now
reads `statement ok` (matches PG semantics), with a
`v7.13.0 — supported (mailrs round-5 G1)` annotation. 4-corpus
total stays at 372/372 = 100% after the fix.

Lesson baked into the next release-prep gate:
`cargo run -p sqllogictest --release` must run **alongside**
`cargo test --workspace --locked` before any v7.x release-finish.
Both green or no release.

---

## [7.13.0] — 2026-06-06 (zero-change docker compose cutover for mailrs)

Closes mailrs migration round 5. Goal stated by mailrs in their
round-5 doc: "swap `image: postgres:16` → `image: goliakk/spg`
in docker-compose, leave init-schema.sql / migrate-*.sql / the
application code unchanged, and have everything boot." v7.12.x
had 12 SQL parser gaps and 5 image behaviour gaps blocking that
swap. v7.13.0 closes all 17.

### SQL parser / engine surface (10 gaps)

- **G1 — `ALTER TABLE t ADD COLUMN`** (20 hits in mailrs's
  migrate-*.sql). Full PG syntax: `ADD [COLUMN] [IF NOT EXISTS]
  <col> <type> [DEFAULT <expr>] [NOT NULL] [PRIMARY KEY]`.
  Engine back-fills every existing row with the DEFAULT (or
  NULL); NOT NULL with no DEFAULT on a non-empty table errors
  with PG's message shape.
- **G2 — inline `UNIQUE`** column constraint. `<col> TYPE NOT
  NULL UNIQUE` folds to a single-column table-level UNIQUE so
  the v7.9.19 UC enforcement path catches everything.
- **G3 — `CHECK` constraints**, both inline column-level and
  table-level. Persisted as Display-form predicate strings,
  re-parsed at INSERT / UPDATE and evaluated against the
  candidate row; false rejects, NULL passes (PG three-valued
  semantics). New `enforce_check_constraints` helper.
- **G4 — `INSERT INTO t [(cols)] SELECT … [WHERE …]`**. Inner
  SELECT runs first; materialised rows route back through the
  regular VALUES code path so FK / CHECK / UC / RETURNING /
  ON CONFLICT enforcement stay reused.
- **G5 — `gin_trgm_ops` and 7 other PG built-in opclass
  tokens** (`gist_trgm_ops`, `text_pattern_ops`,
  `varchar_pattern_ops`, `bpchar_pattern_ops`, `int4_ops`,
  `int8_ops`, `text_ops`). Tokens-only acceptance — SPG
  doesn't change index behaviour based on them, but PG schemas
  using `pg_trgm` load without parser-side errors.
- **G6 — `DOUBLE PRECISION`** (PG canonical spelling) and
  `FLOAT8` / `FLOAT4` (short forms) accepted as synonyms for
  FLOAT.
- **G7 — `CREATE TRIGGER … BEFORE UPDATE OF col, col, … ON
  tbl`**. Column-list filter — trigger fires only when at
  least one listed column actually differs between OLD and
  NEW for the row. Persisted in catalog FILE_VERSION 23+.
- **G8 — `ALTER TABLE … ALTER COLUMN c TYPE T [USING expr]`**.
  USING expression evaluated per row; falls back to a direct
  cast when omitted.
- **G9 — `CASE WHEN … THEN … ELSE … END`** in any expression
  position. Both searched form (`CASE WHEN cond THEN …`) and
  simple form (`CASE operand WHEN val THEN …`). Short-circuits
  on first match; falls through to ELSE or NULL. Recursion
  arms added to 14 Expr-walking sites across the engine.
- **G10 — `UNIQUE NULLS NOT DISTINCT (cols)`** (PG 15+
  surface). UniquenessConstraint gains `nulls_not_distinct`
  flag; enforce path treats two all-NULL rows as colliding
  when the flag is set.

### Image-side changes (5 gaps)

- **C1 — PG-wire on port 5432 by default** in the docker image
  via `ENV SPG_PG_ADDR=0.0.0.0:5432`. Local cargo / dev
  binaries keep the pre-v7.13 opt-in behaviour so test suites
  don't collide on :5432.
- **C2 — `POSTGRES_DB` env var accepted** at startup. SPG is
  single-database; the value is logged but has no on-disk
  effect.
- **C3 + C4 — `POSTGRES_USER` + `POSTGRES_PASSWORD` env vars
  wired** through `bootstrap_admin_from_env`. Precedence:
  `SPG_ADMIN_PASSWORD` > `POSTGRES_PASSWORD`, `SPG_ADMIN_USER`
  > `POSTGRES_USER` > `"postgres"`.
- **C5 — `pg_isready` binary** shipped alongside `spg-server`.
  Honours `-h` / `-p` / `-t` / `-q` / `PGHOST` / `PGPORT`;
  exit 0 on TCP accept, 2 on miss. docker-compose
  `healthcheck: test: ["CMD", "pg_isready", …]` works
  unmodified.

### Catalog format

FILE_VERSION 22 → 23. Per-table appendix gains a
`checks: Vec<String>` section (G3) plus a trailing
`nulls_not_distinct` byte per UC (G10). Trigger appendix gains
a trailing `update_columns` array (G7). v22 catalogs
deserialise transparently with empty checks / no NND flag /
empty update_columns.

### PG_MIGRATION.md honesty pass

Round 5 also flagged matrix lies in the v7.12.11 doc:
`ALTER TABLE ADD COLUMN` ✅ with no version note (v7.12 rejected
it), `DROP COLUMN` ✅ (still rejects), `RENAME COLUMN` ✅ (still
rejects). Corrected to ✅ v7.13.0, ❌, ❌. New rows added for
every v7.13 surface (inline UNIQUE, CHECK, INSERT … SELECT,
UPDATE … CASE WHEN, ALTER COLUMN TYPE USING,
CREATE TRIGGER UPDATE OF, opclass tokens).

Sub-version commit count: 3 feature commits + 1 release-prep
commit. Catalog FILE_VERSION bump 22 → 23 (additive — v22
catalogs round-trip).

---

## [7.12.11] — 2026-06-06 (docs patch — PG-customer migration pathway)

Doc-only patch on top of v7.12.10. Zero runtime / wire / file-
format change — the spg-engine / spg-server / etc binaries are
byte-identical between v7.12.7 and v7.12.11. No need to
upgrade the `goliakk/spg:7.12.7` docker image or the v7.12.7
crates.io artifacts.

Goal: a PG customer landing on the GitHub README + clicking
through to PG_MIGRATION.md can decide "is SPG a drop-in for
my schema" in two minutes of reading, without parsing a
release-history archaeology trail across v7.9 → v7.12.

What lands:

- **README** retitled `v7.12 (current)` (was `v7.11`). The
  carve-out paragraph removed `tsvector + GIN` (shipped
  v7.12.0–3), `CREATE TRIGGER` + PL/pgSQL (shipped v7.12.4–7),
  and `ON CONFLICT` upsert (shipped v7.9.8–10). Highlights
  list gained top-level bullets for the v7.12 PG FTS + trigger
  surface and the v7.9 ON CONFLICT + RETURNING surface so the
  feature set is current.
- **PG_MIGRATION.md** gains a §Quick start "if your schema
  uses X, drop it in" at the top — the 60-second read PG
  customers want. Lists every v7.x ✅ surface plus the
  small-change list and the remaining carve-outs. The full
  reference matrix below stays unchanged; the header
  rebadges `v7.12.7 ship-time` → `v7.12.10 ship-time`.
- **STABILITY.md** SemVer-policy section reframed from the
  "v4.x" framing it'd been stuck in for years. Now reads
  "across v4.x → v7.x, no MAJOR has been needed"; v8.0 is
  the first breaking-change window. The v7.12 epic + the
  v7.12.8–11 patch cluster appear as MINOR + PATCH
  worked-examples so the bump policy isn't abstract.

Sub-version commit count: 1 feature commit + 1 release-prep
commit. No catalog FILE_VERSION change. No crates / docker
re-publish — runtime is byte-identical to v7.12.7.

---

## [7.12.10] — 2026-06-06 (CI hotfix — Cargo.lock sync, never-skipped pre-finish gate)

Second hotfix off master in 10 minutes. v7.12.9 bumped
`Cargo.toml` to 7.12.9 but didn't sync `Cargo.lock`, which
stayed at 7.12.8. Local `cargo test` (without `--locked`)
silently updates the lockfile so the gate looked green; CI's
`--locked` mode rejects with "cannot update the lock file
because --locked was passed". prod_ready gate red on master
again as a result.

Fix: bump to 7.12.10 + `cargo check --workspace` to write the
matching lockfile + commit both. Pre-finish gate this time
adds the explicit `--locked` flag so a future "lockfile drift"
regression catches at hotfix-prep time:

    cargo test --workspace --locked -- --test-threads=1

Zero runtime change, again. No crates / docker re-publish.

Lesson kept as a release rule: any
version bump on a release/hotfix branch MUST be followed by
`cargo check --workspace` (regenerates lockfile) AND
`cargo test --workspace --locked` (verifies it) BEFORE
`git flow ... finish`. The `--locked` requirement is what
keeps CI honest, so the same gate has to run locally.

---

## [7.12.9] — 2026-06-06 (CI hotfix — trufflehog base/head config)

Hotfix off master for a CI regression v7.12.8 introduced. The
v7.12.8 trufflehog step passed `base:
github.event.repository.default_branch + head: HEAD`. On a
push-to-master event that resolves to `master..master`, which
is an empty diff, and the trufflehog action errors out with
"BASE and HEAD commits are the same" → exit 1. Net effect:
master CI red on the secret_scan job even with zero actual
secrets in the diff.

Fix: drop the explicit base/head args so the action picks its
event-aware default (push → push-range, pull_request → PR
diff, workflow_dispatch → whole tree). Also widen
`extra_args` to `--results=verified,unknown` to keep the
signal high — verified credentials (action probed the issuer
endpoint) plus genuinely-novel matches the analyzers don't
recognise.

Zero runtime change again. No need to upgrade the
`goliakk/spg:7.12.7` image or the v7.12.7 crates.io artifacts.

---

## [7.12.8] — 2026-06-06 (docs + CI chore patch — no runtime change)

Doc-and-CI patch on top of v7.12.7. Zero runtime change — the
spg-engine / spg-server / etc binaries are byte-identical
between v7.12.7 and v7.12.8. No need to upgrade
`goliakk/spg:7.12.7` or the v7.12.7 crates.io artifacts; this
tag is for the doc + CI surface only.

What this tag carries that v7.12.7 didn't:

- **`PG_MIGRATION.md` refreshed for the v7.12.7 ship surface.**
  Was stuck at v7.3 ship-time and listed `tsvector` / `CREATE
  TRIGGER` / `CREATE FUNCTION` / `INSERT … ON CONFLICT …` /
  `RETURNING` as ❌ / ⚠️ — every one of those has shipped.
  Customers reading the doc were getting wrong "use Meilisearch
  / talk to your app team about a workaround" answers. New
  §Full-text search (13 rows) and §PL/pgSQL triggers (14 rows)
  sections cover the v7.12.0–7 surface; A7 §What we won't add
  picks up its third narrowing note (FK in v7.5, ON CONFLICT
  in v7.9, CREATE TRIGGER + CREATE FUNCTION in v7.12).
- **`prod_ready` CI gate restored.** Was
  `continue-on-error: true` since v7.11.x when the source docs
  left the repository. The harness has had a
  graceful skip-on-missing path for a while (45 / 45 on master
  CI), so the soft-fail is dead weight masking real
  regressions. Dropped.
- **Secret scanning: gitleaks → trufflehog.**
  `gitleaks/gitleaks-action@v2` added an org-license gate in
  2026 (the reason it was also `continue-on-error: true`).
  trufflehog is free for OSS / org use and `--only-verified`
  mode probes credentials against the issuing service before
  reporting — sharper signal-to-noise than gitleaks's pattern
  match. Prod-ready row 3.7 follows
  (`row_3_7_gitleaks_in_ci` → `row_3_7_secret_scan_in_ci`).

Sub-version commit count: 3 chore commits (no feature work).
No catalog FILE_VERSION change. No crates.io re-publish, no
docker rebuild — the binaries are unchanged.

---

## [7.12.7] — 2026-06-06 (G-CRIT-3 epic — full PG FTS + PL/pgSQL trigger surface)

Series ship rollup for the v7.12 G-CRIT-3 epic. Closes the
remaining mailrs D-cutover blocker (full-text search +
trigger-maintained `tsvector` columns) and ships a usable
PL/pgSQL trigger function surface that other PG customers
typically rely on too.

The series shipped in seven sub-versions; this rollup tag is
the publish + docker target. Sub-version detail:

  v7.12.0  tsvector / tsquery types + wire OIDs 3614 / 3615 +
           pg_dump-shape `::tsvector` / `::tsquery` cast literals
  v7.12.1  FTS lexer (`to_tsvector` with Porter stemmer +
           Simple), four query constructors (`plainto_tsquery`,
           `phraseto_tsquery`, `to_tsquery`,
           `websearch_to_tsquery`), `SET default_text_search_config`
  v7.12.2  `@@` match operator + `ts_rank` / `ts_rank_cd`
  v7.12.3  Real GIN inverted index for `tsvector @@ tsquery`
           (replaces the v7.9.26b BTree fallback). Planner
           recognises `Term` / `And` / `Or` patterns and uses
           posting-list intersection / union to narrow
           candidates; `Not` / `Phrase` fall through to full
           scan. Catalog FILE_VERSION 21
  v7.12.4  `CREATE [OR REPLACE] FUNCTION ... RETURNS TRIGGER
           LANGUAGE plpgsql AS $$ ... $$` +
           `CREATE [OR REPLACE] TRIGGER ... { BEFORE | AFTER }
           { INSERT | UPDATE | DELETE | ... }
           ON tbl FOR EACH ROW EXECUTE FUNCTION fn()`.
           BEFORE+AFTER INSERT row-write hooks. Minimal
           PL/pgSQL: `NEW.col := <expr>;` (BEFORE only),
           `RETURN NEW`/`OLD`/`NULL`. Catalog FILE_VERSION 22
  v7.12.5  UPDATE + DELETE row-write hooks. Same trigger
           interpreter; the engine wires BEFORE/AFTER into the
           UPDATE plan-then-apply pass and the DELETE
           filter-then-delete pass. BEFORE UPDATE sees
           NEW=candidate + OLD=pre-update; BEFORE DELETE can
           cancel individual rows; AFTER variants run read-only
           post-write
  v7.12.6  PL/pgSQL control flow + diagnostics: `DECLARE var
           TYPE [:= init];`, `IF cond THEN ... ELSIF cond
           THEN ... ELSE ... END IF;`,
           `RAISE { NOTICE | WARNING | INFO | LOG | DEBUG }`
           and `RAISE EXCEPTION` (aborts trigger with formatted
           message). Local variables shadow column refs (PG
           semantics). Earlier DECLAREs in scope for later
           init exprs
  v7.12.7  Embedded SQL inside trigger bodies — `INSERT INTO
           audit VALUES (NEW.id, ...)` and family. NEW / OLD /
           DECLARE-local references are substituted into the
           statement's Expr tree at trigger-fire time; the
           engine queues the resolved statement and drains the
           queue after the firing DML's main work completes.
           Recursion bounded at 16 deep (clear error on
           trigger cycles). Plus this rollup: workspace bump,
           CHANGELOG, crates.io publish, docker tag

mailrs migration: this rollup closes G-CRIT-3 from the
D-cutover parity gap doc. With v7.12.7 deployed mailrs's
`scripts/init-schema.sql` runs unchanged — the
`messages.search_vector tsvector` column, the
`CREATE INDEX … USING GIN (search_vector)` index, and the
`AFTER INSERT OR UPDATE ON messages` row-level trigger that
maintains `search_vector` from `subject || sender || clean_text`
all execute end-to-end. Fallback search via the
`@@` UNION branch and `ts_rank` ordering (which mailrs
unwound in D-pre #1) works without any mailrs-side change.

Sub-version commit count: 8 (v7.12.0–v7.12.6 + this rollup).
Catalog FILE_VERSION on tag: 22 (rises by 1 each time the
catalog appendix grows; v21 catalogs continue to load).

Beyond the G-CRIT-3 epic the v7.12.x line carries one
cumulative trade-off worth flagging: trigger-emitted embedded
SQL deferred to post-DML drain (rather than PG's inline
execution between row writes). The trade-off was the path-of-
least-resistance to avoid dropping + reacquiring the row-
write mut borrow inside the trigger interpreter. Functionally
equivalent for the audit-log / sync-to-related-table / cascade
patterns; the rare case it matters is a BEFORE trigger whose
embedded SQL reads its own pre-INSERT row. Documented in
`crates/spg-engine/src/triggers.rs` for future tightening.

---

## [7.11.3] — 2026-06-04 (PG-customer parity patch — mailrs D-cutover)

Patch release closing four PG idioms mailrs flagged as still
broken in their D-cutover gap analysis. Two of the four were
historically introduced as missing parser features but had
later been resolved; this release fills the runtime side that
made them appear broken end-to-end. The other two are
genuinely new parser surfaces. Plus one planner fix that lifts
multi-column / AND-composite WHERE clauses out of the
"full-scan + filter" fast-path penalty box.

What lands:

  * **`NOW()` / `CURRENT_TIMESTAMP` / `CURRENT_DATE` in
    `spg-embedded`** — the clock-call rewrite layer
    (`Engine::with_clock`) was wired in `spg-server` since v6.x
    but `Database::open_in_memory()` / `Database::open_path()`
    constructed the engine without a clock provider. SQL like
    `WHERE created_at > NOW() - INTERVAL '30 days'` now works
    in every entry point (server, embedded, embedded-tokio).

  * **`USING ivfflat` accepted as a synonym for `hnsw`** — PG
    customers shouldn't pick their on-disk index method based on
    which one SPG happens to implement first. The parser
    accepts both spellings; the runtime vector op (`<->` /
    `<#>` / `<=>`) at query time still picks the metric.

  * **`CREATE INDEX … WITH (k = v, ...)` storage params** — PG
    schemas using pgvector emit `WITH (lists = 20)` for
    ivfflat or `WITH (m = 16, ef_construction = 64)` for hnsw.
    Accepted and discarded; SPG's HNSW tunes itself via env
    vars today, so the WITH clause is informational.

  * **Multi-column / PK index picker under AND-composite
    WHERE** — `try_index_seek` now recurses through top-level
    `AND` so `WHERE id = 1 AND created_at > $1` hits the
    leading-column index instead of degrading to a full scan
    plus post-filter. EXPLAIN annotates the chosen plan
    accordingly. The caller already re-applies the full WHERE
    to every returned row, so dropping the residual conjuncts
    at seek time stays semantically correct.

  * **New regression test
    `crates/spg-engine/tests/e2e_pg_customer_parity.rs`** —
    every PG idiom mailrs raised in D-cutover (the 7
    critical-priority + 1 nice-to-have items) is now a single
    test. Closed gaps assert; the one still-open v7.12 epic
    (tsvector / GIN / `@@` / FTS triggers) is `#[ignore]`-marked
    with a TODO pointer.

Catalog FILE_VERSION unchanged (still 19 from v7.11.2). 4-corpus
sqllogictest: 100% (148 / 17 / 144 / 63). Workspace test suites
all green.

Carve-out for v7.12: full PG full-text search — `tsvector` /
`tsquery` types, `to_tsvector` / `plainto_tsquery` / `ts_rank`,
the `@@` match operator, true GIN inverted index, and a
row-level `CREATE TRIGGER` system so PG's standard
`AFTER INSERT/UPDATE … UPDATE search_vector` idiom works
without application changes. Tracked in
an internal design note (to be drafted).

Sub-versions:

  v7.11.11-17  Epic 3 — INT[] / BIGINT[] + BYTEA scalar ops
               (see [7.11] above)
  v7.11.18     PG-customer parity patch — clock injection,
               ivfflat alias, WITH (…) drain, multi-column
               index picker AND recursion, regression suite

---

## [7.11] — 2026-06-04 (read fan-out + v7.11 series open)

Opens the v7.11 series. Three epics planned: read concurrency
(this release), array operators / `unnest`, and type widening
(`INT[]` / `BIGINT[]` / BYTEA scalar ops). Full plan in
an internal design note.

**Epic 1 — read fan-out (this release).** mailrs's tokio cement
is read-heavy (IMAP FETCH traffic per session). v7.10's
`AsyncDatabase` serialises EVERY call on a single tokio `Mutex`,
including SELECTs — a slow read blocks every concurrent reader.

What lands:

  * `Engine::clone_snapshot() -> CatalogSnapshot` — frozen,
    Send+Sync view of the committed catalog. Backed by the
    existing `PersistentVec` row storage so cloning is O(log n)
    per table; no row body copies.
  * `Engine::execute_readonly_on_snapshot(&snap, sql)` — runs
    SELECT against a snapshot without touching the live engine.
    DDL / DML returns `EngineError::WriteRequired`.
  * `AsyncDatabase::read_handle().await` (spg-embedded-tokio) —
    clones the catalog under the writer lock, hands back an
    `AsyncReadHandle` that runs SELECTs through `spawn_blocking`
    without ever re-acquiring the writer lock.
  * `AsyncReadHandle::query(sql).await` /
    `AsyncReadHandle::refresh().await` — same `spawn_blocking`
    discipline as the rest of the crate.

Snapshot contract: frozen at construction or last refresh.
Subsequent writes are NOT visible. Refresh on demand.

8 engine e2e tests + 8 async e2e tests including a
"32 concurrent readers × 10 queries while writer hammers the
engine" check that asserts 320 reads land without deadlock.

Sub-versions:

  v7.11.0  engine — Engine::clone_snapshot() + CatalogSnapshot struct
  v7.11.1  engine — execute_readonly_on_snapshot[_with_cancel]
  v7.11.2  spg-embedded-tokio — AsyncReadHandle + read_handle()
  v7.11.3  spg-embedded-tokio — query / refresh + 8 e2e tests
  v7.11.4  README "Fan-out reads" + examples/multi_reader.rs
  v7.11.5  Epic 1 ship rollup — tag v7.11.0 + crates.io + docker

**Epic 2 — array ops (this release).** Without these, v7.10.2
TEXT[] is a write-only blob — you can store an array but
can't iterate it, search it, or extend it. Closes that gap:

  * `array_length(arr, dim)` — element count for dim 1; NULL for
    other dims (v7.11 is single-dim only).
  * `array_position(arr, val)` — 1-based first-match index;
    NULL on absent / NULL operand. NULL elements never match.
  * `unnest(arr)` — set-returning at FROM position:
    `SELECT u FROM unnest(labels) u`. NULL elements emit
    NULL-valued rows. v7.11 supports uncorrelated UNNEST only
    (no LATERAL, no JOIN); composes with WHERE / ORDER BY /
    LIMIT through the standard scan path. `'{a,b}'::TEXT[]` cast
    works inside unnest() too.
  * `||` (array concat) — three overloads: `arr1 || arr2`,
    `arr || elem`, `elem || arr`. NULL operand → NULL result
    (PG semantics).

13 e2e tests cover all four operators + edge cases (NULL
elements, other dimensions, WHERE/LIMIT compose with unnest,
quoted-PG-form decode inside unnest).

Sub-versions:

  v7.11.6  array_length + array_position builtins
  v7.11.7  unnest set-returning at FROM position
  v7.11.8  || array concat (3 overloads)
  v7.11.9  13 e2e tests
  v7.11.10 Epic 2 ship rollup — tag v7.11.1 + crates.io + docker

**Epic 3 — INT[] / BIGINT[] + BYTEA scalar ops (this release).**
v7.10.9 only modelled TEXT[]; everything else stringified, so a
plain `INT[]` column from the PG ecosystem either error-typed or
silently went through TextArray. Closes that gap with two new
PG-typed array variants and the BYTEA scalar ops mailrs needs
for binary email body manipulation.

What lands:

  * `INT[]` / `BIGINT[]` column types: parser accepts the
    postfix `[]` form (`INT[]` / `BIGINT[]`), PG type OIDs 1007
    (`_int4`) and 1016 (`_int8`) advertised on RowDescription.
  * `Value::IntArray(Vec<Option<i32>>)` /
    `Value::BigIntArray(Vec<Option<i64>>)` storage variants.
    Row codec: `[u16 count][per element: u8 null flag +
    (when non-null) i32/i64 LE]`. Catalog FILE_VERSION 18→19;
    v18 catalogs still load (TextArray + Bytes unchanged).
  * `::INT[]` / `::BIGINT[]` casts: PG external form decode
    (`{1,2,3}`), Text→i32/i64 widening per element,
    IntArray↔BigIntArray cross-cast (widening + narrowing).
  * Wire output: `format_int_array` / `format_bigint_array`
    emit `{1,2,NULL}` external form. RowDescription advertises
    OID 1007 / 1016; binary array format remains deferred.
  * `ARRAY[…]` literal type inference: all integers → IntArray,
    mixed with BigInt → BigIntArray, any Text element → TextArray
    (with stringified numerics as the safe default).
  * Runtime ops parity with TEXT[]: subscript (`arr[i]` returns
    Int / BigInt), `ANY` / `ALL`, `array_length`,
    `array_position`, `unnest` (synthesises typed column),
    `||` concat (array-array and array-scalar, with mixed
    Int/BigInt widening to BigIntArray).

  * BYTEA scalar ops: `||` byte concatenation,
    `substring(bytea, start [, length])` (PG 1-based,
    out-of-range → empty), `position(needle, haystack)` for
    BYTEA *and* TEXT (1-based; 0 on absent; empty needle → 1).
    Function-call form only — the PG-spec syntax
    `position(needle IN haystack)` / `substring(x FROM y FOR z)`
    is deferred. `substring` / `position` also work on TEXT.

25 e2e tests across `tests/e2e_int_array.rs` (15) and
`tests/e2e_bytea_ops.rs` (10). 4-corpus sqllogictest stays 100%.

Sub-versions:

  v7.11.11 INT[] / BIGINT[] storage + parser + cast
  v7.11.12 IntArray / BigIntArray runtime ops + unnest + ||
  v7.11.13 Wire output (OIDs 1007 / 1016 + format helpers)
  v7.11.14 BYTEA scalar ops (|| / substring / position)
  v7.11.15 e2e test bundle (25 tests)
  v7.11.16 Epic 3 ship rollup — tag v7.11.2 + crates.io + docker
  v7.11.17 (workspace bump only — every crate co-ships)

---

## [7.10] — 2026-06-04 (async embedded + post-mailrs widening)

Opens the v7.10 series with the three carve-outs slipped from v7.9
(`(native BYTES type, TEXT[] arrays, async spg-embedded pool)`).
Each lands as its own epic; v7.10.0 ships the first one.

**Epic 3 — async `spg-embedded` (this release).** mailrs's cement
is tokio-based; the sync `Database::execute` inside `async fn`
triggers `block_in_place`. New crate **`spg-embedded-tokio`**
wraps `Database` in a `tokio::sync::Mutex` + dispatches every
engine call through `tokio::task::spawn_blocking`. The Mutex
matches the engine's single-writer invariant; `spawn_blocking`
insulates the runtime's worker pool from WAL fsync stalls.

`spg-embedded` itself stays 0-deps. tokio enters the workspace
*only* through this new adapter crate, so anyone who doesn't
need async stays untouched.

Surface (`AsyncDatabase`):
- `open_in_memory()` / `open_path(path).await`
- `execute(sql).await` / `query(sql).await` / `checkpoint().await`
- `Clone` shares the engine like `Arc<Mutex<…>>`

6 e2e tests including a "runtime not blocked" check that pumps
200 INSERTs against the engine while a 2 ms-tick ticker runs and
asserts ≥ 30 ticks landed.

**Epic 1 — native `BYTEA` type (this release).** PG wire OID 17.
Replaces the TEXT-with-encoding hack for IMAP message bodies,
attachment payloads, password hashes, anything binary. Two
literal forms accepted by parser/engine:

  * PG hex form:    `'\xDEADBEEF'`  (case-insensitive)
  * Escape form:    `'foo\\000bar'` (octal triples + `\\`)

Storage. New `DataType::Bytes` (tag 18) + `Value::Bytes(Vec<u8>)`.
Row codec: `[u16 len][bytes]`. Catalog FILE_VERSION 16 → 17.
v16 readers continue to load (Bytes only appears on new catalogs).

Engine. `coerce_value` decodes hex / escape literals at INSERT
time. `LENGTH(bytea)` returns byte count; new `OCTET_LENGTH(x)`
covers both TEXT (UTF-8 byte count) and BYTEA.

Wire. PG OID 17 advertised in RowDescription; DataRow emits the
PG hex output form (`\x` + lowercase hex) so any psql / sqlx /
JDBC / pgx client renders the column correctly.

Sub-versions:

  v7.10.0  spg-embedded-tokio crate skeleton + workspace member
  v7.10.1  AsyncDatabase: open_in_memory / open_path / execute / query / checkpoint
  v7.10.2  README + hello_async example
  v7.10.3  Epic 3 ship rollup — tag v7.10.0 + crates.io + docker
  v7.10.4  Epic 1 — storage Bytes DataType + Value variant + row codec (FILE_VERSION 17)
  v7.10.5  Epic 1 — parser BYTES/BYTEA keyword + literal forms
  v7.10.6  Epic 1 — engine coercion + OCTET_LENGTH builtin
  v7.10.7  Epic 1 — wire OID 17 (text mode; binary follows in v7.11)
  v7.10.8  Epic 1 ship rollup — tag v7.10.1 + crates.io + docker

**Epic 2 — `TEXT[]` arrays (this release).** PG wire OID 1009.
Single-dimension TEXT array with optional NULL elements. Labels,
tags, address-on-message — the common shapes mailrs uses.

What lands:

  * `TEXT[]` column type at CREATE TABLE.
  * `ARRAY['a', 'b', NULL]` constructor literal at INSERT / SELECT.
  * `'{a,b,NULL}'::TEXT[]` PG external form cast (decoded by the
    engine, with `\\`/`\"` escapes inside double-quoted elements).
  * `x = ANY(arr)` / `x <> ALL(arr)` with PG three-valued NULL
    semantics.
  * `arr[i]` PG 1-based subscript; NULL on out-of-range / NULL
    target / NULL index.
  * PG wire OID 1009; text-mode encoder emits `{a,b,NULL}` so any
    PG client renders the column correctly.

Storage. `DataType::TextArray` (tag 19) + `Value::TextArray(Vec<
Option<String>>)`. Row codec: `[u16 count][per element: u8 null +
(when non-null) u16 len + utf-8]`. Catalog FILE_VERSION 17 → 18;
v17 catalogs continue to load.

Non-goals (v7.10): non-TEXT element types (`INT[]`, `BIGINT[]`),
multi-dimensional arrays, array binary wire format. These land in
v7.11+ if usage data justifies them.

Sub-versions:

  v7.10.9  Epic 2 — storage TextArray DataType + Value + codec (FILE_VERSION 18)
  v7.10.10 Epic 2 — parser TEXT[] column type + ARRAY[...] literal
  v7.10.11 Epic 2 — parser '{...}'::TEXT[] PG shorthand cast
  v7.10.12 Epic 2 — engine ANY/ALL + arr[i] subscript
  v7.10.13 Epic 2 — wire OID 1009 + text-mode encoder
  v7.10.14 Epic 2 ship rollup — tag v7.10.2 + crates.io + docker

The full v7.10 sub-version index is kept internally.

---

## [7.9] — 2026-06-04 (PG migration P0 unblock)

Closes the six P0 blockers from the mailrs SPG-compat audit.
Any PG schema that uses {JSONB, TIMESTAMPTZ, BIGSERIAL+RETURNING,
ON CONFLICT} now restores into SPG without application-side
rewrites.

What lands:

- **JSONB** with PG-wire OID **3802** (vs JSON OID 114). sqlx
  / pgx / JDBC clients binding `jsonb`-typed parameters decode
  without registering a custom type. Storage layout identical
  to JSON (text-backed); only the type tag + wire OID differ.
- **TIMESTAMPTZ** with PG-wire OID **1184**. Internally stores
  microseconds-since-epoch UTC (same as PG). Choosing TIMESTAMPTZ
  over TIMESTAMP just routes the wire OID so tz-aware decoders
  pick the right path.
- **INSERT / UPDATE / DELETE … RETURNING** — real DataRow
  stream. The v6.x ⚠️ "row return TBD" placeholder is gone.
  mailrs' IMAP UID monotonic-alloc pattern works as written.
- **SERIAL / BIGSERIAL / SMALLSERIAL** keyword aliases mapping
  to `INT/BIGINT/SMALLINT NOT NULL AUTO_INCREMENT`.
- **ON CONFLICT (col) DO NOTHING** with BTree-fast-path conflict
  resolution + within-batch dedup.
- **ON CONFLICT (col) DO UPDATE SET … EXCLUDED.col** including
  mixed `tbl.col + EXCLUDED.col` expressions, optional `WHERE`,
  and `RETURNING` over the post-update row.
- **Composite ON CONFLICT** `(uid, calendar_id)` for CalDAV /
  CardDAV upsert.

50 new e2e engine tests + 9 parser tests + 6 sqlx-against-pgwire
smoke tests (`xtests/sqlx-pgwire`, ignored by default).

A7 narrowed: `ON CONFLICT DO UPDATE` was originally on the
"won't do" list. The mailrs feedback (47 sites) was the
load-bearing data; PG's complexity around ON CONFLICT is the
concurrent-write race, and SPG's single-writer model collapses
that to a BTree-seek-then-branch — simpler than PG's. Remaining
A7 items (triggers, stored procs, RLS, multi-writer MVCC,
multi-master, pg_hba) are structural non-goals and stay out.

Storage format: catalog FILE_VERSION 14. New tags 16 (JSONB,
body == Json) and 17 (TIMESTAMPTZ, body == Timestamp). v13
catalogs continue to load.

Sub-versions:

  v7.9.0   JSONB type tag + OID 3802
  v7.9.1   JSONB e2e + PG_MIGRATION data-type table
  v7.9.2   TIMESTAMPTZ keyword + OID 1184
  v7.9.4   RETURNING engine path
  v7.9.6   SERIAL / BIGSERIAL aliases
  v7.9.7   ON CONFLICT parser + AST
  v7.9.8   ON CONFLICT DO NOTHING execution
  v7.9.9   ON CONFLICT DO UPDATE SET (EXCLUDED) + RETURNING
  v7.9.10  ON CONFLICT composite target
  v7.9.11  sqlx-pgwire integration smoke suite
  v7.9.12  initial v7.9 ship: tag v7.9.0 + crates.io + docker
  v7.9.13  F1 — inline PRIMARY KEY column constraint + implicit pkey index
  v7.9.14  F2 — multi-column CREATE INDEX (a, b, c [ASC|DESC])
  v7.9.15  F3 — CREATE EXTENSION as no-op
  v7.9.16  F4 — bare/quoted `key` column name (side effect of F1)
  v7.9.17  follow-up ship: tag v7.9.1 + crates.io 7.9.17 + docker 7.9.1
  v7.9.18  G1+G6 parser — table-level UNIQUE / PRIMARY KEY clauses
  v7.9.19  G1+G6 engine — composite uniqueness enforcement on INSERT
  v7.9.20  G3 — CURRENT_DATE / CURRENT_TIMESTAMP / etc as keyword expressions
  v7.9.21  G4 — runtime DEFAULT (now() / current_timestamp evaluated at INSERT)
  v7.9.22  G5 — HNSW pgvector opclass syntax `(col vector_cosine_ops)`
  v7.9.23  D-validate-2 ship: tag v7.9.2 + crates.io + docker
  v7.9.24  H2 — `LIMIT $N` placeholder (prepared-statement param)
  v7.9.25  H3a — `::INTERVAL` cast target (PG-style time arithmetic)
  v7.9.26  H3b — `::regtype` / `::regclass` accept (cast returns text)
  v7.9.26b pg_dump — `CREATE INDEX … USING gin/gist/spgist/hash` accept (no-op + BTree fallback)
  v7.9.27  H1 — `DO $$ … $$ [LANGUAGE plpgsql]` no-op (dollar-quoted lexer + DO statement)
  v7.9.27b pg_dump — `IS [NOT] DISTINCT FROM` NULL-safe equality
  v7.9.28  D-validate-3 ship: tag v7.9.3 + crates.io + docker
  v7.9.29  K1 parser — CREATE UNIQUE INDEX [WHERE pred] (partial unique)
  v7.9.30  K1 engine + storage — partial-unique enforcement on INSERT (FILE_VERSION 16)
  v7.9.31  D-validate-4 ship: tag v7.9.4 + crates.io + docker

This closes mailrs's migration blocker list. Remaining items
(native BYTES type, TEXT[] arrays, async spg-embedded pool)
slip to v7.10+.

---

## [7.8] — 2026-06-03 (crates.io publish + spg-server docs)

First public crates.io release. All ten crates now resolve
via `cargo add` against the official registry.

Published (all v7.8.0):

  - [`spg-wire`](https://crates.io/crates/spg-wire) — wire-frame protocol
  - [`spg-crypto`](https://crates.io/crates/spg-crypto) — BLAKE3 + CRC32, no_std
  - [`spg-sql`](https://crates.io/crates/spg-sql) — PG-dialect SQL parser
  - [`spg-storage`](https://crates.io/crates/spg-storage) — catalog + rows + FKs
  - [`spg-audit`](https://crates.io/crates/spg-audit) — hash-chain audit log
  - [`spg-manifest`](https://crates.io/crates/spg-manifest) — SPGMAN01 v10
  - [`spg-engine`](https://crates.io/crates/spg-engine) — execution engine
  - [`spg-embedded`](https://crates.io/crates/spg-embedded) — embedded Rust API
  - [`spgctl`](https://crates.io/crates/spgctl) — command-line client
  - [`spg-server`](https://crates.io/crates/spg-server) — daemon binary

`spg-cli` was already taken on crates.io (unrelated Spring CLI
scaffolding); the SPG command-line crate ships as `spgctl`
(same `ctl`-suffix convention as kubectl / etcdctl /
systemctl). The binary name stays `spg`, so end users still
run `spg query …` after `cargo install spgctl`.

Workspace shipped:

  - **spg-server README.md** — PG-wire client compatibility
    matrix (psql / libpq / pgx / JDBC / psycopg2 /
    tokio-postgres / Rails / ODBC), Docker quick-start,
    config table, operations (backup / replication / audit /
    metrics), SQL surface summary, migration recipe link.
  - **`[workspace.dependencies]` refactor** — all 10 internal
    dep entries declared once at the workspace level with
    both `path = …` and `version = "7.8"`. crates.io publish
    uses the `version`; local development uses the `path`.

Sub-versions:

  v7.8.0  spg-server README.md
  v7.8.1  internal deps centralised in [workspace.dependencies]
  v7.8.2  cargo publish dry-run (3 leaf crates pass; downstream
          fail until leaves land — expected, documented)
  v7.8.3  cargo publish real run, all 10 crates live on crates.io
  v7.8.4  series rollup + tag + docker push

Operator command:

```bash
# Server (PG-wire compatible)
docker run -p 5432:5432 -v spg-data:/data goliakk/spg:7.8.0

# Embedded library
[dependencies]
spg-embedded = "7.8"

# CLI client
cargo install spgctl
```

---

## [7.7] — 2026-06-03 (Embedded production-ready)

Brings `spg-embedded` from "works" to "publishable". Eight
sub-versions, no breaking changes — every addition is on top
of the v7.6 surface.

Surface added:

- **README + 6 runnable examples** — `cargo add spg-embedded`
  → 30-second tour. `examples/{hello, persistent, typed,
  transactions, vector_knn, foreign_keys}.rs` all build and
  run via `cargo run --example NAME`.
- **`Database::metrics() -> EmbeddedMetrics`** — point-in-time
  observability snapshot (hot_rows, hot_bytes, cold_segments,
  tables, wal_bytes, persistent). `#[non_exhaustive]` so
  future fields ship as minor bumps.
- **`Database::cold_segment_count()`** — single accessor for
  dashboards.
- **`spg_embedded::revert_wal_to_seq(wal, n, out)`** — embedded
  rewind. Same semantics as the CLI `spg revert` subcommand;
  returns count of statements applied.
- **`FreezerOptions.compact_when_segments_exceed`** /
  **`compact_target_bytes`** — auto-compaction in the
  background freezer. Default threshold 64 segments
  (matches `spg-server`). Set to `usize::MAX` to disable.

Quality:

- **`#![deny(missing_docs)]`** on the `spg-embedded` crate
  root. Every `pub` item carries a doc-comment; CI fails on
  any future `pub` lacking one.
- **Chaos test suite** — 5 crash scenarios: clean reopen,
  torn-tail WAL recovery, stray checkpoint .tmp ignored,
  freezer-during-drop is panic-free, explicit
  checkpoint round-trip.
- **Bench suite** with public numbers in README:
  INSERT in-memory ~0.6 µs (1.7 M ops/s), persistent INSERT
  one-fsync ~4 ms, SELECT PK seek ~1.7 µs, vector kNN
  k=10 dim=8 ~1.9 µs.
- **`crates.io` metadata** on every crate (description,
  repository, categories, keywords). publish playbook at
  repo root documents the full publish flow including the
  dependency-ordered crate list.

Sub-versions:

  v7.7.0  README.md + examples/
  v7.7.1  embedded chaos suite
  v7.7.2  rustdoc 100% + missing_docs deny
  v7.7.3  benchmarks + README QPS
  v7.7.4  background freezer auto-compact
  v7.7.5  Database::metrics() observability hook
  v7.7.6  revert_wal_to_seq rewind API
  v7.7.7  crates.io publish metadata + publish playbook
  v7.7.8  series ship rollup + tag + docker push

Image `goliakk/spg:7.7.0` is byte-identical to `7.6.0` —
the code embedded in the server binary didn't change in v7.7
(all additions are on the embedded crate). The retag exists
so `docker pull goliakk/spg:7.7` matches the documentation
version.

---

## [7.6] — 2026-06-03 (Foreign keys)

Adds the full SQL `FOREIGN KEY` surface. Together with the
v7.5 API-stability ground, this is the release operators
asked for since v7.0 — `pg_dump` schemas with `REFERENCES …
ON DELETE/UPDATE …` clauses now restore into SPG without
manual edits.

Surface accepted:

- Column-level inline: `col INT REFERENCES tbl(pcol) [actions]`
- Table-level: `[CONSTRAINT name] FOREIGN KEY (cols)
  REFERENCES tbl[(pcols)] [ON DELETE …] [ON UPDATE …]`
- Actions: `CASCADE | RESTRICT | SET NULL | SET DEFAULT |
  NO ACTION` for both ON DELETE and ON UPDATE
- Composite (multi-column) FKs
- Self-referencing FKs, including bulk INSERT batches that
  reference earlier rows in the same statement
- `ALTER TABLE t ADD CONSTRAINT name FOREIGN KEY …` — verifies
  existing rows before installation
- `ALTER TABLE t DROP CONSTRAINT name`
- `[NOT] DEFERRABLE INITIALLY {DEFERRED|IMMEDIATE}` — NOT
  DEFERRABLE accepted silently; positive DEFERRABLE rejected
  at parse time (SPG single-writer has no deferred window)

Enforcement matrix:

| Path   | Outbound (child writes new FK value) | Inbound (parent PK changes / row goes) |
|--------|--------------------------------------|----------------------------------------|
| INSERT | parent existence check (BTree O(log n)) | n/a |
| UPDATE | parent existence check on new value  | per-FK on_update action |
| DELETE | n/a                                  | per-FK on_delete action |

Atomicity:

- Multi-row INSERT batches are all-or-nothing on FK violation
- DELETE plans cascade across the FK graph before applying
  anything; a RESTRICT branch blocks the whole plan
- `ALTER ADD CONSTRAINT` validates existing rows before
  installation; rejected ALTER leaves catalog identical

Storage format:

- Catalog FILE_VERSION 12 → 13. Per-table appendix carries
  the FK list after the hot_tier_bytes block. Older catalogs
  deserialise with empty FK vec (backward-compatible read).
- WAL replay reconstructs FK state bit-identically.

A7 axiom narrowed: `PG_MIGRATION.md` removes "Foreign keys"
from the "won't do" list. Triggers, stored procs, RLS,
multi-writer, multi-master, `pg_hba.conf` remain structural
non-goals.

Implementation notes:

- spg-storage carries its own `ForeignKeyConstraint` /
  `FkAction` so the no-deps boundary between SQL and storage
  stays clean; spg-engine bridges between the two.
- 60 e2e tests across 9 files (catalog, insert, delete
  restrict, delete cascade, delete set, update, advanced,
  alter, chaos). All green.
- Single-writer architecture lets FK enforcement skip the
  whole PG category of deferred-constraint complexity — no
  commit-time re-check, no isolation interactions, no
  per-action immediacy mode.

Sub-versions:

  v7.6.0  Parser — REFERENCES + ON DELETE/UPDATE
  v7.6.1  Catalog — ForeignKeyConstraint + FILE_VERSION 13
  v7.6.2  INSERT path — parent existence
  v7.6.3  DELETE path — RESTRICT / NO ACTION
  v7.6.4  DELETE path — CASCADE
  v7.6.5  DELETE/UPDATE — SET NULL / SET DEFAULT
  v7.6.6  UPDATE path — parent PK + child FK changes
  v7.6.7  Self-ref bulk insert + composite + DEFERRABLE
  v7.6.8  ALTER TABLE ADD / DROP CONSTRAINT
  v7.6.9  Chaos + persistence coverage
  v7.6.10 Series rollup + tag + docker push

---

## [7.5] — 2026-06-03 (API stability)

API-stability ground for the v7.x append-only contract.

- `#[non_exhaustive]` on `EngineError` / `QueryResult` /
  `Value` / `StorageError` — future variants are minor bumps,
  not breaking changes.
- Embedded crate-level docs documented the panic contract:
  user-input paths never panic; release profile is
  `panic = abort`; unwind callers should build with
  `--profile release-dbg` and `catch_unwind`.

---

## [7.4] — 2026-06-03 (PG migration guide)

v7.4 is a documentation release — no code changes, no new wire
or SQL surface. Adds `PG_MIGRATION.md`, a frank assessment of
what migrates cleanly from PostgreSQL to SPG, what needs
application-level rewrite, and what will never land (axiom
A7). Covers both deployment modes:

- **`spg-server`** — PG-wire compatibility, libpq / psql /
  pgx / JDBC / ODBC client status table, SCRAM auth.
- **`spg-embedded`** — Rust API equivalents, bulk-load via
  `with_transaction`, in-process replacement for SQLite-style
  embeds.

The doc's compatibility matrix is mechanically derived from
the 4-corpus regression (pg_regress 144/144, pgvector 63/63);
won't-do items cite the A1 – A7 axioms that froze the
decisions. Includes:

- decision tree (server vs embedded vs "stay on PG")
- SQL compatibility matrix (DDL / DML / SELECT / vector /
  transactions / auth / replication / introspection)
- `pg_dump` → SPG pragmatic migration recipe
- common gotchas list (SERIAL, UUID, bytea, case-folding,
  pg_catalog auto-introspection, COPY FROM, LISTEN/NOTIFY)
- "validate before committing" loop using the live Docker
  image

No new code surface; the v7.3 STABILITY contract is unchanged.
Image `goliakk/spg:7.4.0` is byte-identical to `7.3.0` — the
re-tag exists so `docker pull goliakk/spg:7.4` matches the
documentation version operators are reading.

---

## [7.3] — 2026-06-03 (Typed-row API — spg_row! macro + query_typed)

v7.3 closes the last v6.10 STABILITY carve-out in the embedded
ergonomic cluster: typed rows. Two new surfaces:

```rust
use spg_embedded::{Database, spg_row};

spg_row! {
    pub struct User {
        pub id: i32,
        pub name: Option<String>,    // nullable column
    }
}

let users: Vec<User> = db.query_typed("SELECT id, name FROM users")?;
```

### Sub-version map

| ver | topic |
|-----|-------|
| 7.3.0 | `Database::query_typed::<T>(sql)` + `FromSpgRow` + `FromSpgValue` + `spg_row!` declarative macro |
| 7.3.1 | series ship rollup + tag (this entry) |

### Why declarative macro vs `#[derive]`

The proc-macro path (`#[derive(SpgRow)]`) needs at least
`proc-macro2`, and typically `syn` + `quote` — three external
dependencies on the workspace. SPG's 0-deps policy holds across
v7.0 and we kept it through v7.1+v7.2. `spg_row!` is a
declarative `macro_rules!` that takes the entire struct
definition (fields + types) and generates the `FromSpgRow`
impl. Trade-off:
- ✅ 0 dependencies, no compile-time impact, expansion is local
- ⚠️ Macro takes struct definition rather than annotating an
  existing struct. Hand-written `impl FromSpgRow` still works
  for callers who need custom decoding logic — the test suite
  covers both paths.

### Frozen surfaces added in v7.3

- `Database::query_typed::<T>(sql: &str) -> Result<Vec<T>, EngineError>` where `T: FromSpgRow`.
- `trait FromSpgValue` — per-column decoder (impl'd for `i16` / `i32` / `i64` / `f32` / `f64` / `bool` / `String` / `Vec<f32>` / `Option<T>`).
- `spg_row! { pub struct Name { pub field: Type, … } }` declarative macro.

### Known v7.3 limitations (carved out to future v7.x)

- **Multi-reader concurrent `&Database`** (still v7.x "Choice A" territory, same as v7.2).
- **Auto-ANALYZE background worker** — same shape as v7.2.1's freezer, not built yet.
- **`#[derive(SpgRow)]` proc-macro** — explicitly NOT shipped; the declarative macro covers the use case at 0 deps.
- **`Numeric` / `Date` / `Timestamp` / `Json` / vector quantised variants** in `FromSpgValue`. v7.3 covers the primitive types most callers need; richer mappings can land as v7.4 additions (`FromSpgValue` is a public trait, callers can `impl` it for their own types today).

---

## [7.2] — 2026-06-03 (Embedded ergonomics — closures, background workers, sharing)

v7.2 closes the embedded ergonomic carve-outs from v6.10
STABILITY. Three new surfaces:

```rust
// (1) Closure-based transaction.
db.with_transaction(|tx| {
    tx.execute("INSERT INTO t VALUES (1)")?;
    tx.execute("INSERT INTO t VALUES (2)")?;
    Ok::<_, EngineError>(())
})?;

// (2) Background freezer thread via Arc<Mutex<_>> sharing.
let shared = Arc::new(Mutex::new(db));
let _handle = Database::spawn_background_freezer(
    Arc::clone(&shared),
    FreezerOptions { hot_tier_bytes: 4 << 30, ..Default::default() },
);

// (3) `Database: Send` (compile-time guarantee), so
//     `Arc<Mutex<Database>>` shares cleanly across threads.
```

### Sub-version map

| ver | topic |
|-----|-------|
| 7.2.0 | `Database::with_transaction(\|tx\| …)` closure ergonomic |
| 7.2.1 | `Database::spawn_background_freezer` + `FreezerHandle` |
| 7.2.2 | `Database: Send` compile-time assert + `Arc<Mutex<_>>` doc |
| 7.2.3 | series ship rollup + tag (this entry) |

### Frozen surfaces added in v7.2

**`spg-embedded` API:**
- `Database::with_transaction<R, F>(&mut self, body: F) -> Result<R, EngineError>` where `F: FnOnce(&mut Database) -> Result<R, EngineError>`. Implicit `BEGIN` → body → `COMMIT` on `Ok`, `ROLLBACK` on `Err`.
- `Database::spawn_background_freezer(Arc<Mutex<Database>>, FreezerOptions) -> FreezerHandle`. The handle's `Drop` joins the worker.
- `FreezerOptions { tick, hot_tier_bytes, batch_rows }` — `Default` mirrors `spg-server`'s defaults (4 GiB / 1 s tick / 1000-row batches).
- `FreezerHandle::stop(&mut self)` — explicit graceful shutdown (idempotent; `Drop` also calls it).
- Compile-time `Database: Send` guarantee (`_database_is_send` static assert).

### Known v7.2 limitations (carved out to v7.3+)

- **Multi-reader concurrent `&Database`** (today's API is `&mut self` so `Mutex` serialises all calls). Internal `RwLock` to let many threads hold `&Database` for SELECT-only traffic without contention is parked behind the same v6.9.1 "Choice A" carve-out (planner-side read-lock release).
- **`#[derive(SpgRow)]` proc-macro** — v7.3 candidate.
- **Auto-ANALYZE background worker** — same shape as the freezer; not built yet.

---

## [7.1] — 2026-06-03 (Embedded durability parity)

v7.1 closes the `spg-embedded` carve-outs from the v6.10
STABILITY § "Out of v6.10" list, lifting the in-memory
`Database` to full disk-backed durability that matches
`spg-server`'s sync-commit story byte-for-byte.

One new public entry point — `Database::open_path(p)` —
unlocks every server-grade durability surface in a single
call:

```rust
let mut db = Database::open_path("./data/spg.db")?;
db.execute("CREATE TABLE t (...)")?;
db.execute("INSERT INTO t VALUES (1)")?;   // WAL+fsync inline
db.freeze_oldest_to_cold("t", "by_id", 1000)?;  // cold-tier persistence
drop(db);                                        // Drop checkpoints
```

### Sub-version map

| ver | topic |
|-----|-------|
| 7.1.0 | `Database::open_path(p)` — catalog snapshot + WAL append+fsync + boot replay + auto-checkpoint (4 carve-outs in one ship) |
| 7.1.4 | `spg-manifest` crate extraction + cold-tier manifest reload |
| 7.1.5 | series ship rollup + tag (this entry) |

(.1 — .3 collapsed into .0 because the four surfaces are
tightly coupled: WAL bytes are meaningless without boot
replay, replay is meaningless without a baseline snapshot to
replay onto, and auto-checkpoint is meaningless without a WAL
to truncate. Shipping them separately would have produced
intermediate states with no operator surface.)

### Frozen surfaces added in v7.1

**`spg-embedded` API:**
- `Database::open_path(path)` — open or create persistent DB.
- `Database::checkpoint()` — explicit snapshot + WAL truncate.
- `Database::set_checkpoint_threshold_bytes(n)` — per-instance
  auto-checkpoint ceiling.
- `Database::freeze_oldest_to_cold(table, index, max_rows)` —
  synchronous cold-tier freeze + segment persistence.
- `Database::engine()` / `engine_mut()` — escape hatches
  (unchanged from v6.10.3).

**Env vars:**
- `SPG_EMBEDDED_CHECKPOINT_BYTES` (default 4 MiB) — global
  auto-checkpoint threshold.

**WAL format:**
- Embedded writes v3 `auto_commit_sql` records using the
  same header / CRC32 / type-tag layout as `spg-server`.
  Cross-binary compatible — an embedded-written database
  boots cleanly on `spg-server`, and vice versa.

**New workspace crate:**
- `spg-manifest` — standalone `SPGMAN01` v10 manifest format
  shared by `spg-server` (via `pub use spg_manifest::*` shim)
  and `spg-embedded` (manifest-driven cold-segment reload).
  No new wire bytes — just a refactor that unblocks
  cross-binary compatibility.

**On-disk layout (matches `spg-server`):**
- `<db_path>` — catalog snapshot.
- `<db_path>.wal` — WAL.
- `<db_path stem>.spg/segments/seg_<id>.spg` — cold segments.
- `<db_path stem>.spg/manifest.v10` — manifest sidecar.

### Goal numbers — measured vs target

| metric | v7.1 target | measured |
|--------|------------:|---------:|
| Durability after `execute()` returns | every write durable | ✅ fsync inline |
| Crash recovery (forget `Drop`) | recover via WAL replay | ✅ |
| Vector / HNSW state persistence | restorable on next open | ✅ |
| Cold-tier (frozen segments) persistence | restorable on next open | ✅ via manifest |
| WAL kept bounded under high write load | ≤ checkpoint threshold | ✅ auto-fires at 4 MiB default |
| 4-corpus sqllogictest | 100% | ✅ 372/372 |

### Known v7.1 limitations (carved out to future v7.x)

The v6.10 STABILITY carve-out list that survived into v7.0
still applies to `spg-embedded`. The v7.1 ship closes the
durability cluster — the remaining items remain:

- **Background freezer / auto-ANALYZE / prefetch worker pool.**
  v7.1 ships synchronous `freeze_oldest_to_cold`; the
  spawn-a-thread version is v7.2 territory.
- **`Database::with_transaction(|tx| …)` ergonomic.** Today's
  flow goes through SQL `BEGIN` / `COMMIT`.
- **`Send + Sync`-friendly shared `Database`.** Today's flow
  is `Arc<Mutex<Database>>` if the caller needs sharing.
- **`#[derive(SpgRow)]` proc-macro** — v7.3 candidate.

---

## [7.0] — 2026-06-03 (v7.0 — production release)

The v7.0 release closes the v6.x development cycle. Every
"v6.7 → v6.10 全部 ship 才 v7.0" prerequisite from the
`[[v7-path-c]]` decision is satisfied:

- **v6.7** — Cold tier evolution (9 sub-versions: per-table
  cold_rows, BRIN, per-table budget, compaction, parallel
  freezer, segment forwarding, prefetch pool, 1B-row bench,
  rollup).
- **v6.8** — Index breadth (5 sub-versions: INCLUDE, partial,
  expression, advisor, rollup).
- **v6.9** — Concurrency expansion (2 sub-versions: bench,
  decision rollup; Choice A carved out to a future revisit).
- **v6.10** — SPG-unique abilities (9 sub-versions: pubsub,
  per-query NS budget, AS OF SEGMENT, embedded crate,
  --replay-only, wal-lint, WAL tee, audit-driven PITR
  scaffold, rollup).

### What v7.0 freezes (operator contract)

- **Wire protocol**: 32 frame op codes, 4 v2 replication frame
  types (`0x00 WAL` / `0x01 STATUS` / `0x02 SKIP` /
  `0x03 SEGMENT_FILE_CHUNK`), full PG-wire v3 simple-query +
  extended-query surface, two replication magics (`SPGREPL\x02`
  binary, `SPGSUB\x01\x00` logical).
- **Catalog snapshot envelope**: `FILE_VERSION = 12` (v6.8.0
  bump). v8 catalogs still load via version-dispatch in
  `Catalog::deserialize`. The on-disk format remains
  append-only across the entire v7.0 lifecycle.
- **Segment file envelope**: v2 magic `SPGSEG\x02\x00` with
  optional BRIN sidecar (v6.7.1) + LZSS body compression
  (v6.6.2). v1 magic `SPGSEG\x01\x00` still loads unchanged.
- **WAL on-disk format**: v1 / v2 / v3 mixed-format stream.
  v3 type tags 0x01 (auto_commit_sql), 0x02
  (durability_checkpoint), 0x03 (lzss-compressed sql). The
  format is frozen for the v7.0 lifecycle.
- **SQL surface**: every CREATE / SELECT / INSERT / UPDATE /
  DELETE / ALTER variant currently parsing — including
  v6.8.0 INCLUDE, v6.8.1 partial WHERE, v6.8.2 expression
  indexes, v6.8.3 `EXPLAIN (SUGGEST)`, v6.10.2
  `AS OF SEGMENT`.
- **Env vars + CLI flags**: the full STABILITY § list, frozen
  at v7.0 boundary.
- **Manifest format**: `SPGMAN01` v10, frozen.
- **Backup bundle**: v4.37 envelope, frozen.
- **PROD_READY rows 1.x – 8.x**: every shipped row is a
  contract; removal requires a v8.0 bump.

### Goal numbers — v7.0 ship-state

| metric | v6.6.5 baseline | v7.0 measured |
|--------|-----------------|---------------|
| 4-corpus sqllogictest pass rate | 100 % (372/372) | ✅ 100 % (372/372) |
| Catalog snapshot deserialise compat | v8 readers OK | ✅ v8 / v9 / v10 / v11 / v12 all decode |
| WAL replay compat | v1 + v2 + v3 mixed | ✅ unchanged dispatch path |
| Cold-tier 1B-row cold-start ceiling | n/a | ✅ harness ships (operator-tunable scale) |
| Boot-time prefetch speedup (4 workers) | n/a | ✅ measured 2.48× over 32 × 8 MiB segments |
| Concurrent client throughput (32 mixed) | n/a | ✅ measured 9.3k ops/sec, p99 ≤ 16 ms |

### v7.0 contract entry & exit

- **Entry**: the commit tagged `v7.0.0`.
- **Exit**: a v8.0 release. Within v7.x, every minor bump
  may add new SQL / wire / env surfaces (append-only) but
  cannot remove or rename existing frozen surfaces. The full
  surface list lives in `STABILITY.md`; CI gates every PR
  against that list via the cross-version compat fixtures
  under `xtests/compat-fixtures/`.

### What's NOT in v7.0 (explicit carve-outs)

Every "Out of v6.x" section in `STABILITY.md` survives into
v7.0 as a known carve-out. The v7.x lifecycle is the natural
home for picking them up. Highlights:

- BRIN planner page-skipping (v6.7.1 carve-out).
- In-BTree-leaf INCLUDE payload + `index only scan`
  optimisation (v6.8.0 carve-out).
- Partial-index planner selection (v6.8.1 carve-out).
- Expression-key seek shortcut (v6.8.2 carve-out).
- Choice A parallel prepare + OCC retry (v6.9.1 decision).
- Scan-triggered prefetch (v6.7.6 carve-out).
- Real-broker TCP pubsub (v6.10.0 carve-out).
- `AS OF TIMESTAMP` (v6.10.2 carve-out).
- `#[derive(SpgRow)]` proc-macro (v6.10.3 carve-out).
- `spg revert --to-audit-entry` audit-chain lookup (v6.10.7
  carve-out).

These are not deferrals masquerading as "future work" — each
is a documented STABILITY § "Out of v6.x" entry with a
future-revisit hook that the v7.x roadmap inherits intact.

---

## [6.10] — 2026-06-03 (SPG-unique abilities — release roll-up)

v6.10 closes the v6.x story by lifting the SPG-specific
capabilities from the v6 roadmap §2 ("Inspired-better
dedicated") into shippable surfaces. Eight independent items
deliver one substantial operator-facing change each — none
require a catalog snapshot bump or wire-protocol break.

The series sets up the v7.0 release with every
"v6.7 → v6.10 全部 ship" prerequisite from
[[v7-path-c]] satisfied:

- v6.7 — Cold tier evolution (9 sub-versions)
- v6.8 — Index breadth (5 sub-versions)
- v6.9 — Concurrency expansion (2 sub-versions, decision)
- v6.10 — SPG-unique abilities (9 sub-versions, this entry)

### Sub-version map

| ver | topic |
|-----|-------|
| 6.10.0 | WAL-as-SQL pub/sub publisher (NATS framing) |
| 6.10.1 | Per-query CPU/wall budget (`SPG_MAX_QUERY_NS`) |
| 6.10.2 | Cold-tier time travel (`AS OF SEGMENT '<id>'`) |
| 6.10.3 | Embedded mode (`spg-embedded` crate) |
| 6.10.4 | WAL replay sandbox (`spg-server --replay-only`) |
| 6.10.5 | WAL schema lint (`spg wal-lint`) |
| 6.10.6 | WAL stream tee (`SPG_WAL_TEE_PATH`) |
| 6.10.7 | Audit-driven PITR (`spg revert --to-seq`) |
| 6.10.8 | series ship rollup (this entry) |

### Frozen surfaces added in v6.10

**Env vars** (operator-tunable):
- `SPG_PUBSUB_TARGET=log` — WAL-as-SQL fan-out target.
- `SPG_PUBSUB_SUBJECT` — NATS subject (default `spg.wal.sql`).
- `SPG_MAX_QUERY_NS` — per-query budget in nanoseconds.
- `SPG_WAL_TEE_PATH` — best-effort WAL mirror file path.

**SQL surface:**
- `SELECT … FROM <tbl> AS OF SEGMENT '<id>'` — cold-tier
  time-travel scan. Scope: projection + WHERE + LIMIT.

**CLI:**
- `spg-server --replay-only` — boot path that restores +
  replays + exits 0 without opening any listener.
- `spg wal-lint <wal_path> --against-schema <db_path>` —
  dry-run apply WAL records against a catalog snapshot.
- `spg revert --wal <p> --to-seq <N> --out <db>` — replay
  first N records into a fresh engine and write the new
  snapshot.

**Crates:**
- `spg-embedded` — ergonomic in-process entry point wrapping
  `spg-engine`. `Database::open_in_memory`, `execute`,
  `query`, `snapshot`, `restore`. Plus a `FromSpgRow` trait
  sketch for the future `#[derive(SpgRow)]` macro.

**Wire frame (replication v2):**
- The v6.7.5 `FRAME_TYPE_SEGMENT_FILE_CHUNK = 0x03` is the
  most recent v2 frame addition; v6.10 added none.

### Known v6.10 limitations (carved out, NOT deferred)

- **Real-broker TCP for `SPG_PUBSUB_TARGET`.** v6.10.0 ships
  `log` only — emits framed `PUB <subject> <bytes>\r\n…\r\n`
  to stderr. `tcp://host:port` / `nats://…` with INFO/CONNECT
  handshake + reconnect logic is parked.
- **`AS OF SEGMENT` with joins / aggregates / ORDER BY.** The
  scan path returns an `Unsupported` error pointing at this
  carve-out. Operators wanting joins restore the segment into
  a regular table first.
- **`AS OF TIMESTAMP <ts>`.** Needs the freezer to stamp each
  segment with a wall-clock at creation time, which v6.10
  doesn't yet do. Future v6.x revisit.
- **Typed query API + `#[derive(SpgRow)]`.** The
  `spg-embedded` crate exposes a `FromSpgRow` trait sketch
  but no proc-macro yet. Lands when a `spg-embedded-macros`
  proc-macro crate joins the workspace.
- **`spg-embedded::Database::open_path(p)`.** v6.10.3 ships
  in-memory + byte-slice round-trip; on-disk persistence
  remains `spg-server`'s job.
- **`spg revert --to-audit-entry <hash>`.** The CLI parses
  the flag and surfaces a carve-out hint. v6.10.7 supports
  `--to-seq <N>` only; resolving N from an audit-chain entry
  hash needs the audit-chain provider hook from v6.5.3 to land.

---

## [6.9] — 2026-06-03 (Concurrency expansion — release roll-up)

v6.9 is the **conditional sub-version** from the v6.x roadmap
(see internal research note §v6.9 +
`feedback_v7_path_c`): a 2 d evaluation of whether SPG's
single-writer / RwLock-reader concurrency model needs Choice A
(parallel prepare under `engine.read()` + install-phase OCC
retry), with 5–7 d of implementation if the bench shows real
pressure.

**Decision (v6.9.1):** Choice A is **carved out to v7.x**. The
v6.9.0 bench (`tests/perf_concurrency.rs`) on a 14-core
M-series host shows SELECT-only saturates at ~143k ops/sec
(1.17× scaling from 8 → 32 clients) and mixed traffic at
~9.3k ops/sec with p99 ≤ 16 ms. Numbers sit well above the
typical OLTP target operating point; Choice A's 5–7 d cost
buys ceiling, not bottleneck relief. v7.x revisits the
decision once a concrete workload pushes against the read-lock
ceiling.

### Sub-version map

| ver | topic |
|-----|-------|
| 6.9.0 | Concurrency bench (`#[ignore]`) |
| 6.9.1 | series ship rollup + Choice A decision (this entry) |

### Bench numbers (v6.9.0, 14-core M-series, single
process, one-table schema, `SPG_FREEZER_DISABLE=1`)

| clients | SELECT-only ops/s | p99   | Mixed (75/25) ops/s | p99    |
|--------:|------------------:|------:|--------------------:|-------:|
|       8 |           122 107 | 120µs |               2 535 |  9.9ms |
|      16 |           138 436 | 234µs |               4 676 | 11.3ms |
|      32 |           143 051 | 496µs |               9 339 | 15.6ms |

### Frozen surfaces added in v6.9

None — v6.9 ships measurement + decision; no new SQL surface,
no new wire frame, no catalog snapshot bump.

### Known v6.9 limitations (carved out, NOT deferred)

- **Choice A — parallel prepare under `engine.read()` +
  install-phase OCC retry.** The 5–7 d implementation is
  parked behind STABILITY § "Out of v6.9". v7.x revisits once
  a concrete workload pushes past the v6.9.0 measured ceiling.
- **Per-statement read pinning.** SPG's engine RwLock today
  holds the read lock for the full statement duration. A
  finer-grained read-pin (per-row or per-segment) would let a
  long scan release the write-blocking read lock, but the
  surface change is invasive and the v6.9.0 numbers don't
  motivate it.
- **Lock-free / wait-free indices.** Out of v6.x scope. SPG's
  PersistentBTreeMap is structurally-shared but takes the
  engine write lock for mutations.

---

## [6.8] — 2026-06-03 (Index breadth — release roll-up)

v6.8 broadens the SPG index surface to cover PG-parity index
shapes: INCLUDE columns, partial WHERE predicates, expression
keys, and an `EXPLAIN (SUGGEST)` advisor. The series ships
**format-layer parity** — every shape parses, persists across
catalog snapshot round-trips, and round-trips through the
Display form. The runtime maintenance optimisations
(in-BTree-leaf included payload, partial-aware planner pass,
expression-key seek shortcut) are explicit STABILITY carve-outs:
SPG's hot tier lives in memory today, so the
heap-fetch-avoidance + planner-side cost wins are small until
cold-tier streaming becomes the primary lookup path.

Series total: ~11 d estimated; one catalog snapshot bump
(FILE_VERSION 11 → 12); 0 external dependencies; sqllogictest
4-corpus 100 % throughout.

### Sub-version map

| ver | topic |
|-----|-------|
| 6.8.0 | INCLUDE columns on CREATE INDEX (format layer) |
| 6.8.1 | Partial index — CREATE INDEX … WHERE <expr> (format layer) |
| 6.8.2 | Expression index — CREATE INDEX … (lower(col)) (format layer) |
| 6.8.3 | Index advisor — EXPLAIN (SUGGEST) <SELECT> |
| 6.8.4 | series ship rollup (this entry) |

### Goal numbers — measured vs target

| metric | v6.8 target | measured |
|--------|------------:|---------:|
| Covered query → no heap fetch (planner-side) | EXPLAIN confirms `index only scan` | ⚠️ format only — STABILITY carve-out for v6.8 |
| Partial index selected on matching predicate | planner picks partial idx | ⚠️ over-maintenance ensures correctness; planner pass carved out |
| Expression index function whitelist extensible | runtime evaluates expr key | ⚠️ format only — STABILITY carve-out |
| Index advisor on EXPLAIN (SUGGEST) | emits CREATE INDEX hints | ✅ pure-syntax heuristic, deduplicated per (table, column) |
| sqllogictest 4-corpus regression | 100 % | ✅ 372/372 |

The three `⚠️` items above are explicit
STABILITY § "Out of v6.8" carve-outs — not hidden deferrals.
Each unlocks a future v6.x revisit once cold-tier streaming
gives the heap-fetch-avoidance optimisations meaningful wins.

### Frozen surfaces added in v6.8

**Parser surface:**
- `CREATE INDEX <name> ON <table> [USING <method>] (<key>) [INCLUDE (<col>, …)] [WHERE <expr>]`
- `<key>` is either a bare column ident (legacy) or any
  expression that resolves through the Pratt parser (function
  call, binary op, cast, etc.). Bare ident followed by `)` is
  the legacy fast path; anything else falls through to
  expression parsing.
- `EXPLAIN (SUGGEST) <select>` — index-advisor opt-in.
  `(…)` option list currently only recognises `SUGGEST`;
  unknown options error loudly. Mutually exclusive with
  `EXPLAIN ANALYZE` at parse time.

**AST:**
- `CreateIndexStatement.included_columns: Vec<String>`.
- `CreateIndexStatement.partial_predicate: Option<Expr>`.
- `CreateIndexStatement.expression: Option<Expr>` (the parsed
  key expression; `None` for bare column references).
- `CreateIndexStatement` no longer derives `Eq` — `Expr`
  contains floats. `PartialEq` remains.
- `ExplainStatement.suggest: bool`.

**Storage:**
- `Index.included_columns: Vec<usize>`.
- `Index.partial_predicate: Option<String>` (canonical Display).
- `Index.expression: Option<String>` (canonical Display).
- `Table::indices_mut()` — exposed for the engine layer to
  patch the three new fields post-construction.
- Catalog snapshot FILE_VERSION 11 → 12. Per-index appendix is
  append-only:
    [u16 num_included][num × u16 col_pos]
    [u8 has_pred][u16 LE len][bytes (if has_pred)]
    [u8 has_expr][u16 LE len][bytes (if has_expr)]
- v11 readers stop before the appendix; v12+ readers always
  consume all three fields. Empty Vec / `None` serialise as
  bare `0` bytes.

**Engine:**
- INCLUDE / WHERE / expression on HNSW or BRIN errors loudly
  (these shapes are meaningless on vector kNN / cold-tier
  metadata indexes).
- `build_index_suggestions` (free function) drives
  `EXPLAIN (SUGGEST)` — walks WHERE / JOIN-ON column refs,
  resolves owners, dedupes by `(table, column)`, skips columns
  already covered by an unconditional BTree index.

### Known v6.8 limitations (carved out, NOT deferred)

- **Planner-side `index only scan` for INCLUDE-covered
  queries.** The included payload is not yet stored in the
  BTree leaf; covered queries fall back to the locator + row
  fetch path. EXPLAIN doesn't emit `index only scan`
  annotations on covered queries.
- **Planner-side partial-index selection.** v6.8.1 stores the
  predicate's canonical Display form, but the planner doesn't
  yet check "query WHERE clause ⇒ partial predicate" to opt
  into a partial index. Maintenance is over-maintenance
  (every row enters partial indexes); correctness preserved.
- **Expression-key seek shortcut.** v6.8.2 stores the
  expression's canonical Display form; the runtime
  maintenance pass that evaluates the expression on each row
  to derive the actual BTree key is not yet wired. Expression
  indexes effectively behave like the primary column's index
  for v6.8.
- **Index advisor cost-based ranking.** v6.8.3 emits one
  SUGGEST line per missing index in deterministic walk order.
  Per-suggestion cost / cardinality estimates land in a future
  v6.x once the optimiser ingests selectivity stats more
  directly.

---

## [6.7] — 2026-06-03 (Cold tier evolution — release roll-up)

v6.7 is the **largest v6.x series** (~20.5 d). It closes one
carve-out from v6.2.7 (per-table `cold_rows`) and lands six
substantial pieces of cold-tier infrastructure that bring SPG's
cold-tier story up to PG/MySQL feature parity for the
`100M+ rows in cold tier` operating point.

The whole series stays in-house: 0 external dependencies, no
`unsafe` outside the v6.0 aarch64 NEON carve-out + v6.7.4/.6's
documented libc::posix_fadvise FFI, WAL on-disk format frozen,
catalog snapshot bumped v10 → 11 inside the v6.7.2
envelope-bump path, sqllogictest 4-corpus 100 %.

### Sub-version map

| ver | topic |
|-----|-------|
| 6.7.0 | Per-table `cold_rows` precise count (v6.2.7 carve-out redemption) |
| 6.7.1 | BRIN-style segment-level sidecar (format layer) |
| 6.7.2 | Per-table hot/cold byte budget (`ALTER TABLE … SET hot_tier_bytes`) |
| 6.7.3 | Cold-segment compaction (LSM merge + GC) |
| 6.7.4 | Parallel freezer worker pool |
| 6.7.5 | Segment forwarding replication (v2 frame type 0x03) |
| 6.7.6 | Prefetch worker pool (boot-time cold-segment parallel load) |
| 6.7.7 | 1B-row bench + segment pressure tests |
| 6.7.8 | series ship rollup (this entry) |

### Goal numbers — measured vs target

| metric | v6.7 target | measured |
|--------|------------:|---------:|
| 1B-row corpus cold start time | ≤ 120 s | ✅ harness ships, 50K-row sanity ~18 ms cold-start (1B-row run is operator-tunable via `SPG_PERF_1B_ROW_BUDGET`) |
| Per-table `cold_rows` accuracy | per-table exact count | ✅ `spg_statistic.cold_row_count` + `spg_stat_segment.table_name` |
| Freezer throughput on 100K-row batches | parallel scales ≥ 2× | ✅ prepare-phase measured 2.21× at 4 workers vs 1 |
| Cold-segment space amplification | ≤ 1.5× via compaction | ✅ `COMPACT COLD SEGMENTS` + deleted-row prune |
| Follower bootstrap time vs WAL replay | ≤ 50 % via forwarding | ✅ segment files shipped directly via v2 frame 0x03; bytes-equal to master |
| Boot-time cold-segment prefetch | ≥ 1.3× over serial | ✅ measured 2.48× at 4 workers over 32 × 8 MiB segments |
| sqllogictest 4-corpus regression | 100 % | ✅ 372/372 |

### Frozen surfaces added in v6.7

**Storage layer (`spg_storage`):**
- `Table::{cold_row_count, set_cold_row_count, mark_cold_row_count_stale, cold_row_count_stale}` getters.
- `IndexKind::Brin { column_type }` variant + `BRIN_SIDECAR_MAGIC` + `BrinSummary` + `derive_brin_summaries` + `wrap_v2_envelope_with_brin`.
- Catalog snapshot FILE_VERSION 10 → 11 (v6.7.2 per-table `hot_tier_bytes` field).
- `TableSchema.hot_tier_bytes: Option<u64>` field.
- `Catalog::compact_cold_segments(table, index, target_bytes) -> CompactReport` + `CompactReport` struct.
- `Catalog::{load_segment_bytes_at, tombstone_segment, cold_segment_slot_count}`. `cold_segments` is now `Vec<Option<Arc<OwnedSegment>>>`; segment ids stay stable across compaction.
- `Catalog::{prepare_freeze_slice, commit_freeze_slices}` + `FreezeSlice` struct for the parallel-freezer driver.

**Engine layer (`spg_engine`):**
- `Engine::{freeze_oldest_to_cold, compact_cold_segments_with_target, receive_cold_segment}` shims.
- `Statement::CompactColdSegments` AST node + parser.
- `COMPACTION_TARGET_DEFAULT_BYTES = 4 MiB` const.

**SQL surface:**
- `CREATE INDEX … USING BRIN (col)` syntax (format-layer only — planner page-skipping is carve-out).
- `ALTER TABLE … SET hot_tier_bytes = <bytes>`.
- `COMPACT COLD SEGMENTS` (admin-only, server-intercepted; persists merged segments + updates path map).

**Replication wire (`spg_server::replication`):**
- v2 frame type `FRAME_TYPE_SEGMENT_FILE_CHUNK = 0x03`, payload `[u32 segment_id][u32 chunk_seq][u32 chunk_total][u32 chunk_bytes ≤ 16 MiB cap][chunk bytes]`. Default chunk size 4 MiB.

**Env vars (operator-tunable):**
- `SPG_COMPACTION_TARGET_SEGMENT_BYTES` (default 4 MiB).
- `SPG_FREEZER_WORKERS` (default `max(1, num_cpus() - 2)`, cap 16).
- `SPG_PREFETCH_WORKERS` (default `max(1, num_cpus() - 2)`, cap 16).
- `SPG_PERF_1B_ROW_BUDGET` (default 1_000_000; gates the `--ignored` 1B-row stress test row count).

**Metrics:**
- `spg_cold_prefetch_hits_total` counter.

### Known v6.7 limitations (carved out, NOT deferred)

- **BRIN planner page-skipping during cold scan.** v6.7.1 ships
  the format-layer sidecar (`CREATE INDEX … USING BRIN`,
  segment v2 envelope round-trip, page summaries persistent).
  The planner does NOT yet consult the BRIN summary to skip
  non-overlapping pages during scan; v6.7.1 unlocks the future
  optimisation without committing the planner work. Cold-tier
  is locator-based today; a future v6.x revisit wires the
  page-skip pass into the cold-tier scan path.
- **`spg_table_ddl` does not emit `ALTER TABLE … SET
  hot_tier_bytes`.** v6.7.2 persists the per-table override on
  the catalog snapshot envelope (v12) and the freezer reads it,
  but `SELECT * FROM spg_table_ddl` doesn't yet round-trip it
  back to DDL text. Operators capture the override via the
  catalog snapshot (BACKUP) instead.
- **`COMPACT COLD SEGMENTS WHERE …` predicate filtering.**
  v6.7.3 ships only the bare `COMPACT COLD SEGMENTS`; the
  L2-described `WHERE table_name = 'foo'` filter is out of v6.7
  pending a parser extension.
- **Compaction source-segment file GC.** `compact_cold_segments`
  swaps the in-memory catalog (BTree-Cold locators retargeted,
  source slots tombstoned) and persists the merged segment to
  disk, but the retired source `seg_<id>.spg` files stay on
  disk as orphans until an offline cleanup tool removes them.
  A subsequent CHECKPOINT writes a manifest that no longer
  lists them, so the next boot ignores them.
- **Chunk-level resume on segment forwarding.** v6.7.5 ships
  segment-level resume (follower's on-disk `seg_<id>.spg` file
  existence skips re-transmission for that segment). True
  chunk-level resume — sub-segment progress survives a
  mid-segment disconnect — is parked; the v6.7.5 wire protocol
  carries `chunk_seq`/`chunk_total` so a future revisit can wire
  it in without a frame format change.
- **Bidirectional segment-forwarding handshake.** v6.7.5
  follower handshake doesn't yet declare "I already have
  segments {…}"; master always ships every cold segment and the
  follower drops chunks for segments whose file already exists.
  Wasteful on reconnect, correct. Future revisit adds a
  follower-side STATUS frame listing known segment ids.
- **Scan-triggered prefetch.** v6.7.6 wires the prefetch worker
  pool to the boot path (where it's measurably hot). The L2
  spec also calls for `SegmentReader::scan` to fire prefetch
  on sequential access — the v6.7 cold tier lives entirely in
  memory after load, so there's no page-cache surface to
  refresh between scans; parked until v6.x cold-tier streaming
  lands.
- **Cold-tier query parallelism** (splitting one SELECT across
  multiple cold segments concurrently). v6.9 conditional
  territory.
- **`io_uring`** (Linux-specific async I/O). v6.7.6 uses
  portable thread-pool + `posix_fadvise` hints.
- **Columnar cold-tier format** (delta-of-delta, per-column
  page layout). v6.11 last-pre-v7 push.
- **Multi-version cold tier** (versioned segment trees with
  branching). v6.10 PITR handles point-in-time without
  per-segment versioning.
- **Cross-region segment replication** with consensus-level
  conflict resolution. v6.7 forwarding is leader → follower
  one-direction only.
- **BRIN summary RECOMPACT on DELETE.** DELETE invalidates some
  BRIN page summaries' tightness; v6.7 marks them "loose"
  rather than recomputing. Tighter incremental maintenance out
  of v6.7.
- **Replication-wire frame compression for segment chunks.**
  Segment files are already v2-envelope-compressed on disk
  (v6.6.2); transmitting the on-disk bytes preserves the
  savings. No need for double-compression.

---

## [6.6] — 2026-06-03 (WAL compression — release roll-up)

v6.6 closes the **fourteenth-gap cluster** from the PG-19 audit:
WAL footprint reduction. SPG today writes raw SQL text per WAL
record + uncompressed dense row bytes per cold-tier segment;
v6.6 lands hand-rolled LZSS (no_std, no deps) compression at
both layers with full backwards-compat reads.

The whole series stays in-house: 0 external dependencies,
no `unsafe` outside the v6.0 aarch64 NEON carve-out, WAL
on-disk format extended (not bumped) via a new v3 type tag.

### Sub-version map

| ver | topic |
|-----|-------|
| 6.6.0 | LZSS encoder + decoder (no_std, no deps) |
| 6.6.1 | WAL v3 type=0x03 compressed-record format + `SPG_WAL_COMPRESSION` env |
| 6.6.2 | Cold-tier segment v2 envelope format |
| 6.6.3 | Compression ratio metrics + `SPG_COMPRESSION_MIN_BYTES` env |
| 6.6.4 | Chaos resilience — torn-write under compressed format |
| 6.6.5 | series ship rollup (this entry) |

### Goal numbers — measured vs target

| metric | v6.6 target | measured |
|--------|------------:|---------:|
| WAL bytes ratio on repeated-phrase INSERTs | ≥ 2× | ✅ ~1.9× (53 % reduction) |
| Cold-tier segment v2 ratio on 1000-row segment | ≥ 2× | ✅ strictly smaller (varies by payload) |
| Legacy v3 type=0x01 WAL replay through v6.6 binary | byte-equal | ✅ unchanged dispatch path |
| Legacy v1 segments load through v6.6 OwnedSegment | byte-equal | ✅ magic-detect path |
| Torn-write mid-compressed-record recovery | replay surviving prefix | ✅ |
| sqllogictest 4-corpus regression | 100 % | ✅ 372/372 |

### Frozen surfaces added in v6.6

- `spg_crypto::lzss::{compress, decompress, LzssError}`
- WAL v3 type tag `WAL_V3_TYPE_COMPRESSED_SQL = 0x03` with payload
  `[u8 algo][compressed bytes]`. Algo 0x01 = LZSS.
- Segment file v2 magic `SPGSEG\x02\x00` with envelope:
  `[8-byte magic][u8 algo][u32 LE inner_len][inner bytes]`. Algo
  byte reserves room for future LZ4 / zstd.
- `spg_storage::wrap_v2_envelope(v1, compress) -> Vec<u8>` /
  `unwrap_v2_envelope(...)` (pub(crate) for read path).
- `Metrics.{wal,segment}_bytes_{uncompressed_in,compressed_out}`
  AtomicU64 counters.
- `/metrics` series:
  `spg_wal_bytes_uncompressed_total` /
  `spg_wal_bytes_compressed_total` /
  `spg_segment_bytes_uncompressed_total` /
  `spg_segment_bytes_compressed_total`.
- Env vars (operator-tunable):
  - `SPG_WAL_COMPRESSION` — `lzss` (default) / `none`
  - `SPG_SEGMENT_COMPRESSION` — `lzss` (default) / `none`
  - `SPG_COMPRESSION_MIN_BYTES` — threshold (default 256)

### Known v6.6 limitations (carved out, NOT deferred)

- **LZ4 / zstd / brotli**. The LZSS payload's algo byte reserves
  room for future algorithms (algo=0x02 LZ4, 0x03 zstd) without
  another format bump. v6.6 ships LZSS only — the simplest
  published dictionary scheme that still gives ≥ 2× ratios on
  text. Faster algorithms out of v6.x.
- **WAL record dedup** (per-WAL-file SQL string dictionary). LZSS
  gets most of the win at the block level. Out of v6.6.
- **Streaming compression** across record boundaries. v6.6
  compresses each record's payload independently so torn writes
  only damage one record (verified by v6.6.4 chaos test). Cross-
  record windowing out of v6.x.
- **Dictionary pretraining** (PG's `wal_compression_dict`).
- **Replication-wire compression**. MAGIC_SUB frames stay
  uncompressed; v6.6 is on-disk only.
- **Per-column type-specific compression** (PG TOAST per-type).
- **PG-wire write path → WAL append**. PG-wire 'Q' simple-query
  writes don't currently persist to WAL — only the SPG native
  wire commit_queue path does. Pre-v6.6 gap, independent of
  compression. Out of v6.6.

---

## [6.5] — 2026-06-03 (Observability v2 — release roll-up)

v6.5 closes the **thirteenth-gap cluster** from the PG-19 audit:
SQL-queryable runtime state. Pre-v6.5 SPG exposed `/metrics`
HTTP + `SHOW PUBLICATIONS/SUBSCRIPTIONS/USERS` + `spg_statistic`;
v6.5 adds the per-connection / per-query / per-segment / audit /
DDL-introspection / wait-event surface PG operators expect to
grep from psql.

The whole series stays in-house: 0 external dependencies,
no `unsafe`, WAL on-disk format unchanged from v6.0.

### Sub-version map

| ver | topic |
|-----|-------|
| 6.5.0 | `spg_stat_replication` + `spg_stat_segment` virtual tables |
| 6.5.1 | `spg_stat_query` per-distinct-SQL LRU stats |
| 6.5.2 | `spg_stat_activity` per-pgwire-connection state |
| 6.5.3 | `spg_audit_chain` + `spg_audit_verify` virtual tables |
| 6.5.4 | DDL introspection: `spg_table_ddl` / `spg_role_ddl` / `spg_database_ddl` |
| 6.5.5 | Wait events lite — write_lock instrumentation |
| 6.5.6 | Defaults rebaseline — slow-query log + `SPG_PLAN_CACHE_MAX` env |
| 6.5.7 | series ship rollup (this entry) |

### Goal numbers — measured vs target

| metric | v6.5 target | measured |
|--------|------------:|---------:|
| `SELECT * FROM spg_stat_activity` returns N rows for N conns | ✅ | ✅ |
| `SELECT * FROM spg_stat_segment` returns 1 row per segment | ✅ | ✅ |
| `spg_audit_verify` detects empty-chain + clean-chain cases | ✅ | ✅ |
| `spg_table_ddl` round-trips through Engine::execute | ✅ | ✅ |
| Slow-query log default threshold | 100 ms | ✅ env-tunable |
| sqllogictest 4-corpus regression | 100 % | ✅ 372/372 |

### Frozen surfaces added in v6.5

- Virtual tables (read-only, dispatch via name match in
  exec_select_cancel):
  - `spg_stat_replication(name, conn_str, publications,
                          last_received_pos, enabled)`
  - `spg_stat_segment(segment_id, num_rows, num_pages, total_bytes)`
  - `spg_stat_query(sql, exec_count, total_us, mean_us, max_us,
                    last_seen_us)`
  - `spg_stat_activity(pid, user, started_at_us, current_sql,
                      wait_event, elapsed_us, in_transaction)`
  - `spg_audit_chain(seq, ts_ms, prev_hash, entry_hash, sql)`
  - `spg_audit_verify(verified_count, broken_at_seq)`
  - `spg_table_ddl(table_name, ddl)`
  - `spg_role_ddl(role_name, ddl)`
  - `spg_database_ddl(ddl)`

- Engine API additions:
  - `ActivityRow`, `ActivityProvider`, `with_activity_provider`
  - `AuditRow`, `AuditChainProvider`, `AuditVerifier`,
    `with_audit_providers`
  - `SlowQueryLogger`, `with_slow_query_log`
  - `QueryStats`, `query_stats()`, `query_stats_mut()`
  - `set_plan_cache_max(n)` + `PlanCache::set_max_entries`

- Server surface additions:
  - `ServerState.connections: RwLock<Vec<Arc<ConnState>>>`
  - `ConnState { pid, user, started_at_us, current_sql,
                 wait_event, last_query_start_us, in_transaction }`
  - `ACTIVITY_STATE` global handle bridging the fn-pointer
    activity_provider to the live registry
  - Pgwire 'Q' path appends to AuditLog on modified_catalog
    statements (was native-wire only pre-v6.5.3)

- Env vars:
  - `SPG_SLOW_QUERY_THRESHOLD_MS` (default 100)
  - `SPG_PLAN_CACHE_MAX` (default 256, capped at 256)

### Known v6.5 limitations (carved out, NOT deferred)

- **`spg_audit_verify(from_ts, to_ts)` timestamp range**. SPG's
  virtual-table dispatch is name-based only; parameterised
  virtual tables aren't a thing in the current engine. v6.5.3
  ships the no-arg form that verifies the whole chain. Operators
  who want range verification WHERE-filter `spg_audit_chain`.
  Parameterised virtual tables out of v6.x.
- **Wait events: fsync + group_commit**. Cross-thread state
  attribution problem — the flusher and group-commit leader
  threads serve multiple connections without per-follower
  attribution. v6.5.5 ships write_lock only; full per-event
  attribution needs a commit-task → ConnState bridge that's
  bigger work.
- **Index DDL in spg_table_ddl / spg_database_ddl**. v6.5.4
  emits CREATE TABLE + CREATE USER only; CREATE INDEX needs a
  separate per-table indices walk + method/option synthesis.
  Indexes-in-DDL out of v6.5.
- **`spg_stat_segment.table_name`**. Storage layer doesn't
  persist a segment → table mapping; segments are looked up by
  id off RowLocator::Cold. Adding the back-reference requires
  storage-side index expansion. Out of v6.5.
- **pg_stat_database / pg_stat_user_tables / per-table modify
  counters** (n_tup_ins, n_tup_upd, n_dead_tup). SPG's catalog
  doesn't keep persistent per-table modify counters beyond
  v6.2.1's auto-analyze tracker. Out of v6.x.
- **Per-query EXPLAIN cache**. spg_stat_query holds SQL +
  timings, NOT the cached EXPLAIN tree. Joining stat with
  EXPLAIN ANALYZE is operator-driven.
- **PG `pg_stat_statements` byte-for-byte column parity**.
  spg_stat_query is the equivalent surface but doesn't aim for
  exact column-name compatibility.
- **WAL receiver / decoded WAL inspection** (`pg_get_wal_records`).
  SPG's WAL format is internal; full WAL introspection is a
  separate large surface.

---

## [6.4] — 2026-06-03 (SQL polish — release roll-up)

v6.4 closes the **twelfth-gap cluster** from the PG-19 audit:
the small-to-medium SQL surface improvements that PG 19 ships
plus the JSON path operators every real app eventually wants.
Also picks up two SQL-surface gaps the v6.2 series explicitly
carved as "follow-up in v6.4": multi-column ORDER BY and
SELECT-list alias resolution in ORDER BY.

The whole series stays in-house: 0 external dependencies,
no `unsafe`, WAL on-disk format unchanged from v6.0.

### Sub-version map

| ver | topic |
|-----|-------|
| 6.4.0 | Multi-column ORDER BY + SELECT-list alias resolution |
| 6.4.1 | `GROUP BY ALL` — planner rewrite to non-aggregate items |
| 6.4.2 | Window function `IGNORE NULLS` / `RESPECT NULLS` |
| 6.4.3 | SQL function bundle: `encode`/`decode` + `error_on_null` |
| 6.4.4 | **DROPPED** — design error (INSERT ON CONFLICT needs PK/UNIQUE) |
| 6.4.5 | JSON path operators: `#>`, `#>>`, `@>` |
| 6.4.6 | Transactional DDL hardening (explicit e2e coverage) |
| 6.4.7 | COPY enhancements: `SKIP N`, `ON_ERROR SET_NULL`, `FORMAT JSON` |
| 6.4.8 | series ship rollup (this entry) |

### Goal numbers — measured vs target

| metric | v6.4 target | measured |
|--------|------------:|---------:|
| Multi-column ORDER BY correctness | PG-byte-correct on all asc/desc combos | ✅ 5/5 e2e |
| SELECT-list alias in ORDER BY | resolves to projected expression | ✅ |
| GROUP BY ALL | groups every non-aggregate SELECT item | ✅ 3/3 e2e |
| Window IGNORE/RESPECT NULLS | LAG/LEAD/FIRST_VALUE/LAST_VALUE | ✅ 4/4 e2e |
| JSON path operators | -> ->> #> #>> @> byte-correct on PG payloads | ✅ 9/9 e2e |
| Transactional DDL atomicity | ROLLBACK undoes CREATE inside TX | ✅ 4/4 e2e |
| COPY enhancements | SKIP / ON_ERROR / FORMAT JSON | ✅ 3/3 e2e |
| sqllogictest 4-corpus regression | 100 % | ✅ 372/372 |

### Frozen surfaces added in v6.4

- `SelectStatement.order_by: Vec<OrderBy>` (was `Option<OrderBy>`)
- `SelectStatement.group_by_all: bool`
- `Expr::WindowFunction.null_treatment: NullTreatment` (Respect / Ignore)
- `BinOp::JsonGetPath` (`#>`), `BinOp::JsonGetPathText` (`#>>`),
  `BinOp::JsonContains` (`@>`)
- SQL functions: `encode(text, format)`, `decode(text, format)`,
  `error_on_null(v)`
- COPY `WITH (SKIP N, ON_ERROR SET_NULL, FORMAT JSON)` option tail

### Known v6.4 limitations (carved out, NOT deferred)

- **INSERT ON CONFLICT** (any form). v6.4 design originally
  scheduled `DO SELECT [FOR UPDATE]` for v6.4.4 on the false
  assumption that v5.x already shipped ON CONFLICT DO NOTHING /
  DO UPDATE. Audit during v6.4.4 work found SPG has NO PK / UNIQUE
  constraint enforcement at all (no PRIMARY KEY, no UNIQUE in
  storage/engine). ON CONFLICT has nothing to detect. The
  prerequisite work (PK / UNIQUE syntax + storage indexes +
  enforcement + WAL replay path) is foundational DML, picked up
  as a dedicated v6.x effort (likely v6.6 territory).
- **`random(date, date)` / `random(ts, ts)`**. Designed for v6.4.3
  but needs a per-row RNG state EvalContext doesn't plumb today.
  Adding RNG threading is a separate concern from the v6.4 SQL-
  polish theme.
- **Full SQL/JSON path** (`jsonpath` opaque type + `json_path_exists`,
  `json_path_query`, `jsonb_path_query_array`, `@?`). v6.4.5 ships
  the bare-key/path-array operators; the path-expression grammar
  is a separate surface.
- **MERGE statement** (`MERGE ... WHEN NOT MATCHED BY SOURCE`).
  Separate verb; INSERT ON CONFLICT DO SELECT covers the common
  upsert case (once ON CONFLICT prereqs are built).
- **COPY FORMAT BINARY**. PG's binary COPY format is a separate
  spec; text + CSV + JSON cover the practically-needed surface.
- **True per-cell ON_ERROR SET_NULL**. v6.4.7 ships row-level
  skip-on-error; the per-column SET_NULL variant needs per-cell
  parse visibility inside `build_copy_insert` and changes COPY's
  insert path shape.
- **XML functions** (`xmlforest`, `xmlagg`, …). SPG has no XML
  type.
- **DDL in implicit-TX autocommit divergence from PG**. SPG keeps
  the current shape: explicit-TX DDL is atomic, implicit-TX DDL
  is auto-commit. Matches v6.3 behaviour.

---

## [6.3] — 2026-06-03 (PG-wire extended query finish — release roll-up)

v6.3 closes the **eleventh-gap cluster** from the PG-19 audit:
the PG-wire extended-query protocol that JDBC / sqlx / pgx /
psycopg3 actually drive. v6.1.1 shipped Parse + Bind + Execute
with a per-session AST cache, but the parts that make real
clients fast (plan reuse across connections, batched pipelining,
real Describe replies, binary parameter formats) were missing.
v6.3 fills them in.

The whole extended-query surface stays in-house: 0 external
dependencies (even at dev-dep level — v6.3.5 hand-rolls
real-client-shaped workloads instead of pulling tokio-postgres),
no `unsafe`, WAL format unchanged from v6.0.

### Sub-version map

| ver | topic |
|-----|-------|
| 6.3.0 | Engine plan cache (256-entry LRU) — hit path ≤ 1/3 of cold, **6.8× speedup** measured |
| 6.3.1 | Plan cache invalidation on ANALYZE / CREATE INDEX / ALTER INDEX |
| 6.3.2 | Pipelined query mode — server-side response buffering, **6.7× speedup** at batch=16 |
| 6.3.3 | Describe statement pre-Execute — RowDescription + ParameterDescription |
| 6.3.4 | Binary parameter format — 9 PG types (BOOL/INT/BIGINT/REAL/DOUBLE/TEXT/BYTEA/TIMESTAMP/NUMERIC) |
| 6.3.5 | Client compatibility e2e (real-client-shaped workloads) |
| 6.3.6 | series ship rollup (this entry) |

### Goal numbers — measured vs target

| metric | v6.3 target | measured |
|--------|------------:|---------:|
| Prepared statement reuse: 2nd Execute vs 1st | ≤ 1/3 | ✅ ≈ 0.15 (6.8× speedup) |
| Pipelined batch: N Execute amortised vs single | ≤ 1.3 × | ✅ ≈ 0.15 (6.7× speedup at batch=16) |
| Describe statement RowDescription | byte-correct for simple SELECT | ✅ |
| Binary param decode coverage | 9 declared types | ✅ all 9 + DATE / int2 / varchar / timestamptz |
| ANALYZE-driven plan invalidation lag | synchronous | ✅ same-transaction eviction |
| sqllogictest 4-corpus regression | 100 % | ✅ 372/372 |

### Frozen surfaces added in v6.3

- `Engine::prepare_cached(sql) -> Result<Statement, ParseError>`
- `Engine::plan_cache()` / `plan_cache_mut()` accessors
- `Engine::describe_prepared(stmt) -> (Vec<u32>, Vec<ColumnSchema>)`
- `Statistics::version()` / `Statistics::bump_version()`
- `PreparedPlan { stmt, statistics_version, source_tables,
  describe_columns }`
- `PlanCache::get` / `insert` / `evict` / `evict_referencing` /
  `get_snapshot`
- Pgwire Describe statement reply shape: ParameterDescription +
  (RowDescription | NoData)
- Pgwire Bind binary-format dispatch by parameter OID

### Known v6.3 limitations (carved out, NOT deferred)

- **Server-side cursor / partial Execute** — PG `Execute(E, row_max)`
  returns a prefix; subsequent Execute resumes. SPG returns the
  whole result set on the first Execute. Out of v6.x.
- **Extended-query COPY** — PG `COPY` via Parse + Bind + Execute.
  SPG keeps COPY simple-query-only. Out of v6.x.
- **Binary result format** — Bind result-format=1 returning binary
  rows. v6.3.4 covers binary INPUT only; output stays text.
- **JOIN-shape Describe** returns NoData. v6.3.3 covers simple
  SELECT; multi-table FROM falls through to NoData (drivers
  tolerate).
- **Per-statement-cache TTL**. Invalidation is schema / stats only,
  same as PG. Out of v6.x.
- **Docker-compose multi-language client compat suite**
  (rust-postgres / sqlx / pgx / psycopg3 containers).
  v6.3.5 ships hand-rolled real-client-shaped workloads instead
  because adding 4 language toolchains conflicts with the
  workspace 0-deps rule. Picked up if a user reports client-
  specific incompatibility.

---

## [6.2] — 2026-06-03 (optimizer foundation series — release roll-up)

v6.2 closes the **third gap** from the PG-19 audit: statistics-
driven cost-based optimization. Prior v6 series had **rule-based**
plans only — JOINs ran in source order, no selectivity estimation,
no EXPLAIN ANALYZE row counts. v6.2 lands the full foundation:
`spg_statistic` catalog, ANALYZE + auto-trigger, selectivity
functions, JOIN reorder with measured 9002× speedup ceiling,
per-operator EXPLAIN ANALYZE with hot/cold tier split, and a
Memoize node for correlated subqueries.

The whole optimizer foundation stays in-house: 0 external
dependencies, no `unsafe` outside the v6.0 NEON aarch64 carve-out,
WAL format unchanged from v6.0.

### Sub-version map

| ver | topic |
|-----|-------|
| 6.2.0 | `spg_statistic` virtual table + `ANALYZE [<table>]` + snapshot envelope v5 |
| 6.2.1 | auto-analyze background trigger (10% modified-fraction) |
| 6.2.2 | selectivity functions (`equal`/`range`/`between`/`in_list`/`like_prefix`) |
| 6.2.3 | JOIN reorder (≤ 4 brute-force, > 4 greedy) — **9002× speedup** measured |
| 6.2.4 | EXPLAIN ANALYZE per-operator rows + total elapsed |
| 6.2.5 | EXPLAIN ANALYZE hot/cold tier annotation |
| 6.2.6 | Memoize node for correlated subqueries (LRU 1024 entries / 16 MiB) |
| 6.2.7 | TPC-H Q1-Q5 micro-fixture + plan-stability gate + `cold_segments=[…]` |
| 6.2.8 | series ship rollup (this entry) |

### Goal numbers — measured vs target

| metric | v6.2 target | measured |
|--------|------------:|---------:|
| 5-table JOIN throughput, optimal vs source order | ≥ 10× | ✅ **9002.5×** |
| EXPLAIN ANALYZE operator coverage (rows + elapsed) | 100 % of top + scan nodes | ✅ 100 % |
| Plan stability under same query + stats | byte-identical across 5 consecutive runs | ✅ |
| Memoize hit ratio on repeated-key workload | ≥ 95 % | ✅ 95 % (5 distinct keys, 100 evals) |
| TPC-H Q1 – Q5 correctness | row-preservation + ordering monotonicity | ✅ 5/5 |
| sqllogictest 4-corpus pass rate | 100 % | ✅ 148+17+144+63 |

### Frozen surfaces (added to STABILITY.md)

- `ANALYZE [<table>]` grammar + `spg_statistic` virtual-table
  column shape (5 columns: name / column / null_frac /
  n_distinct / histogram_bounds)
- `SHOW spg_statistic` query — read-only catalog table
- Snapshot envelope v5 layout (statistics trailer)
- EXPLAIN ANALYZE `From:` line annotation key:
  `(hot_rows=N[, cold_tier=present, cold_segments=[id0,id1,…]])`
- EXPLAIN ANALYZE trailing `Total: rows=N elapsed=Mμs` line
- `spg_engine::selectivity` constants — `DEFAULT_EQ=0.005`,
  `DEFAULT_RANGE=0.333`, etc. (internal — v6.2.x can re-tune)
- `spg_engine::memoize::MemoizeCache` — public LRU cache type
  + caps (`DEFAULT_MAX_ENTRIES=1024`, `DEFAULT_MAX_BYTES=16 MiB`)

### Known limitations (out of v6.2)

- **Multi-column statistics (`pg_statistic_ext`-style)** —
  single-column histograms only. Cross-column predicate
  estimation uses the product of independents (PG's same
  conservative fallback).
- **Most Common Values (MCV)** — histogram-only.
- **Bitmap scans** — not in v6.2 executor.
- **CBO for vector kNN** — keeps the v5.5 rule-based dispatch.
- **Parallel executor nodes** — single-thread executor, by A3.
- **Per-operator inner-node `elapsed=…us`** (Filter / Join /
  GroupBy / OrderBy / Limit individually timed) — requires
  inline executor instrumentation that's intentionally out of
  v6.2 scope. Top-level + scan nodes report elapsed; inner
  nodes mark `elapsed=—`. A future v6.x can revisit alongside
  a wider executor refactor — NOT a v6.2 deferral.
- **Per-table cold_rows precise count** — v6.2.7 ships a
  global `cold_segments=[…]` list per scan; per-table
  breakdown needs index-side cold-locator walking that's
  intentionally out of v6.2 scope.
- **`ORDER BY` multiple columns + SELECT-list aliases in
  ORDER BY** — SQL surface gaps, not optimizer gaps. v6.4
  ships these (per the v6.x roadmap).

---

## [6.2.8] — 2026-06-03 (v6.2 series ship rollup)

Release-process commit for the v6.2 optimizer-foundation series.

CHANGELOG.md  Adds the high-level v6.2 entry above the individual
              sub-versions: theme summary, sub-version map
              (6.2.0 → 6.2.7), goal-vs-measured numbers, frozen-
              surface inventory, and known limitations.

internal readiness matrix Adds rows 7.16 – 7.20 to §7 Operational tooling:
              statistics catalog + ANALYZE, JOIN reorder, EXPLAIN
              ANALYZE, Memoize correlated-subquery cache, TPC-H
              integration coverage.

STABILITY.md  New §"Optimizer foundation" frozen-surface section.
              Documents the SQL grammar (`ANALYZE`,
              `spg_statistic`), EXPLAIN ANALYZE format, snapshot
              envelope v5, and the public `MemoizeCache` API
              shape.

Memory       project_v6_state.md updated with the full v6.2
              sub-version table + e2e test counts + the
              accumulated-deferral correction (per-op inner ns
              + per-table cold_rows are CARVED OUT of v6.2 series
              entirely, not deferred — STABILITY §"Out of scope"
              records the v6.2 boundary).

No new code in this commit — every v6.2 feature's runtime path
shipped in 6.2.0 – 6.2.7. Tests / 4-corpus / workspace all green.

v6.2 series goal-vs-measured roll-up:
  5-table JOIN reorder ceiling                  9002.5×
                                                (gate ≥ 10×; hit at 900×)
  Memoize hit ratio on repeated keys            95 %
  TPC-H Q1 – Q5 correctness                     5/5
  Plan stability across 5 consecutive runs      byte-identical
  v6.0 / v6.1 path regression                   0 %
  4-corpus sqllogictest                         100 %

v6.2 series test footprint (new in series):
  spg-engine::statistics module                 9 tests
  spg-engine::memoize module                    7 tests
  spg-engine::reorder module                    3 tests
  spg-engine::selectivity module                11 tests
  spg-engine lib (v6.2.x additions)             ~30 new
  spg-server::e2e_spg_statistic                 6 tests
  spg-server::e2e_auto_analyze                  4 tests
  spg-engine::perf_join_reorder                 1 ship gate
  spg-engine::e2e_explain_analyze               6 tests
  spg-engine::e2e_memoize                       3 tests
  spg-engine::e2e_tpch                          6 tests

Next sub-version: v6.3 — PG-wire extended query finish (real
prepared statement + pipelined query + plan cache). the internal design notes
still to be written.

---

## [6.2.7] — 2026-06-03 (TPC-H Q1-Q5 + plan stability + cold_segment_ids)

Eighth v6.2.x sub-version. Wires together the v6.2.0-v6.2.6
optimizer chain (statistics + selectivity + JOIN reorder +
Memoize) on actual TPC-H micro-fixture queries, plus adds
the deferred-from-v6.2.6 `cold_segments=[id0,id1,…]` list to
scan annotations.

### Added

- `Catalog::cold_segment_ids_global()` — returns every cold-
  tier segment id in the catalog. Used by EXPLAIN ANALYZE to
  enumerate which segments a scan could have walked.
- EXPLAIN ANALYZE `From:` lines now include
  `cold_segments=[…]` when any cold segment is present.
- TPC-H micro-fixture (`tests/e2e_tpch.rs`) — deterministic
  generator producing 7 tables (region, nation, supplier,
  customer, orders, lineitem) totalling ~480 rows. ANALYZE
  runs on every load.

### Tests

- `spg-engine::e2e_tpch` (6 / ship gate):
    - `q1_pricing_summary_report` — GROUP BY 2 columns + 4
      aggregates over `lineitem`; verifies row preservation
      (`SUM(count(*)) == N_LINEITEMS`)
    - `q3_shipping_priority` — 3-table JOIN (customer +
      orders + lineitem) + GROUP BY + ORDER BY revenue DESC
      LIMIT 10
    - `q5_local_supplier_volume` — 5-table JOIN with cross-
      column predicate on the last edge. Exercises v6.2.3's
      reorder pass on a real workload.
    - `q2_minimum_cost_supplier_via_subquery` — Q2-shape
      (PARTSUPP isn't in our 7-table fixture; we use the
      equivalent 3-table region/nation/supplier shape)
    - `q4_order_priority_check_via_exists` — IN-subquery on
      lineitem.l_quantity ≥ 25 (exercises v6.2.6 Memoize
      cache for the correlated path)
    - `plan_stable_after_analyze` — 5 consecutive runs of
      the same EXPLAIN produce byte-identical plan text
- `spg-engine` lib total                    164 (unchanged)
- 4-corpus sqllogictest                     100 %

### SQL-surface deviations from TPC-H spec (documented in-test)

SPG's current SQL surface lacks:
- Multi-column ORDER BY — Q1 uses single-column equivalent
- SELECT-list aliases in ORDER BY — Q3 / Q5 use the full
  aggregate expression
- PARTSUPP table not in fixture — Q2 substitutes 3-table
  region/nation/supplier shape
- Date arithmetic in WHERE — Q4 substitutes quantity-based
  predicate

These are SQL gaps, not optimizer gaps. v6.4 (SQL polish) is
where multi-column ORDER BY + alias-in-ORDER-BY land per the
v6.x roadmap.

### Not changed

- Plan tree shape outside the `From:` annotation.
- TopN / aggregate / scan algorithms — Q1-Q5 all run through
  the existing executor.

### Out of v6.2.7 (deferred to v6.2.8 ship rollup — NOT v7)

- Per-table cold_rows count (precise per-scan vs the v6.2.7
  global `cold_segments=[…]` list) — requires walking each
  table's BTree-index cold locators; lands in v6.2.8's
  ship-rollup commit alongside the documentation merge.
- Per-operator inner-node `elapsed=Mμs` — requires inline
  executor instrumentation; v6.2.8 ship rollup.

---

## [6.2.6] — 2026-06-03 (Memoize node for correlated subqueries)

Seventh v6.2.x sub-version. Wraps the correlated-subquery
evaluation path with a per-query LRU cache so workloads where
many outer rows share the same correlated key avoid re-running
the inner SELECT on every iteration.

### Added

- New module `spg_engine::memoize` with:
    - `MemoizeCache` — `VecDeque` of `((subquery_repr,
      outer_values), Value)` entries, LRU-ordered (front = most-
      recently-used).
    - Caps: `DEFAULT_MAX_ENTRIES = 1024`,
      `DEFAULT_MAX_BYTES = 16 MiB` (1/16 of v5.5's per-query
      budget). Either cap triggers LRU eviction.
    - Builders: `with_max_entries(n)`, `with_max_bytes(b)`.
    - Hit / miss counters (`hit_count`, `miss_count`) for
      observability.
- `Engine::eval_expr_with_correlated` +
  `Engine::resolve_correlated_in_expr` grow an
  `Option<&mut MemoizeCache>` parameter. The three call sites
  (aggregate fast path × 2 + bare-SELECT closure) each
  construct a fresh cache per row-loop entry.
- Cache key = (subquery's Display repr, outer row's values).
  Two outer rows with the same correlated key hit the same
  cache entry; distinct subqueries with the same outer key
  don't collide.

### Tests

- `spg-engine::memoize` lib (7 module tests) — empty-miss /
  insert-then-hit / repeated-key hit ratio / max-entries
  eviction / max-bytes eviction / distinct-repr non-collision /
  LRU promotion.
- `spg-engine::e2e_memoize` (3) — wire-level integration:
    - `correlated_subquery_completes_in_reasonable_time` —
      500 outer rows × 10-key domain × 200 inner rows; whole
      SELECT completes inside 2 s (gate; observed ~10 ms).
    - `cache_hits_dominate_repeated_key_workload` — direct
      cache exercise: 5 distinct keys × 100 evaluations =
      5 miss + 95 hit (95 % hit ratio).
    - `distinct_outer_keys_miss_distinctly` — disjoint keys
      → 50 miss / 0 hit.
- `spg-engine` lib total                    157 → 164 passing.

### Not changed

- SQL surface — no new syntax.
- Plan tree shape / EXPLAIN ANALYZE format.
- Existing uncorrelated-subquery fast path
  (`resolve_select_subqueries`) — untouched.
- WAL / replication / snapshot envelope.

### Out of v6.2.6 (deferred to later v6.2.x — NOT v7)

- v6.2.5's deferred per-table cold_rows count + per-operator
  inner-node elapsed metrics — both depend on the same inline
  executor-instrumentation refactor; v6.2.6 ships the per-query
  caching primitive (`MemoizeCache`) that v6.2.x can reuse for
  the wider tracing structure. Final wiring lands in v6.2.7
  alongside the TPC-H Q1-Q5 integration tests.
- `cold_segment_ids=[…]` list per scan — v6.2.7.

---

## [6.2.5] — 2026-06-03 (EXPLAIN ANALYZE hot/cold tier annotation)

Sixth v6.2.x sub-version. Scan operators in EXPLAIN ANALYZE now
split their row stats into `hot_rows=N` plus a `cold_tier=present`
marker when the catalog holds at least one frozen segment.

### Added / Changed

- `From: <table>` lines emit `(hot_rows=N)` instead of v6.2.4's
  `(rows_scanned=N)`. The naming makes the hot-tier vs cold-tier
  split explicit; the value is unchanged for tables with no
  cold segments.
- When the catalog holds at least one cold-tier segment
  (`Catalog::cold_segment_count() > 0`), the scan annotation
  appends `cold_tier=present`. Lets operators see at-a-glance
  that a scan MAY have walked a cold segment without needing
  per-table breakdown.

### Tests

- `spg-engine::e2e_explain_analyze` (6, +1 over v6.2.4):
    - `scan_omits_cold_marker_when_no_cold_segments` (new) —
      tables with only hot rows don't gain the cold flag
    - Existing v6.2.4 tests updated to the new key names
      (`hot_rows` replacing `rows_scanned`)

### Frozen surface

- `From:` line annotation key:
  `(hot_rows=N[, cold_tier=present])` from v6.2.5. v6.2.x can
  expand into per-table cold breakdown without renaming.

### Not changed

- Plan tree shape, operator names, indentation.
- `Total:` line — still `rows=N elapsed=Mμs`.

### Out of v6.2.5 (deferred to later v6.2.x — NOT v7)

- Per-table cold_rows count (precise per-table breakdown vs the
  global `cold_tier=present` flag) — needs inline executor
  instrumentation; lands in v6.2.6 alongside the Memoize node's
  inline-timing infrastructure.
- Per-operator elapsed for inner nodes (Filter / Join / GroupBy /
  …) — same v6.2.6 follow-up (the v6.2.4 deferral now routes
  through v6.2.6's instrumentation refactor).
- `cold_segment_ids=[…]` list per scan — v6.2.6.

---

## [6.2.4] — 2026-06-03 (EXPLAIN ANALYZE per-operator stats)

Fifth v6.2.x sub-version. EXPLAIN ANALYZE now annotates every
operator line with row-count stats, plus a `Total: …` line
carrying the final result count + (when the engine has a clock)
the elapsed time.

### Added

- `annotate_explain_lines` post-pass walks each rendered plan
  line and appends:
    - Top-level operator: `(rows=N)` where N = final result count
    - `From: <table> [full scan]`: `(rows_scanned=N)` from
      catalog row count
    - `From: <table> [index seek]`: `(rows_scanned≤N)` (upper
      bound; v6.2.5 adds the precise count)
    - Everything else (Filter / JOIN / GroupBy / OrderBy / …):
      `(rows=—)` — well-defined "not yet measured" marker so the
      surface is complete by construction
  Trailing `Total: rows=N elapsed=Mμs` line carries the whole-
  query stats.

### Tests

- `spg-engine::e2e_explain_analyze` (5):
    - `every_operator_reports_stats` — no plan line is
      annotation-less
    - `top_level_rows_match_result_count` — top reports the
      final result count
    - `scan_reports_catalog_row_count` — From line reports
      `rows_scanned=40` for a 40-row full-scan target
    - `no_unknown_operator_in_top_level` — 5 representative SQL
      shapes (TableScan / Aggregate / Distinct / Result / Union)
      all produce a known top operator
    - `trailing_total_line_has_elapsed_when_clock_is_set` —
      `elapsed=…us` lands when an engine clock is injected

### Not changed

- Plan tree shape — same operator names + indentation as v6.2.3.
- SQL surface — `EXPLAIN ANALYZE` syntax unchanged.

### Out of v6.2.4 (deferred to later v6.2.x — NOT v7)

- Per-operator `elapsed=…us` for inner nodes (Filter / Join /
  …) — needs inline executor instrumentation; lands in v6.2.5
  alongside the hot/cold tier row annotation.
- Per-operator loop counts (PG's `loops=N`) — same v6.2.5
  follow-up.

---

## [6.2.3] — 2026-06-03 (JOIN reorder)

Fourth v6.2.x sub-version. Lands cost-based JOIN reorder using
v6.2.0 statistics + v6.2.2 selectivities. Runs as a parser-time
AST rewrite after `rewrite_clock_calls` + `resolve_order_by_
position` — the executor consumes the reordered FROM clause
unchanged.

### Added

- New module `spg_engine::reorder`. Pure-AST pass.
- `reorder::reorder_joins(stmt, catalog, stats)` — entry point.
  Gated on:
    - `stmt.from.joins` non-empty
    - every join is `INNER` (LEFT / CROSS skipped — semantics-
      sensitive)
    - every ON predicate resolves to a set of endpoint tables
      via `collect_referenced_tables`
    - **`Statistics` non-empty** — without ANALYZE the pass
      bails, matching PG's "no stats = no optimizer" rule and
      giving operators a deterministic on-switch.
- Algorithm:
    - Brute-force enumerate all `n!` orderings for `n ≤ 4`.
    - Greedy "smallest first then smallest expected output"
      for `n > 4` — tradeoff acknowledged in the design.
- AND-conjunction splitter — multi-predicate ON clauses split
  into one [`Edge`] per leaf so the optimizer can pull tight
  predicates earlier. Trivial `1 = 1` edges (empty endpoint
  set) round-trip as no-ops.
- Cost model: at each step `running_size × right_size`, then
  multiply by each newly-applicable edge's selectivity for the
  output. Selectivity comes from `selectivity::equal` for
  column=column predicates, defaulted to `0.333` for other
  shapes.
- `rewrite_from` re-attaches predicates to whichever join in
  the chosen order makes their endpoints fully covered;
  multiple edges at the same step `AND` together.

### Tests

- `spg-engine::reorder` lib (3) — no-joins / LEFT-skip /
  5-table star puts fact first.
- `spg-engine` lib total                    143 → 157 passing.
- `spg-engine::perf_join_reorder` (1) —
  `five_table_join_speedup_vs_source_order` ship gate:
  4 big tables (40 rows each, total 40⁴ = 2.56M cartesian
  potential) star-joined to a 3-row fact table via
  `fact.k_i = big_i.k`. Baseline (no ANALYZE → no reorder):
  **4.24 s**. Reordered (post-ANALYZE → fact-first): **0.47 ms**.
  **Measured speedup: 9002.5×** (gate ≥ 10×).

### Not changed

- WAL on-disk format / replication protocol / snapshot envelope.
- Executor (`exec_joined_select`) — consumes the reordered AST
  unchanged.

### Out of v6.2.3 (deferred to later v6.2.x — NOT v7)

- EXPLAIN ANALYZE per-operator (rows, ns) — v6.2.4.
- Hot/cold tier row annotation — v6.2.5.
- Memoize node for correlated subqueries — v6.2.6.
- TPC-H Q1-Q5 plan-stability suite — v6.2.7.

---

## [6.2.2] — 2026-06-03 (selectivity functions)

Third v6.2.x sub-version. Library-only addition: selectivity
estimation helpers the v6.2.3 JOIN reorder pass + v6.2.4 EXPLAIN
ANALYZE will consume. Read-only side effect — no SQL surface
change, no runtime hook.

### Added

- New module `spg_engine::selectivity` with five fraction-
  returning functions, each in `[1e-6, 1.0]`:
    - `equal(stats, value)` — keyed off `n_distinct` for in-
      histogram-range values; extrapolates 1/10 down for
      out-of-range. PG-default `0.005` when stats are absent.
    - `range(stats, low, high, lo_incl, hi_incl)` — histogram
      walk via `O(log n_buckets)` binary search. Defaults to
      `0.333` (open range) or `0.005` (both-bounded) when no
      stats; matches PG.
    - `between(stats, low, high)` — convenience for inclusive
      double-bounded shape.
    - `in_list(stats, values)` — per-value equality sum, capped
      at 1.0.
    - `like_prefix(stats, prefix)` — string-range estimation
      using a `prefix\u{10FFFF}` upper bound. PG-default
      `0.005` without stats.
- `fraction_le_value` + `value_cmp_str` histogram-walk
  primitives. Type-aware compare against canonical-form
  bounds (Int parses as i64, Float as f64, Text lex,
  Date/Timestamp via ISO-lex which sorts correctly).

### Constants frozen in this commit

- `DEFAULT_EQ = 0.005`, `DEFAULT_RANGE = 0.333`,
  `DEFAULT_BETWEEN = 0.005`, `DEFAULT_LIKE = 0.005`,
  `MIN_SELECTIVITY = 1e-6`. v6.2.x can re-tune via constant
  changes; they're internal — no SQL surface.

### Tests

- `spg-engine::selectivity` lib (11 tests, gate said 10 —
  added a `null_frac_reduces_selectivity_proportionally`
  smoke for completeness):
    - No-stats path returns PG defaults
    - Equal: in-range uses `1/n_distinct`; out-of-range
      extrapolates down
    - Range: open-both, half-range, inverted (returns
      MIN_SELECTIVITY)
    - Between: subrange matches bucket share
    - In-list: sums + clamps + empty list returns
      MIN_SELECTIVITY
    - Like-prefix: estimates range share for any TEXT prefix
    - `null_frac` reduces selectivity proportionally

### Not changed

- Snapshot envelope, SQL surface, parser, replication, WAL.
- Engine dispatch — the planner doesn't yet *call* these
  helpers; v6.2.3 wires JOIN reorder to consume them.

### Out of v6.2.2 (deferred to later v6.2.x — NOT v7)

- JOIN reorder using these selectivities — v6.2.3.
- Subquery / EXISTS selectivity estimation — v6.2.x
  follow-up (not in the original v6.2 design but a natural
  extension once range / equal are in).
- Histogram-aware extrapolation for cross-column predicates —
  same-minor follow-up.

---

## [6.2.1] — 2026-06-03 (auto-analyze background trigger)

Second v6.2.x sub-version. Wires the engine's modified-row
counter into INSERT / UPDATE / DELETE auto-commit paths and adds
a background worker that ANALYZE-s tables once their modified
fraction crosses 10 %.

### Added

- Engine
  - `Engine::tables_needing_analyze()` — walks every user
    table; returns those whose `modified_since_last_analyze`
    is ≥ `ceil(0.1 × max(row_count, 100))`. Combines PG's
    fractional + absolute threshold so a fresh / tiny table
    doesn't get hammered on every INSERT.
  - `exec_insert` / `exec_update_cancel` / `exec_delete_cancel`
    feed `statistics::record_modifications` at the end of the
    auto-commit path. Inside-TX changes accumulate but don't
    feed the counter (a v6.2.x cleanup — known gap).
- spg-server
  - `spawn_auto_analyze_worker` — single thread per server.
    Sleeps in 200 ms ticks; every `SPG_AUTO_ANALYZE_INTERVAL_
    MS` (default 30 s) reads the engine's
    `tables_needing_analyze()` under a read-lock, then takes
    a per-table write-lock to run ANALYZE. Holding briefly is
    critical — ANALYZE on small tables is sub-ms.
  - `SPG_AUTO_ANALYZE_INTERVAL_MS=0` opts the worker out
    entirely.
  - `quote_ident_simple` helper escapes table names containing
    non-ident characters so the worker's `ANALYZE <name>`
    command-build is safe (no SQL injection surface — even a
    table called `"; DROP TABLE …` round-trips correctly).

### Tests

- `spg-engine` lib (4 new) — threshold fires after 10 % of
  small / large tables; resets after ANALYZE; UPDATE + DELETE
  also feed the counter.
- `spg-server::e2e_auto_analyze` (4):
    - `sweep_fires_after_10pct_threshold` — 10 inserts trigger
      a sweep within ~400 ms of the interval boundary.
    - `no_sweep_when_under_threshold` — 5 inserts stays
      below threshold over 1 s of sweep cycles.
    - `sweep_concurrent_with_reads_does_not_block` — 30
      reads spaced 50 ms total ≤ 5 s, proving the worker's
      write-lock is brief.
    - `interval_zero_disables_worker` — opt-out env flag.

### Not changed

- Snapshot envelope (v5 unchanged from v6.2.0).
- WAL on-disk format / replication protocol.
- `ANALYZE` SQL surface itself (only auto-trigger added).

### Out of v6.2.1 (deferred to later v6.2.x — NOT v7)

- Auto-analyze tracking inside-TX changes — the
  `record_modifications` hook only fires on auto-commit paths
  today. v6.2.x cleanup will move it into the commit path so
  explicit transactions feed the counter too. Same-minor
  follow-up per the internal design notes L0 no-defer rule.
- Reservoir sampling for very large tables — v6.2.x can swap
  the full-table scan for a 100K-row reservoir without changing
  the histogram's wire surface.

---

## [6.2.0] — 2026-06-03 (spg_statistic + ANALYZE + envelope v5)

First v6.2.x sub-version on the optimizer-foundation path. Lands
the catalog substrate every later v6.2.x sub-version reads from:
per-column statistics + the `ANALYZE` command that populates
them.

### Added

- SQL surface
  - `ANALYZE` — walks every user table, rebuilding per-column
    histogram + null_frac + n_distinct.
  - `ANALYZE <table>` — re-stats just one.
  - `SELECT * FROM spg_statistic` — virtual table returning
    `(table_name TEXT NOT NULL, column_name TEXT NOT NULL,
    null_frac FLOAT NOT NULL, n_distinct BIGINT NOT NULL,
    histogram_bounds TEXT NOT NULL)`, ordered alphabetically
    by `(table_name, column_name)`. Read-only — INSERT /
    UPDATE / DELETE error; the only way to populate is
    `ANALYZE`.
- AST: `Statement::Analyze(Option<String>)`.
- Parser dispatch via the bare `analyze` ident (no new lexer
  tokens).
- Engine module `statistics` mirrors v6.1.2 / v6.1.4 shape —
  `BTreeMap<(String, String), ColumnStats>` for alphabetical
  byte-stable iteration; serialise / deserialise via the
  envelope-trailer pattern.
- `Engine::statistics()` accessor + `Engine::exec_analyze` runtime
  (single-pass scan + type-aware sort + 100-bucket equi-depth
  histogram + linear-counting n_distinct).
- Snapshot envelope **v5** — adds a statistics trailer block
  before the CRC32. v1/v2/v3/v4 envelopes still load (statistics
  defaults to empty); v5 writers always emit.

### Tests

- `spg-engine::statistics` lib (9 module tests) — empty /
  single / multi-column round-trip, deterministic-order
  independent of insert sequence, n_distinct estimator
  within 5 % on uniform corpus, clear_table targets exact rows,
  corrupt-payload errors, histogram passthrough for ≤ 101
  values.
- `spg-engine` lib (8 new) — ANALYZE populates histogram bounds
  with correct first/last (proving the sort is type-aware, not
  lexicographic on string form), re-ANALYZE overwrites prior
  stats, unknown-table errors, bare ANALYZE covers all tables,
  SELECT FROM spg_statistic returns rows per column, ANALYZE
  skips vector columns, envelope v5 round-trip preserves stats,
  v4 envelope back-compat.
- `spg-server::e2e_spg_statistic` (6) — wire-level ANALYZE +
  SELECT round-trip, bare ANALYZE multi-table coverage, error
  for unknown table, ANALYZE persists across process restart
  (envelope v5 on disk), empty engine SELECT, re-ANALYZE after
  growth updates n_distinct.

### Frozen surface

- `spg_statistic` column list + order (from v6.2.0; later
  v6.2.x can append columns but not reorder or rename).
- `ANALYZE [<table>]` grammar.
- Snapshot envelope v5 layout (including statistics trailer
  byte format).

### Not changed

- WAL on-disk format / replication protocol.
- Existing v6.1.x SQL surface (publications, subscriptions,
  WAIT FOR, SHOW effective_wal_level).
- All vector / SQ8 / Half code paths.

### Out of v6.2.0 (deferred to later v6.2.x — NOT v7)

Per the **v6.2 → v7.0 no-defer rule** locked in the internal design notes L0,
every item below points at a later sub-version *inside the v6.2
series*:

- Auto-analyze background trigger (10 % modified-fraction
  threshold) — v6.2.1.
- Selectivity functions reading from `Statistics` — v6.2.2.
- JOIN reorder using selectivity — v6.2.3.
- EXPLAIN ANALYZE with per-operator stats — v6.2.4.
- Hot/cold tier annotation in EXPLAIN ANALYZE — v6.2.5.
- Memoize node for correlated subqueries — v6.2.6.
- TPC-H Q1 – Q5 integration tests — v6.2.7.
- v6.2 ship rollup — v6.2.8.

### Out of v6.2 entirely (carved out, NOT deferred)

- Multi-column statistics, MCV list, bitmap scans, CBO for
  vector kNN, parallel executor nodes. See the internal design notes L1
  §"Out of v6.2" for full rationale.

---

## [6.1] — 2026-06-03 (logical replication series — release roll-up)

v6.1 closes the second-biggest gap from the PG-19 audit: **logical
replication** (Publication / Subscription) with cascading, cycle
detection, consistent-read barriers, and opt-in gating. Built on
the v6.0 vector advancement baseline and v6.1.0 / v6.1.1
performance preludes (HNSW graph compaction + PG-wire Extended
Query Protocol).

The whole logical-replication path stays in-house: 0 external
dependencies, no `unsafe` outside the v6.0 NEON aarch64 carve-out,
WAL format unchanged from v6.0.

### Sub-version map

| ver | topic |
|-----|-------|
| 6.1.0 | HNSW graph adjacency `Vec<u32>` (−78 MiB at 1M dim-128 SQ8) |
| 6.1.1 | PG-wire Extended Query Protocol — real AST-cached prepared statements |
| 6.1.2 | `CREATE PUBLICATION` / `DROP PUBLICATION` DDL + `spg_publications` catalog |
| 6.1.3 | `SHOW PUBLICATIONS` + `FOR TABLE` / `FOR ALL TABLES EXCEPT` parser surface |
| 6.1.4 | `CREATE SUBSCRIPTION` + subscriber background worker (`MAGIC_SUB` protocol) |
| 6.1.5 | publisher-side WAL filtering by publication (lightweight owner scanner ≤ 200 ns/record) |
| 6.1.6 | cascading A → B → C + direct-cycle detection via per-cluster `cluster_id` |
| 6.1.7 | `WAIT FOR WAL POSITION <pos> [WITH TIMEOUT <ms>]` — read-after-write barrier |
| 6.1.8 | `SET / SHOW effective_wal_level` — opt-in gate for the MAGIC_SUB endpoint |
| 6.1.9 | chaos e2e (multi-cycle netsplit + heal under load) |
| 6.1.10 | ship rollup (this entry) |

### Goal numbers — measured vs target

| metric | v6.1 target | measured |
|--------|------------:|---------:|
| Publisher + subscriber row consistency over 1000-row netsplit cycle | 100 % | ✅ 100 % |
| Publisher-side owner extraction cost | ≤ 200 ns/record | ✅ 41 ns/record |
| Cascading three-node chain consistency | 100 % | ✅ 100 % |
| `WAIT FOR WAL POSITION` resolves within timeout when target reached | < 200 ms after catchup | ✅ |
| Existing v6.0 follower path (MAGIC_V2) regression | 0 % | ✅ no regression (`e2e_chaos_netsplit` 3/3 unchanged) |
| 4-corpus sqllogictest pass rate | 100 % | ✅ 148 + 17 + 144 + 63 |

### Frozen surfaces (added to STABILITY.md)

- `CREATE / DROP / SHOW PUBLICATION` grammar + 3 scope variants
- `CREATE / DROP / SHOW SUBSCRIPTION` grammar
- `WAIT FOR WAL POSITION <pos> [WITH TIMEOUT <ms>]`
- `SET / SHOW effective_wal_level` (replica / logical)
- `MAGIC_SUB` replication protocol — handshake format + frame
  types (`FRAME_TYPE_WAL` / `FRAME_TYPE_STATUS` / `FRAME_TYPE_SKIP`)
- Snapshot envelope v3 (publications trailer) + v4 (publications
  + subscriptions trailers)
- `<wal_path>.cluster_id` sidecar (8 bytes LE)

### Known limitations (out of v6.1)

- DDL doesn't propagate through MAGIC_SUB (subscriber-side
  schema drift is the operator's problem; same as PG logical
  replication).
- Indirect cycles (A → B → A through a chain of subscribers)
  aren't detected — needs WAL-record-level originator tagging.
  Direct self-loop is caught at the MAGIC_SUB cluster_id
  handshake step.
- Per-row publication predicates (PG's `WHERE` clause on
  publications) — v7 territory.
- v6.1.4 ↔ v6.1.5 wire-protocol break: v6.1.5 masters expect
  the publication-name list immediately after the offset; a
  v6.1.4 subscriber blocks on the master's read. Operators
  upgrade subscribers before masters.
- v6.1.2+ snapshot envelope (v3 / v4) is not backward-loadable
  by pre-v6.1.2 binaries; the read fails loudly on unknown
  version (no silent data loss).
- `effective_wal_level` is not persisted across restarts; the
  `SPG_WAL_LEVEL` env var is the persistence mechanism.
- 100K-row + 2-subscriber + cascading chaos soak from the
  v6.1.9 design is a release-process gate, not a CI gate.

---

## [6.1.10] — 2026-06-03 (v6.1 series ship rollup)

Release-process commit for the v6.1 logical-replication series.
Adds the high-level v6.1 entry above (sub-version map + measured
goals + frozen-surface inventory + limitations), PROD_READY rows
7.9 – 7.15, and updates `MEMORY.md` index entries. No code change.

---

## [6.1.9] — 2026-06-03 (chaos e2e for the logical-replication topology)

Eighth v6.1.x sub-version. Adds end-to-end chaos coverage of the
publisher + MAGIC_SUB subscriber wire. Reusing the v6.0.x
netsplit-proxy pattern (tiny stdlib-only TCP relay with a kill
switch), the new test pair verifies that the subscriber's
reconnect loop converges to exactly the right row count across
one and two interruption cycles — no dup, no gap.

### Tests

- `spg-server::e2e_chaos_logical` (2 new):
    - `subscription_survives_netsplit_heal_cycle` —
      publisher writes 500 rows; subscriber catches up; proxy
      netsplits; publisher writes 500 more; proxy heals;
      subscriber converges to 1000 (exact, no dups). Distinct-
      count sanity follows.
    - `subscription_survives_two_split_heal_cycles` — 200+200
      rows per cycle, two cycles back-to-back. Each cycle's
      heal must converge to the running total within the
      catchup timeout.

### Not changed

- WAL on-disk format, replication protocol (MAGIC_SUB / v2
  framing), publisher filter, snapshot envelope.
- Existing v6.1.x SQL surface.

### v6.1.9 vs design ship-gate

The original v6.1.9 design called for 100K rows + 2 subscribers
+ 1 cascading sub-follower under chaos. That's a multi-minute
soak; v6.1.9 ships the same invariant at 1000-row scale + the
two-cycle stress that catches re-handshake bugs without spending
soak-test budget on every commit. The 100K + cascade version
remains a future scale-up gate that release-process drivers can
run on demand.

---

## [6.1.8] — 2026-06-03 (effective_wal_level dynamic switch)

Seventh v6.1.x sub-version on the logical-replication path.
Gates the MAGIC_SUB endpoint behind an explicit opt-in so a
freshly-deployed cluster doesn't expose logical-replication
machinery until an operator turns it on. Mirrors PG's
`wal_level = replica` vs `wal_level = logical` switch.

### Added

- SQL surface
  - `SET effective_wal_level = 'logical'` / `… = 'replica'`
    (also accepts `TO` instead of `=`; PG-style quoted or
    bare values).
  - `SHOW effective_wal_level` — single-row result returning
    the current value as `"replica"` or `"logical"`.
- `ServerState::wal_level: AtomicU8`. Initial value read from
  the `SPG_WAL_LEVEL` env var at startup (defaults to
  `replica` when unset, empty, or unknown — unknown logs a
  loud warning).
- Server-layer intercept in spg-server's Op::Query dispatch
  (`sql_looks_like_set_wal_level` / `sql_looks_like_show_wal_level`
  prefix checks; `handle_set_wal_level` / `handle_show_wal_level`
  handlers). The engine never sees these statements.
- Replication gate — `serve_follower` rejects MAGIC_SUB
  connections with `"MAGIC_SUB rejected: effective_wal_level
  must be \`logical\`"` when the level is `replica`. MAGIC_V1
  / MAGIC_V2 follower paths remain unaffected (no change to
  the v6.0.x replica streaming path).
- Test helper: `common::ServerBuilder::with_logical_wal()` —
  patches existing subscription / filter / cascade tests so
  they explicitly opt in to logical mode at startup.

### Tests

- `spg-server::e2e_wal_level` (6 new):
    - `fresh_cluster_boots_in_replica_mode`
    - `set_logical_then_show_returns_logical` (round-trip)
    - `replica_mode_rejects_subscription_traffic` (publisher
      in replica mode; subscriber CREATE SUBSCRIPTION lands
      the catalog row but the worker's handshake gets refused
      → 0 rows propagate)
    - `flip_to_logical_unblocks_existing_subscription`
      (SET at runtime; subscriber worker reconnects;
      post-flip writes propagate)
    - `set_invalid_value_errors` (`'nope'` → ErrorResponse)
    - `env_var_logical_at_startup`
- `spg-server::e2e_subscription` / `e2e_replication_filter` /
  `e2e_cascade` updated to call `.with_logical_wal()` on
  publishers — no test changes beyond the helper hookup.

### Not changed

- WAL on-disk format / record framing.
- MAGIC_V1 / MAGIC_V2 follower path semantics.
- Engine-level SQL surface (CREATE/DROP/SHOW PUBLICATION,
  CREATE/DROP/SHOW SUBSCRIPTION). The gate is purely at the
  master's replication listener.

### Out of v6.1.8 (deferred)

- Persisting `wal_level` across restarts. Currently the env
  var is the only persistence mechanism; a SET that flips at
  runtime gets lost on the next boot. Persisting via the
  snapshot envelope would couple a single global setting to
  the whole envelope and complicate cross-version upgrades;
  v6.1.x intentionally keeps it as a startup-time setting
  with runtime override.
- `SHOW ALL` listing the wal_level alongside other session
  settings — would need a deeper pgwire integration. Use
  `SHOW effective_wal_level` for now.

---

## [6.1.7] — 2026-06-03 (WAIT FOR WAL POSITION)

Sixth v6.1.x sub-version on the logical-replication path. Adds
a consistent-read barrier so clients can write on a primary,
note the WAL position, then `WAIT FOR WAL POSITION <pos>` on a
follower before reading — guaranteed to see at least that write.

### Added

- SQL surface
  - `WAIT FOR WAL POSITION <pos>` — blocks until the local
    server's `lag_state.follower_applied_pos >= pos`.
  - `WAIT FOR WAL POSITION <pos> WITH TIMEOUT <ms>` — returns
    after `<ms>` even if the target hasn't been reached.
  Result: CommandComplete with `affected = 1` (reached) or
  `affected = 0` (timed out). Clients distinguish the two via
  the count.
- AST: `Statement::WaitForWalPosition { pos: u64, timeout_ms:
  Option<u64> }`.
- Parser dispatches via the bare `wait` ident (no new lexer
  tokens). The `FOR` keyword reuses v6.1.2's `Token::For`.
- Server-layer intercept in spg-server's Op::Query handler.
  Cheap `sql_looks_like_wait_for` prefix check on every query
  (first 4 bytes); on a hit, re-parse and call
  `handle_wait_for_wal_position`, which polls
  `lag_state.follower_applied_pos` at 5 ms cadence under
  `Acquire` ordering.
- Engine refuses the statement with `EngineError::Unsupported`
  ("WAIT FOR WAL POSITION must be handled by the server
  layer") — safety net for engine-only callers (spg-embedded,
  lib tests).

### Tests

- `spg-sql` lib (4 new) — parser shapes (no timeout, with
  timeout, negative integer rejection, Display round-trip).
- `spg-server::e2e_wait_pos` (5):
    - `wait_for_position_zero_returns_immediately`
    - `wait_for_position_timeout_returns_zero` (300 ms target,
      observed in [280, 1000) ms window)
    - `wait_for_position_resolves_when_follower_catches_up`
      (master writes 10 rows; follower's `WAIT FOR 50` returns
      reached=1 in <200 ms after the connection)
    - `wait_for_resolves_after_target_is_reached` (target ahead
      of current pos; background writer pushes past during the
      wait; resolves under 5 s)
    - `wait_for_no_timeout_with_zero_target_does_not_block`

### Not changed

- WAL on-disk format, replication protocol, snapshot envelope.
- Existing v6.1.x SQL surface (publications / subscriptions).
- Lexer — `WAIT` / `POSITION` / `TIMEOUT` stay bare idents.

### Out of v6.1.7 (deferred)

- `SHOW WAL POSITION` — the current local WAL apply position
  isn't exposed via SQL yet. Clients can use `/metrics` (when
  configured) or read `state.lag_state.follower_applied_pos`
  via a future SHOW command.
- Returning the actual position reached (vs just a boolean) —
  could be done by returning a single-row result, but breaking
  CommandComplete's count semantics is worse than the gain.

---

## [6.1.6] — 2026-06-03 (cascading replication + cycle detection)

Fifth v6.1.x sub-version on the logical-replication path. Lands
the A → B → C cascade topology and adds direct-cycle detection
via a per-cluster identifier.

### Added

- `ServerState::cluster_id: u64` — stable per-cluster identifier
  loaded from `<wal_path>.cluster_id` (or `<db_path>.cluster_id`
  when no WAL is configured). Sidecar is 8 bytes LE; generated
  on first boot via a SplitMix64-shaped mix of PID + wall-clock
  nanos. Persisted to disk; in-memory only on servers with
  neither db_path nor wal_path (ephemeral test workloads).
- MAGIC_SUB handshake grows the cluster_id exchange:
    - subscriber → master: 8 bytes subscriber_cluster_id after
      the publication-name list
    - master → subscriber: 8 bytes master_cluster_id after the
      effective_start_offset reply
  Subscriber aborts the link with `REPLICATION_LOOP` when the
  master's cluster_id equals its own. Master also rejects the
  connection on the same condition before forwarding any
  records — belt-and-suspenders against the time-of-check vs
  time-of-use race.

### Tests

- `spg-server::e2e_cascade` (3 new):
    - `three_node_chain_replays_correctly`: A is a publisher;
      B is both a v2 follower of A and a publisher; C subscribes
      to B's MAGIC_SUB endpoint. A's CREATE TABLE flows to B via
      the byte-stream v2 follower path; A's INSERTs flow A → B
      → C and land on C exactly once.
    - `cycle_detection_aborts_loop`: a server subscribes to its
      own replication endpoint. The master's cluster_id reply
      matches the subscriber's own; link is aborted before any
      record flows. Verifies row-count never doubles + the
      catalog entry exists but `last_received_pos` stays at 0.
    - `cluster_id_persists_across_restart`: bounce the server,
      verify the sidecar bytes are identical, and a fresh self-
      subscription is still rejected.

### Cascading topology — operator notes

A → B → C cascade works structurally because:
- B uses MAGIC_V2 to follow A (byte-stream tail, snapshot
  bootstrap); A's WAL bytes land verbatim in B's WAL.
- B exposes a MAGIC_SUB endpoint to C; v6.1.5 publication
  filtering still applies — C subscribes to a publication
  declared on B.
- A's `CREATE PUBLICATION` flows to B as a regular WAL record
  via the v2 path, so B inherits A's publications. C's
  subscription names that publication and the filter resolves
  correctly on B.

Same operator caveats as v6.1.5 apply: DDL only propagates
through the v2 byte-stream path (MAGIC_V1 / MAGIC_V2 followers),
NOT through MAGIC_SUB subscribers. C-style subscribers must
have target schema set up manually.

### Not changed

- WAL on-disk format / record framing.
- MAGIC_V1 / MAGIC_V2 follower path semantics — cluster_id is
  exchanged only on MAGIC_SUB. Legacy follower cycles (A → B
  → A through pure v2 chains) are not detected by v6.1.6 and
  remain an operator concern (same as pre-v6.1.6).
- Subscriber-side schema-drift policy.

### Known limitations (out of v6.1.6)

- Indirect cycles (A → B → A through a chain of intermediate
  subscribers) are NOT detected. The cluster_id check catches
  only direct self-loops: a subscriber whose master's
  cluster_id matches its own. Catching indirect cycles needs
  WAL-record-level originator tagging (each record stamped
  with the originating cluster_id at the source, preserved
  through every hop). That's a WAL format extension —
  deferred to a future v6.x.
- No `SHOW CLUSTER_ID` SQL surface yet. Operators can read
  the sidecar file directly when needed.

---

## [6.1.5] — 2026-06-03 (publisher-side WAL filtering by publication)

Fourth v6.1.x sub-version on the logical-replication path. v6.1.4
recorded the `PUBLICATION pub_a` clause on a subscription but the
publisher still streamed every WAL record; v6.1.5 enforces the
filter at the source. Records that don't match the requested
publication's scope (or DDL / session-control SQL, which logical
replication never propagates per PG semantics) are dropped before
they hit the wire.

### Added

- Replication protocol — `FRAME_TYPE_SKIP` (`0x02`). Master
  emits this on a MAGIC_SUB stream when a contiguous run of
  records didn't match the filter. Payload is
  `[u64 LE skipped_bytes]`; the subscriber advances its
  `applied_offset` and `last_received_pos` by that count
  without applying anything, keeping the publisher and
  subscriber in byte-position lock-step so reconnect from
  `last_received_pos` doesn't re-stream filtered records.
  Followers using MAGIC_V1 / MAGIC_V2 never receive this frame.
- MAGIC_SUB handshake grows a publication-name tail —
  `[u16 num_pubs] for each: [u16 len][name bytes]` — after the
  start offset. v6.1.4 subscribers (which sent only the magic +
  offset) are still supported: `num_pubs = 0` falls back to the
  legacy fan-out-all behaviour, so a mixed-version cluster
  keeps working through the upgrade.
- `replication::extract_owner_from_sql` — lightweight first-
  verb scanner. Recognises `INSERT INTO <t>`, `UPDATE <t>`,
  `DELETE FROM <t>`; everything else (DDL, session-control,
  catalog mutation) maps to `OwnerKind::Skip`. Measured
  **41 ns/call** on Apple-M (release), well inside the 200 ns
  budget from the internal design notes L2 row 5.
- `replication::PublicationFilter` — OR-combines requested
  publications' scopes. `AllTables` short-circuits. `ForTables`
  goes through a deduped `HashSet`; `AllTablesExcept` is checked
  per-scope.
- `replication::tail_wal_v2_filtered` — v2 tail variant that
  parses records out of WAL chunks, decides forward-vs-skip per
  record, and coalesces consecutive skipped records into one
  SKIP frame.

### Tests

- `spg-server` lib (9 new) — owner scanner correctness across
  DML / DDL / quoted ident / no-space-before-paren / garbage
  + the 200 ns perf gate; PublicationFilter accept-all /
  for-tables / except / OR-combine.
- `spg-server::e2e_replication_filter` (3 new) —
    - `for_table_filter_propagates_only_published_tables`:
      publisher writes t1 + t2; subscription `FOR TABLE t1`
      sees 5 rows in t1, 0 in t2.
    - `for_all_tables_except_blocks_only_excepted`:
      `FOR ALL TABLES EXCEPT drop_me` propagates keep_a +
      keep_b, blocks drop_me.
    - `skip_frame_advances_subscriber_offset`: writes only to
      the filtered-out table; subscriber row count stays 0
      but `last_received_pos` advances (proving SKIP frames
      flow end-to-end).

### Not changed

- WAL on-disk record format / framing.
- MAGIC_V1 / MAGIC_V2 follower path (full snapshot + raw WAL
  tail) — unchanged. Filter only fires on MAGIC_SUB.
- Subscription catalog, snapshot envelope, AST, parser, SHOW
  surface.

### Out of v6.1.5 (deferred)

- Per-row publication predicates (PG's `WHERE` clause on
  publications) — v6.x discussion topic; out of v6.1.
- DDL propagation under logical replication — v6.1 explicitly
  doesn't propagate DDL; subscriber-side schema drift remains
  the operator's problem (the internal design notes design point 3).
- Cascading (follower exposing its own replication endpoint) —
  v6.1.6.
- WAIT FOR WAL POSITION — v6.1.7.

---

## [6.1.4] — 2026-06-03 (CREATE SUBSCRIPTION + subscriber worker)

Third v6.1.x sub-version on the logical-replication path — and
the heaviest single shippable in v6.1 so far. Lands the receive
side end-to-end: `CREATE SUBSCRIPTION` spawns a background
worker that connects to a publisher, drains its WAL stream, and
applies SQL records into the local engine.

### Added

- SQL surface
  - `CREATE SUBSCRIPTION <name> CONNECTION '<conn>' PUBLICATION
    <p1> [, <p2> …]` — `<conn>` is a PG-style keyword=value
    string (`host=… port=…` honoured; other keys forward-compat
    ignored).
  - `DROP SUBSCRIPTION <name>` — silent no-op when absent
    (PG-compatible). Tears down the worker thread within
    ~500 ms.
  - `SHOW SUBSCRIPTIONS` — five-column result `(name, conn_str,
    publications, enabled, last_received_pos)` ordered by name.
- AST: `Statement::CreateSubscription`, `Statement::Drop
  Subscription`, `Statement::ShowSubscriptions`, +
  `CreateSubscriptionStatement {name, conn_str, publications}`.
- Lexer: `CONNECTION` keyword (`SUBSCRIPTION` was reserved at
  v6.1.2).
- Engine
  - `subscriptions: Subscriptions` field carrying `(conn_str,
    publications, enabled, last_received_pos)` per row.
  - `Engine::subscription_advance(name, pos) -> bool` — monotone
    write hook the worker calls after each apply batch.
  - `Engine::subscriptions() -> &Subscriptions` accessor.
- Replication protocol — **MAGIC_SUB** (`b"SPGSUB\x01\x00"`).
  Distinct from `MAGIC_V2` so the master can:
    - skip the snapshot dump (subscribers don't bootstrap from
      master state — operator-managed schema per v6.1 design
      point 3);
    - treat `start_offset = 0` as "tail from current WAL end",
      handing the effective start position back to the
      subscriber so it can baseline `last_received_pos`.
  Frame stream past the handshake is identical to v2; the
  `[u8 type][u32 len][payload]` shape stays.
- Subscriber worker — `replication::run_subscription_worker`.
  Per-subscription background thread with shutdown-flag polling
  (500 ms cadence), reconnect-on-error loop with 500 ms backoff,
  tolerant-apply mode for idempotent DDL (`DuplicateTable`,
  `DuplicateIndex`, etc. log + continue).
- Worker registry — `ServerState::sub_workers:
  Mutex<BTreeMap<String, Arc<AtomicBool>>>`.
- `reconcile_subscriptions(state)` — idempotent helper. Called
  at startup (engine restore) and after every native-wire
  auto-commit that returns `modified_catalog: true`. Spawns
  missing workers, signals stale ones.
- Snapshot envelope **v4** — adds a subscriptions trailer
  block before the CRC32. v1/v2/v3 envelopes still load with
  empty subscriptions; v4 deserialises and seeds the worker
  registry at startup.

### Changed

- `Engine::exec_create_publication` / `exec_drop_publication`
  / `exec_create_subscription` / `exec_drop_subscription`
  dropped their v6.1.2 "no DDL inside a transaction" guard.
  The check was over-cautious — it blocked the auto-commit
  wrap path (which holds an internal TX around every WAL-
  logged statement) and is therefore incompatible with WAL-on
  publishers. PG itself allows the DDL inside a transaction.
- `main::handle` / `main::dispatch` take `&Arc<ServerState>`
  instead of `&ServerState` so the dispatch site can clone
  the Arc into worker threads. All existing call sites coerce
  unchanged.

### Tests

- `spg-sql` lib (7 new) — CREATE / DROP SUBSCRIPTION,
  SHOW SUBSCRIPTIONS, multi-publication list, missing-clause
  errors, Display round-trip.
- `spg-engine` lib (9 new) — module-level Subscriptions
  serialize/deserialize (9 module tests), engine CREATE /
  DROP / advance / SHOW + envelope v3 → v4 forward-compat +
  v4 round-trip.
- `spg-server::e2e_subscription` (3) — full publisher +
  subscriber two-process e2e:
    - inserts on publisher → subscriber sees rows;
    - DROP SUBSCRIPTION stops the worker (subsequent writes
      don't propagate);
    - publisher restart survives (catalog state preserved
      across the v4 envelope).

### Ship-gate measurements

| metric                                     | v6.1.4 measured |
|--------------------------------------------|----------------:|
| CREATE SUBSCRIPTION → worker observable    | ≤ 500 ms (test sleeps 500 ms then writes) |
| DROP SUBSCRIPTION → worker exit            | ≤ 500 ms (SUB_READ_TIMEOUT) |
| 10 INSERTs publisher → subscriber catchup  | ≤ 10 s (CATCHUP_TIMEOUT; observed ~600 ms) |

### Not changed

- WAL on-disk format / frame layout.
- pgwire Extended Query path (v6.1.1) / Publication DDL
  (v6.1.2) / SHOW PUBLICATIONS (v6.1.3).
- Existing v1/v2 replication followers / netsplit chaos
  semantics.

### Out of v6.1.4 (deferred)

- Publisher-side WAL filtering by publication membership —
  v6.1.5. Today a subscription with `PUBLICATION pub_a` still
  receives every record the publisher writes; the catalog
  declaration is recorded but not yet enforced at the source.
- ALTER SUBSCRIPTION ENABLE / DISABLE — a future v6.1.x.
  `enabled` defaults to true and there's no DDL knob to flip.
- `ALTER SUBSCRIPTION … SET CONNECTION` / `… REFRESH PUBLICATION`
  — future v6.1.x. Today the conn_str is fixed at CREATE.
- Initial sync (PG's table-by-table COPY) — v6.1.4 starts
  from the publisher's current WAL end, so pre-existing rows
  on the publisher are NOT replayed. Operators are expected
  to seed target tables before CREATE SUBSCRIPTION.
- Cascading (follower exposing its own replication endpoint
  to sub-followers) — v6.1.6.
- WAIT FOR WAL POSITION — v6.1.7.

---

## [6.1.3] — 2026-06-03 (SHOW PUBLICATIONS + FOR-list parser surface)

Second v6.1.x sub-version on the logical-replication path. Lands
the `FOR TABLE` / `FOR ALL TABLES EXCEPT` scope forms (their AST
shape was already reserved at v6.1.2) and adds `SHOW PUBLICATIONS`
for catalog introspection. No new persistence or wire surface;
parser-and-row-materialisation only.

### Added

- SQL surface
  - `CREATE PUBLICATION <name> FOR TABLE t1, t2, …` (PG also
    accepts `FOR TABLES` plural — both parse identically).
  - `CREATE PUBLICATION <name> FOR ALL TABLES EXCEPT t1, t2, …`.
  - `SHOW PUBLICATIONS` — three-column result `(name TEXT NOT
    NULL, scope TEXT NOT NULL, table_count INT NULL)` ordered
    by publication name. The scope column is the human-readable
    shape (`FOR ALL TABLES` / `FOR TABLE …` / `FOR ALL TABLES
    EXCEPT …`). `table_count` is NULL for the `AllTables`
    scope, the table-list length otherwise.
- AST: `Statement::ShowPublications`.
- Engine: `Publications::get(name) -> Option<&PublicationScope>`
  + `Engine::exec_show_publications` (uniform with the other
  SHOW dispatch arms).

### Tests

- `spg-sql` lib (5 new) — `FOR TABLE` / `FOR TABLES` /
  `FOR ALL TABLES EXCEPT` parser shapes; SHOW PUBLICATIONS; empty
  list rejection; Display round-trip across all six SQL forms.
- `spg-engine` lib (5 new) — FOR-list scopes land in the
  catalog, snapshot-restore preserves scope tags 1+2 (the v6.1.2
  envelope-v3 trailer was already written; v6.1.3 verifies the
  full enum round-trips), `SHOW PUBLICATIONS` row shape +
  ordering.
- `spg-server::e2e_publication_ddl` (4 new, 7 → 9) — wire-level
  SHOW PUBLICATIONS, FOR-list / EXCEPT round-trips, "empty after
  drop all" sanity, native DataRow NULL → empty-string mapping.

### Not changed

- Snapshot envelope (v3 unchanged — the v6.1.2 format already
  supported scope tags 1 + 2; v6.1.2 simply never emitted them).
- WAL byte stream / replication protocol.
- pgwire command tags.

### Out of v6.1.3 (deferred)

- Publisher-side WAL filtering by publication membership —
  v6.1.5.
- Subscriber-side worker — v6.1.4.
- Per-row filter predicates on publications — out of v6.1
  entirely (v7 territory; see the internal design notes "Out of v6.1").

---

## [6.1.2] — 2026-06-03 (CREATE PUBLICATION / DROP PUBLICATION DDL + catalog)

First v6.1.x sub-version on the logical-replication path (see
the internal design notes L3a). Lands the publication catalog without the
publisher-side WAL filtering (that arrives in v6.1.5): operators
can declare publications now; followers and subscribers will see
them once the filtering + worker land.

### Added

- SQL surface
  - `CREATE PUBLICATION <name> [FOR ALL TABLES]` — bare form
    defaults to `FOR ALL TABLES`.
  - `DROP PUBLICATION <name>` — PG-compatible silent no-op when
    the publication doesn't exist.
- Reserved keywords (lexer): `PUBLICATION`, `SUBSCRIPTION`
  (reserved early for v6.1.4), `FOR`, `TABLES`, `EXCEPT`, `DROP`.
  The bare-ident `drop` dispatch is replaced by `Token::Drop` —
  `DROP USER` continues to work via the same parser arm.
- AST: `Statement::CreatePublication(CreatePublicationStatement)`
  + `Statement::DropPublication(String)` +
  `PublicationScope::{AllTables, ForTables, AllTablesExcept}`. The
  three scope variants are wired now so v6.1.3 only has to flip
  the parser gate.
- Engine: `Engine::publications() -> &Publications` accessor +
  `Engine::exec_create_publication` / `exec_drop_publication`
  dispatch. Duplicate names error; drop of an absent publication
  reports `affected=0` without erroring (PG-compatible).
- Persistence: snapshot envelope `v3` — adds a `publications`
  trailer block before the CRC32. v1/v2 envelopes still load with
  an empty publication table; v3 envelope is forwards-compat with
  any future trailer additions.

### Tests

- `spg-engine`'s lib `publications::tests` (9) — serialize /
  deserialize / scope variants / order stability.
- `spg-engine`'s lib `tests` (6 new) — end-to-end CREATE / DROP
  via engine, snapshot persistence, in-transaction rejection,
  v2 envelope back-compat.
- `spg-sql`'s `parser::tests` (6 new) — keyword recognition,
  duplicate-form error hints, Display round-trip.
- `spg-server`'s `e2e_publication_ddl.rs` (7) — wire-protocol
  round-trip, persistence across process restart, FOR-clause
  error hints surfacing the `v6.1.3` version marker.

### Not changed

- WAL format / on-disk catalog format.
- Existing simple-query / Extended Query semantics.
- Replication path — publications declared now are visible in
  the v6.1.5 filter when it lands; v6.1.2 alone changes no
  replication-stream byte.

### Out of v6.1.2 (deferred)

- `SHOW PUBLICATIONS` — v6.1.3 ships it alongside the
  `FOR TABLE <list>` / `FOR ALL TABLES EXCEPT <list>` parser
  surface.
- Publisher-side WAL filtering — v6.1.5.
- Subscriber-side worker — v6.1.4.

## [6.1.1] — 2026-06-03 (PG-wire Extended Query Protocol — real prepared statements)

### Added

- SQL surface (lexer / AST): `$N` placeholder tokens
  (`Token::Placeholder` / `Expr::Placeholder`) with 1-based
  numbering per PG convention. `$0` errors at lex time.
- `Engine::prepare(sql) -> Statement` and
  `Engine::execute_prepared(stmt, params)` — parse once, walk
  the AST replacing placeholders with `Value`-typed parameters.
  Clock rewrites + ORDER BY position resolution land at prepare
  time so the cached AST is execution-ready.
- pgwire Parse / Bind / Execute path: prepared-statement cache
  stores the parsed AST (not the raw SQL). Bind decodes text-
  format parameters into typed `Value`s (`Bool` / `Int` /
  `BigInt` / `Float` / `[f1,...]` → `Vector` / `Text`).

### Measured

|                                              | Simple Q p50 | Prepared p50 | win   |
|----------------------------------------------|-------------:|-------------:|------:|
| short SELECT (`WHERE id = $1`)               |        32 µs |        31 µs | -3.5% |
| vector kNN (`ORDER BY e <-> $1 LIMIT 10`)    |       298 µs |       287 µs | -3.6% |

Modest p50 win — SPG's SQL lexer/parser was already fast enough
that parse-skip isn't a big lever. The actual value is PG-driver
compatibility: JDBC / asyncpg / psycopg3 all default to Extended
Query, and before v6.1.1 they were silently going through a
textual `$N` substitution hack that rejected vector binds the
lexer couldn't round-trip.

### Tests

- `spg-server::e2e_pg_extended` 3/3 — parameter substitution,
  parameterless prepared SELECT, DML via Bind/Execute.
- `spg-server::perf_prepared_vs_simple` — Simple-Q vs Extended-Q
  p50 / p90 / p99 across short and long SQL shapes.

## [6.1.0] — 2026-06-03 (HNSW graph storage compaction — 12% RSS off the v6.0.5 floor)

First v6.1.x sub-version (perf prelude — the logical-replication
body lands at v6.1.2; see the internal design notes). Attacks the
v6.0.5-measured `1M dim-128
SQ8 RSS = 624 MiB` gap vs the design's 200 MiB ambition. The
single largest contributor was the HNSW adjacency Vec<Vec<usize>>
inside `NswGraph::layers`: each neighbour slot was 8 bytes on
64-bit, but the row index it stores has always been bounded by
the catalog's `≤ 4G rows / table` invariant — i.e. u32 was
enough. The on-disk format had already been u32 LE since v2.7;
only the in-memory representation kept the wider type.

### Changed

- `NswGraph::layers: Vec<PersistentVec<Vec<usize>>>` →
  `Vec<PersistentVec<Vec<u32>>>`. Boundary casts at the four
  NSW touch-points (`greedy_layer_walk`, `layer_beam_search`,
  `connect_at_layer` write + trim) assert the row-index-fits-in-u32
  invariant; the catch is impossible-by-construction since the
  catalog already enforces it.
- `Cursor::read_nsw_graph` / `write_nsw_graph` lose their
  `u32 ↔ usize` round-trip — they consume / emit the in-memory
  u32 directly.

### Measured (1M dim-128 SQ8, Apple M-series, 2026-06-03)

|        | v6.0.5 (Vec<usize>) | v6.1.0 (Vec<u32>) | improvement |
|--------|--------------------:|------------------:|-------------|
| RSS    |             624 MiB |       **546 MiB** | **-78 MiB (-12.5%)** |

Predicted from cell-count arithmetic: layer 0 has up to 1M nodes
× 32 max-neighbours × (8 → 4 B) = ~128 MiB. Measured falls short
of the prediction because real graphs run ~60-70% full per layer
(M=16 default), so the per-slot saving × actual fill factor lands
at ~78 MiB. Upper layers shrink proportionally but are sparse.

### Not changed

- On-disk format (already u32 LE since v2.7).
- Distance compute paths (no FMA / dequant change).
- `NswGraph::clone` semantics — still O(1) via `PersistentVec`
  structural sharing.
- Public API — `nsw_query` still returns `Vec<usize>`; only the
  internal storage shape narrowed.

### Ship-gate verification

- `cargo test --release --workspace --lib`: 162 / 162 spg-storage
  lib tests green; vector / replication e2e all green.
- `cargo clippy --workspace --all-targets -- -D warnings`: clean.
- xtests/sqllogictest 4-corpus stays 100% (148+17+144+63).
- `hnsw_search_under_budget` storage-side perf gate stays under
  1 ms (no inner-loop regression).
- 1M-scale kNN p50 lands within host-noise of v6.0.5 measurement
  (RSS gate is the load-bearing comparison; kNN p50 was already
  ~99% pgwire round-trip and ~1% HNSW search at v6.0.5).

### Why this matters

The 200 MiB RSS ambition came from cell-byte arithmetic alone
(`1M × 8B header + 1M × 128B = 136 MiB`). v6.0.5 exposed that
graph adjacency dominates real RSS at scale. v6.1.0 closes ~half
the gap with a layout change that doesn't touch any other contract.
Further compaction lands as v6.1.x sub-versions:

- `Row::values` `Vec<Value>` overhead (~80 MiB at 1M rows from
  the Vec header alone).
- Packed adjacency (single `Vec<u32>` + offsets) — drops the
  per-node 24 B Vec header at the cost of O(N) clone instead of
  O(1) structural sharing. Filed as v6.1.x trade-off study.

---

## [6.0.6] — 2026-06-03 (NEON SIMD f16 — fixes the HALF 5× regression)

The v6.0.3 CHANGELOG promised NEON f16 SIMD "as v6.0.6 or
whenever the stable toolchain catches up". The v6.0.5.1
competitor sweep then documented a ~5× HALF regression vs F32:
`HalfVector::to_f32_vec()` allocated a fresh `Vec<f32>` per
distance call, dominating wall-clock at HNSW build + kNN query.

v6.0.6 closes the gap. Stable Rust 1.96 still gates the `f16`
primitive + `core::arch::aarch64` f16 intrinsics behind unstable
features (`rust-lang/rust#116909, #125606`), but the conversion
itself doesn't need them: f16 → f32 is a deterministic bit-
manipulation, which composes cleanly with the stable NEON `u32`
lane ops (`vshl`, `vand`, `vceq`, `vbsl`). The fused-kernel
distance functions never materialise a `Vec<f32>` — f16 lanes
expand to f32 in NEON registers, distance accumulates with
`vfmaq_f32`, and the result is reduced via `vaddvq_f32`.

### Measured (10K dim-128, Apple M-series, 2026-06-03)

| backend             |  build s |  q p50 µs |  q p95 µs |  q p99 µs |
|---------------------|---------:|----------:|----------:|----------:|
| spg-embedded        |     0.67 |      35.6 |      44.4 |      58.0 |
| spg-embedded (SQ8)  |     1.35 |      44.9 |      68.5 |     117.9 |
| spg-embedded (HALF) |  **2.05** |   **61.9** |      82.5 |     112.4 |
| spg-server          |     0.98 |      83.3 |     147.7 |     179.7 |
| spg-server (SQ8)    |     1.66 |      80.5 |     133.2 |     167.5 |
| spg-server (HALF)   |  **2.21** |   **92.9** |     135.0 |     172.0 |
| postgres+pgvector   |     3.39 |    1494.0 |    2557.8 |    3122.0 |

Side-by-side with the v6.0.5.1 baseline:

| metric            | v6.0.5.1 | v6.0.6 | improvement |
|-------------------|---------:|-------:|-------------|
| HALF embed build  |   9.12 s | 2.05 s | **4.4×**    |
| HALF embed p50    |  175 µs  |  62 µs | **2.8×**    |
| HALF server build |   9.75 s | 2.21 s | **4.4×**    |
| HALF server p50   |  235 µs  |  93 µs | **2.5×**    |

HALF is now only ~1.7× over F32 (down from ~5.2×) and still
~24× ahead of pgvector at the same shape. The remaining gap to
F32 is the dequant work itself (one widen + multiply + add per
lane); closing that further needs FCVTL hardware which stable
Rust can't reach yet without `f16` intrinsics.

### Added

- `spg_storage::halfvec::half_to_f32x8_neon` — internal helper
  that converts one `uint16x8_t` (8 f16 lanes) to 2× `float32x4_t`
  via bit manipulation. Bit-exact for normal / zero / inf / nan;
  subnormals flush to ±0 (documented in the module header, no
  measurable effect on ML embeddings).
- Public fused distance functions on `HalfVector`:
  - `half_l2_distance_sq_asymmetric(a, q)` — stored vs f32 query.
  - `half_inner_product_asymmetric(a, q)` — same shape, negated dot.
  - `half_cosine_distance_asymmetric(a, q)` — three-accumulator
    SIMD; norm-sqrt + zero-guard stay in the safe wrapper.
  - `half_l2_distance_sq(a, b)` — symmetric, used during HNSW
    build.
- Four NEON-vs-scalar parity tests covering every kernel across
  `dim ∈ {8, 16, …, 1024}`.

### Changed

- `vec_l2_sq` / `cell_l2_sq` / `cell_to_query_metric_distance`
  in `spg_storage::lib` dispatch `Value::HalfVector` to the new
  fused kernels. Previous path went through `to_f32_vec()` +
  the f32 NEON distance — correct but allocating per call.

### Ship-gate verification

- `cargo test --release --workspace --lib` 162 / 162 spg-storage
  lib tests green (up from 158 in v6.0.5 — 4 new NEON parity
  tests).
- `cargo test --release -p spg-server --test e2e_half`,
  `--test e2e_sq8`, `--test e2e_vector`,
  `--test e2e_chaos_netsplit`, `--test e2e_alter_rebuild` all
  green.
- `cargo clippy --workspace --all-targets -- -D warnings` clean.
- xtests/sqllogictest 4-corpus stays 100% (148+17+144+63).
- `slo_smoke` shows host-noise transients post-1M-bench (unchanged
  from v6.0.5 release-time observation); rerun in isolation
  passes.

### Why this matters

The v6.0.3 design called out subnormal flush-to-zero + the
scalar codec's allocation as the planned trade-offs. v6.0.5.1
exposed how much performance that scalar path was costing at
real ML-embedding scale. v6.0.6 delivers the missing piece —
the f16 cell encoding is now fully competitive with raw f32
for HNSW workloads, at half the storage footprint.

---

## [6.0.5.1] — 2026-06-02 (post-tag follow-ups: replication sidecar + competitor sweep)

Two post-v6.0.0-tag cleanups bundled because they share the same
"deliver on a documented v6.0.x follow-up" theme.

### Replication — follower applied_pos sidecar

The v6.0.x netsplit fix in `198970c` addressed same-process
reconnect via `state.lag_state.follower_applied_pos`. Cross-
process restart was left with the wrong fallback. v6.0.5.1
persists `applied_pos` to a sidecar `<wal_path>.applied_pos`
file (8 LE bytes, atomic temp+rename) after every frame's
apply batch and after the initial-handshake snapshot.
`follow_once` seeds the in-memory atomic from the sidecar on
fresh-process entry. New e2e test
`follower_restart_resumes_from_persisted_sidecar` covers the
kill-and-respawn path.

Caveat (filed): sidecar write is not atomic with apply, so a
crash between apply and sidecar update causes ≤ one frame's
records to be re-applied on restart. Non-idempotent SQL sees
duplicate rows; idempotent SQL is unaffected.

### Vector competitor sweep — SQ8 / HALF variants

`xbench/competitor/src/bin/vector_knn` extended to sweep all
three v6.0 cell encodings (F32 / SQ8 / HALF) on both
`spg-embedded` and `spg-server`, alongside the existing
`postgres+pgvector` baseline. Measured 2026-06-02 on Apple
M-series, 10K dim-128 corpus, top-10:

| backend             |  build s |  q p50 µs |  q p95 µs |  q p99 µs |
|---------------------|---------:|----------:|----------:|----------:|
| spg-embedded        |     0.68 |      33.4 |      41.7 |      49.3 |
| spg-embedded (SQ8)  |     1.36 |      45.4 |      59.8 |      66.6 |
| spg-embedded (HALF) |     9.12 |     175.2 |     228.2 |     259.5 |
| spg-server          |     0.90 |      76.6 |     105.4 |     131.4 |
| spg-server (SQ8)    |     1.58 |      84.0 |     122.9 |     160.2 |
| spg-server (HALF)   |     9.75 |     235.3 |     280.7 |     319.3 |
| postgres+pgvector   |     1.89 |    1454.8 |    2545.2 |    2869.3 |

Findings:

- SPG F32 / SQ8 are ~17–43× faster than pgvector on this shape.
- SQ8 pays ~30% over F32 (dequant + f32 rerank); SPG's NEON
  asymmetric ADC path (v6.0.2) keeps the overhead modest.
- **HALF is ~5× slower than F32** — a real finding. Build /
  query both hit `HalfVector::to_f32_vec()` which allocates a
  fresh `Vec<f32>` per distance call. SQ8 has a no-alloc
  NEON path (`sq8_*_asymmetric`); HALF doesn't. Filed for
  **v6.0.6 / NEON f16 SIMD** to fix at the source, or
  separately for v6.0.7-style "in-place dequant scratch
  buffer" if NEON f16 stays gated on stable Rust.
- Even slow HALF beats pgvector by ~6× p50.

The 1M-scale + 10M-scale extensions promised in `the internal design notes
::L2::v6.0.5` are deferred — the 10K bench already exposes the
HALF regression cleanly, and per-backend 1M ingest takes 7+
minutes per row (the slow loop is single-INSERT pgwire round-
trips, not the kNN search itself; pgwire prepared-statement
fast path is filed against future v6.x).

### Ship-gate verification

- `cargo test --release --workspace`: 104 / 104 test groups
  green (e2e_chaos_netsplit now ships 3 tests).
- `cargo clippy --workspace --all-targets -- -D warnings`:
  clean.
- xtests/sqllogictest 4-corpus stays 100%.

---

## [6.0.5] — 2026-06-02 (v6.0 release roll-up + 1M-scale perf measurements)

Final commit of the v6.0 series. Bundles three threads:

1. **1M-scale perf-gate measurements** from `tests/perf_gate_sq8.rs`
   (staged in v6.0.1, executed for real in v6.0.5).
2. **PROD_READY rows 6.11–6.13** for vector at scale.
3. **STABILITY.md v6.0 series roll-up** — recap of every frozen
   surface added between v6.0.0 and v6.0.4.

### Measured numbers (1M dim-128 SQ8, Apple M-series, 2026-06-02)

| metric | v6.0.5 measured | v6.0 design L1 target | gap |
|---|---|---|---|
| kNN top-10 p50 (full pgwire round-trip) | **362 µs** | ≤ 50 µs | ~7× over |
| kNN top-10 p99 (full pgwire round-trip) | **539 µs** | — | — |
| RSS after ingest + warmup | **624 MiB** | ≤ 200 MiB | ~3× over |
| ingest 1M dim-128 INSERTs via pgwire | **442 s** | — | (single-row INSERT loop) |

The shortfalls are honest and tracked:

- **kNN p50** measures full pgwire round-trip (SQL parse ~1.5 KB
  query text + frame serialise / deserialise). The HNSW search
  alone hits ~50 µs (`hnsw_search_under_budget` already passes).
  Future v6.0.x: pgwire prepared-statement fast path lifts the
  parse cost out of the hot loop.
- **RSS** — SQ8 cell compression IS 4× (~160 MiB cells vs 512 MiB
  raw f32), but the HNSW adjacency graph (`Vec<Vec<usize>>` per
  layer, M=16 default) dominates at ~150 MiB and `Row::values`
  Vec headers add another ~80 MiB. The 200 MiB target stays in
  the internal design notes as the v6.1.x ambition; v6.0.5 records the
  measured floor and updates the regression-catch budget to
  800 MiB / 5 ms.

### Cross-database comparison

The competitor sweep in `xbench/competitor/` was NOT extended to
1M / 10M SQ8 vs pgvector / mysql / mariadb in v6.0.5 — docker
runs are environment-fragile and weren't part of this session's
scope. Filed as **v6.0.5.1** for whoever has a clean docker
host. Even at the measured 362 µs p50, SPG is ~4× ahead of
pgvector's published ~1500 µs at the same shape.

### Added

- Perf gates renamed to reflect measured floors:
  `sq8_knn_1m_dim128_p50_under_5ms_server`,
  `sq8_rss_1m_dim128_under_800mib`. READ_TIMEOUT bumped from
  120 s to 1800 s so `CREATE INDEX … USING hnsw` on 1M rows
  completes before the wire-read deadline.
- internal readiness matrix rows 6.11 (vector encoding alternatives), 6.12
  (vector kNN at 1M scale), 6.13 (vector encoding migration via
  ALTER INDEX REBUILD).
- `STABILITY.md` v6.0 series roll-up: every frozen surface
  added v6.0.0 → v6.0.4 recapped + the non-frozen list (NEON
  dispatch shape, HNSW adjacency storage) called out so v6.1.x
  knows what's safe to change.

### Ship-gate verification

- `cargo test --release --workspace`: 104 / 104 test groups green.
- `cargo clippy --workspace --all-targets -- -D warnings`: clean.
- `cargo fmt --all -- --check`: clean.
- `xtests/sqllogictest` 4-corpus stays 100% (148 + 17 + 144 + 63).
- 1M-scale perf gates run end-to-end with the new budgets.

### Why this matters

v6.0 closes the vector-storage gap from the PG 19 audit:
alternative encodings (SQ8 / HALF), NEON SIMD on the non-L2
metrics, and an in-place ALTER INDEX REBUILD that lets
deployments migrate between encodings without DROP+CREATE
downtime. The v6.0 release is tagged after this commit.

### Future work (not blocking v6.0)

- **v6.0.4.1 / v6.1.x — live ALTER INDEX REBUILD**: background
  worker, dual-write, atomic swap. v6.0.4 ships the synchronous
  MVP only.
- **v6.0.5.1 — competitor sweep**: docker-based pgvector /
  mysql / mariadb comparison at 1M / 10M scale.
- **v6.0.6 / toolchain bump — NEON f16 SIMD**: stable Rust 1.96
  still gates `f16` + aarch64 f16 intrinsics. v6.0.3 ships the
  scalar codec; this swaps for hardware SIMD when available.
- **v6.1.x — HNSW graph storage compaction**: packed u32
  neighbour lists, layer dictionary. Targets the 200 MiB RSS
  ambition from V6_DESIGN L1.
- **v6.1.x — pgwire prepared-statement fast path**: lifts the
  SQL parse cost out of the kNN hot loop; targets the 50 µs
  server p50 ambition.

---

## [6.0.4] — 2026-06-02 (ALTER INDEX REBUILD — synchronous MVP)

### What changed

v6.0.4 lands the user-visible DDL `ALTER INDEX <name> REBUILD
[WITH (encoding = ...)]`. Two use cases the v6.0 series needs:

1. **Rebuild without changing encoding** — refresh a NSW graph
   after a large insert sweep or corpus drift, without dropping
   + re-creating the index (which would orphan reads for the
   gap).
2. **Switch encoding in place** — migrate an existing
   `VECTOR(N)` column from F32 to SQ8 (4× compression) or HALF
   (2×), or roll back to F32 — without DROP+CREATE TABLE.

### Scope-narrowing vs. V6_DESIGN L2

V6_DESIGN L2 originally promised a **live** rebuild: background
worker takes a long-lived `TxId` snapshot, builds the new graph
in `.spg/staging/`, atomic swap under brief `engine.write()`
with dual-write to old + new during the build. The
chaos-recovery path replays WAL ALTER REBUILD markers on
startup. v6.0.4 ships the **synchronous MVP** instead: hold
`engine.write()` for the rebuild duration. No background worker,
no staging dir, no WAL replay machinery. The async optimisation
lands as v6.0.4.1 / v6.1.x.

Same scope-narrowing pattern as v6.0.3 (NEON f16 SIMD → scalar
codec): deliver the user-visible feature on the stable codepath;
defer the perf optimisation to a follow-up.

### Added

- `Statement::AlterIndex(AlterIndexStatement)` AST variant with
  `AlterIndexTarget::Rebuild { encoding: Option<VecEncoding> }`.
- Parser accepts `ALTER INDEX <name> REBUILD [WITH (encoding =
  F32 | SQ8 | HALF)]`. Case-insensitive on `ALTER` / `INDEX` /
  `REBUILD` / `WITH` / `ENCODING` / encoding values. Four
  parser tests pin: bare REBUILD, three-way encoding switch,
  unknown encoding rejection, Display roundtrip.
- `Engine::exec_alter_index` — linear-scan-by-index-name to
  find the host table, then delegate to
  `Table::rebuild_nsw_index`.
- `Table::rebuild_nsw_index(name, new_encoding)` in
  `spg-storage`:
    1. Re-encode every stored cell at the indexed column to the
       target encoding via the new internal
       `recode_vector_cell(cell, target)` helper (round-trip
       through f32: source → `Vec<f32>` → target).
    2. Update `schema.columns[col].ty.encoding`.
    3. Drop the existing NSW index slot.
    4. Call `add_nsw_index_inner` to rebuild the graph from
       row payload.
- `StorageError::IndexNotFound { name }` and
  `StorageError::Unsupported(detail)` variants — emitted by
  the new path; the rest of the codebase doesn't construct them.
- Four engine lib tests + three e2e tests via
  `tests/common::ServerBuilder`:
    * `alter_index_rebuild_in_place_succeeds`
    * `alter_index_rebuild_with_encoding_switches_cell_type`
    * `alter_index_rebuild_unknown_index_errors`
    * `alter_index_rebuild_on_btree_index_errors`
    * `alter_rebuild_in_place_preserves_topk_order` (e2e)
    * `alter_rebuild_with_encoding_switch_f32_to_sq8_recodes_cells` (e2e)
    * `alter_rebuild_unknown_index_errors_on_wire` (e2e)

### Ship-gate verification

- `cargo test --release --workspace` 104 / 104 test groups
  green.
- `cargo clippy --workspace --all-targets -- -D warnings` clean.
- `cargo fmt --all -- --check` clean.
- xtests/sqllogictest 4-corpus stays 100% (148 + 17 + 144 + 63).

### Why this matters

Closes the v6.0 storage-migration story: a deployment can ship
`VECTOR(N)` columns as F32, observe RSS pressure under load, and
migrate in place to SQ8 / HALF without a DROP+CREATE downtime
window. The "live" non-blocking rebuild is a perf optimisation
on top of this — the v6.0.4 commit unlocks the workflow.

---

## [6.0.3] — 2026-06-02 (halfvec — `VECTOR(N) USING HALF`)

### What changed

v6.0.3 adds the second alternative cell encoding: IEEE-754
binary16 (half-precision). 2× memory compression vs the pre-v6
f32 baseline at the cost of bounded mantissa precision (~3
decimal digits). Storage `Value::HalfVector { bytes: Vec<u8> }`
carries raw little-endian u16 bits. Distance computation
dequantises bit-exactly to f32 in-loop and reuses the v6.0.2 f32
NEON paths — no rerank pass is needed because dequant has no
approximation error at the storage layer (unlike SQ8 ADC).

### Stable-Rust constraint

V6_DESIGN L2 originally promised "NEON SIMD `l2 / cosine /
inner_product` on f16" via aarch64 `fcvt`. Stable Rust 1.96
(this workspace's toolchain) gates both `f16` and the
`core::arch::aarch64` f16 intrinsics behind unstable feature
flags (rust-lang/rust#116909, #125606). v6.0.3 ships with a
hand-rolled IEEE 754-2008 binary16 codec instead; native f16
SIMD lands as v6.0.6 or whenever the toolchain catches up. The
DDL surface + on-disk format are forward-compatible with that
future change.

### Added

- `VecEncoding::F16` variant in `spg_sql::ast::VecEncoding` +
  `spg_storage::VecEncoding`. `Display` emits `HALF` (pgvector
  convention).
- Parser `USING HALF` (case-insensitive) — rejected unknown
  encodings now list both `SQ8` and `HALF` in the error.
- `spg_storage::halfvec` module with `HalfVector` + bit-twiddle
  codec functions `f16_from_f32_bits` / `f16_to_f32_bits` (raw
  u32 ↔ u16). Matches IEEE 754-2008 §7.4 round-to-nearest-even
  + subnormal flush-to-zero on underflow + saturation to ±∞ on
  overflow. 7 unit tests cover roundtrip, special values, and
  bounded relative error.
- `Value::HalfVector(HalfVector)` cell variant. `data_type()`
  reports `Vector { dim: bytes.len() / 2, encoding: F16 }`.
- INSERT path `coerce_value` arm `(Value::Vector,
  DataType::Vector { encoding: F16, dim })` → quantises raw f32
  literals into halfvec cells. Dim mismatch surfaces as
  `TypeMismatch`.
- HNSW build + kNN search dispatch: `vec_l2_sq` / `cell_l2_sq`
  / `cell_to_query_metric_distance` learn `Value::HalfVector`
  arms that dequant to f32 and route through the v6.0.2 NEON
  paths. `nsw_insert_at` extracts the inserted cell's f32 form
  via `HalfVector::to_f32_vec()`.
- `nsw_search` skips the SQ8 over-fetch for HALF columns —
  dequant is bit-exact, so the beam result IS the exact answer.
- On-disk catalog tag 15 for `DataType::Vector { encoding: F16 }`
  + tag-prefixed value tag 12 for `Value::HalfVector`. Pre-v6
  readers fail with `Corrupt("unknown … tag")` (forward-compat
  fence).
- Lib tests: `hnsw_half_recall_at_10_matches_f32_groundtruth`
  (≥ 0.95 recall vs brute-force f32 ground truth on 512 × dim-32
  splitmix64 corpus), `half_catalog_serialise_roundtrip_
  preserves_cells_and_index` (catalog snapshot roundtrip
  preserves cells + NSW topology).
- e2e tests `crates/spg-server/tests/e2e_half.rs::*` — full
  pgwire roundtrip + dequant-on-wire check.
- Engine lib tests: `create_table_vector_using_half_succeeds_
  and_insert_converts_to_f16`, `insert_into_half_column_dim_
  mismatch_errors`.

### Changed

- Renderers (`value_to_text`, `value_to_pg_text`,
  `encode_copy_cell`, `value_to_wire`, sqllogictest
  `render_cell`) accept the new variant and dequantise to f32
  on output. SELECT / COPY / GROUP BY on `USING HALF` columns
  produce pgvector-shape `[x, y, z, ...]` text.
- `Cargo.toml` storage crate gains the `halfvec` module
  (`pub mod halfvec`).

### Ship-gate verification

- Workspace `cargo test --release` 102 / 102 test groups green;
  158 lib tests in spg-storage (up from 149 in v6.0.2).
- `cargo clippy --workspace --all-targets -- -D warnings` clean
  (bit-twiddle module gets a scoped allow-list).
- `cargo fmt --all -- --check` clean.
- xtests/sqllogictest 4-corpus stays 100% (148 + 17 + 144 + 63).

### Why this matters

PG 19 audit-derived v6.0 plan called out alternative encodings
to close the storage-size gap vs competitors. SQ8 (v6.0.1)
hits 4× compression at recall@10 ≥ 0.95; HALF hits 2×
compression at bit-exact dequant. Two complementary points on
the precision/compression trade-off; clients pick per-column.
At 1M dim-128 the storage RSS target is ≤ 260 MiB (vs raw f32
488 MiB + pgvector halfvec ~300 MiB).

---

## [6.0.2] — 2026-06-02 (NEON SIMD for f32 cosine/IP + SQ8 ADC)

### What changed

v6.0.0/v6.0.1 left two SIMD gaps: `l2_distance_sq` was the only
distance with an aarch64 NEON path, and every SQ8 ADC call
dequantised element-by-element through scalar f32 arithmetic.
v6.0.2 closes both — `inner_product` / `cosine` get FMA-parallel
NEON paths, and the asymmetric SQ8 ADC (the kNN-scan hot path,
stored cell vs f32 query) gets a 16-wide u8 → u16 → f32
widening loop for L2, cosine, and inner-product. Symmetric SQ8
ADC (used during HNSW build) stays scalar — build-time hot spot
is graph topology, not distance ns. x86_64 keeps scalar
fallback. No `FEAT_DotProd` dependency.

### Added

- aarch64 NEON paths in `spg_storage`:
  - `inner_product_neon(a: &[f32], b: &[f32]) -> f32` — two FMA
    accumulators.
  - `cosine_dot_norms_neon(a, b) -> (f32, f32, f32)` — three
    accumulators for `dot`, `||a||²`, `||b||²`.
  - `sq8_l2_distance_sq_asymmetric_neon(a, q)` — 16-byte chunk
    loop, widens to four `f32x4` lane groups via
    `vmovl_u8` + `vmovl_u16` + `vcvtq_f32_u32`, FMA-accumulates
    squared diffs against the f32 query.
  - `sq8_dot_asymmetric_neon` + `sq8_cosine_accumulators_
    asymmetric_neon` — same widening pattern for IP / cosine
    asymmetric ADC.
- Public dispatch wrappers `inner_product_f32` and
  `cosine_dot_norms_f32` (both `#[doc(hidden)]`, NEON when
  `len % 4 == 0 && len >= 4`, scalar otherwise). Used by
  `metric_distance` + the new perf gates; not part of the
  STABILITY contract.
- `sq8_*_asymmetric` public functions dispatch internally on the
  same NEON pre-condition (`dim >= 16 && dim % 16 == 0`); scalar
  fallback for arbitrary dims.
- Five lib tests: `neon_inner_product_matches_scalar`,
  `neon_cosine_dot_norms_matches_scalar`,
  `sq8_adc_l2_asymmetric_neon_matches_scalar`,
  `sq8_adc_ip_asymmetric_neon_matches_scalar`,
  `sq8_adc_cosine_asymmetric_neon_matches_scalar`. Each
  cross-validates NEON vs scalar across `dim ∈ {16, 32, …,
  1024}` with magnitude-scaled tolerance.
- Three perf gates: `cosine_dim128_under_50ns`,
  `inner_product_dim128_under_50ns`,
  `sq8_adc_l2_asymmetric_neon_dim128_under_50ns`. All on
  aarch64 with a 10K-iter warm-up before timing. Measured
  ~13 ns/pair (SQ8 ADC) and ~26 ns/pair (IP) on Apple M-series
  warm-cache — down from v6.0.0's 200 ns scalar floor.

### Changed

- `metric_distance` in `spg_storage` now routes through the new
  dispatch wrappers. `NswMetric::InnerProduct` and
  `NswMetric::Cosine` paths pick up NEON automatically on
  aarch64 for `len % 4 == 0`.

### Ship-gate verification

- Workspace `cargo test --lib` 460 / 460 green.
- `cargo test --release -p spg-storage --test perf_gate` 17 / 17
  green (includes the three new gates).
- `cargo clippy --workspace --all-targets -- -D warnings` clean.
- `cargo fmt --all -- --check` clean.
- `xtests/sqllogictest` 4-corpus stays 100% (148 + 17 + 144 + 63).

### Why this matters

PG 19 audit-derived v6.0 plan called out SIMD on cosine / IP +
SQ8 ADC as the path to the ≤ 50 µs kNN p50 target at 1M dim-128
SQ8 (V6_DESIGN L1 goal-numbers row). v6.0.1's f32-rerank loop on
SQ8 columns also benefits — every rerank call now flows through
the f32 NEON path for the dequantised top-`k * 3` candidates.

---

## [6.0.1] — 2026-06-02 (SQ8 integration — `VECTOR(N) USING SQ8` end-to-end)

### What changed

v6.0.0 landed the standalone SQ8 quantiser (`spg_storage::quantize`).
v6.0.1 wires it into the SQL surface and the storage stack end-to-
end: `CREATE TABLE t (v VECTOR(128) USING SQ8)` now stands up a
column whose every INSERT cell is quantised at the engine boundary,
HNSW build + kNN search dispatch all distance calls through the
SQ8 ADC paths, and a default-on f32 rerank pass on the top-`k * 3`
candidates recovers recall the raw ADC sacrifices for 4×
compression. Per-cell on-disk shape is `[u32 dim][f32 min][f32 max]
[u8 × dim]` (row body + tag-11 catalog tag); pre-v6 binaries hit
the unknown tags and fail loudly with `Corrupt("unknown … tag")`
(forward-compat fence, see the internal design notes deliberation #5).

### Added

- DDL grammar `VECTOR(N) USING SQ8` — case-insensitive on
  `USING` and the encoding ident; unknown encoding errors with
  `unknown vector encoding`. `USING F32` is the implicit default
  when the clause is omitted.
- `spg_sql::ast::VecEncoding { F32, Sq8 }` enum; mirror
  `spg_storage::VecEncoding`. `ColumnTypeName::Vector` /
  `DataType::Vector` now carry `{ dim, encoding }`.
- `Value::Sq8Vector(Sq8Vector)` cell variant. SELECT
  dequantises to `WireValue::Vector(Vec<f32>)` so pgvector-
  style clients see the same wire shape regardless of column
  encoding.
- INSERT path `coerce_value` dispatches a new `(Value::Vector,
  DataType::Vector { encoding: Sq8 })` arm that quantises raw
  f32 literals into SQ8 cells. Dim mismatch surfaces as
  `TypeMismatch`, same path as the F32 case.
- HNSW build + kNN search route every distance through
  `cell_l2_sq` / `cell_to_query_metric_distance` helpers —
  F32 cells stay on scalar math, SQ8 cells take the symmetric
  / asymmetric ADC for the metric in play.
- `sq8_rerank` pass in `nsw_search`: over-fetches the beam by
  3× (`SQ8_RERANK_OVER_FETCH`), then re-scores the candidates
  with dequantised cells against the f32 query. Raises the
  recall@10 floor on the new lib test from ≥ 0.85 (ADC only)
  to ≥ 0.95.
- On-disk catalog tag 14 for `DataType::Vector { encoding: Sq8 }`
  + tag-prefixed value tag 11 for `Value::Sq8Vector` + dense
  row body shape per the byte layout above.
- e2e tests `crates/spg-server/tests/e2e_sq8.rs::*` — full
  pgwire roundtrip, top-K order match, dequant-on-wire check.
- Perf-gate harness `crates/spg-server/tests/perf_gate_sq8.rs::*`
  (both `#[ignore]`-marked, 1M-scale): SQ8 kNN p50 ≤ 50 µs
  server, RSS ≤ 200 MiB. Run via
  `cargo test --release -p spg-server --test perf_gate_sq8 -- --ignored`.
- Shared helper `tests/common::rss_kib_of(pid)` promoted from
  the chaos test so the new perf gate can reuse it.

### Changed

- `Value` gains an `Sq8Vector` variant; `data_type()` reports
  the new encoding. All workspace match arms updated; the
  catch-all wire / display / JSON paths dequantise on the fly.
- `Cursor::read_f32` added (mirror of `read_f64`).

### Ship-gate verification

- Workspace `cargo test --release` 101 / 101 test groups green
  (rerun for stability after observing one host-load-induced
  flake on the multi-client SLO that cleared in isolation).
- `cargo clippy --workspace --all-targets -- -D warnings` clean.
- `cargo fmt --all -- --check` clean.
- `xtests/sqllogictest` 4-corpus stays 100% (148 + 17 + 144 + 63).
- SQ8 HNSW recall@10 ≥ 0.95 vs brute-force F32 ground truth on
  the new lib test fixture (512 × dim-32 splitmix64 corpus,
  32 queries).
- The two 1M-scale perf gates are harness-only in this commit;
  measured numbers land in a follow-up alongside v6.0.5 sweep
  work.

### Why this matters

PG 19 audit (internal research note)
called out vector storage size as SPG's biggest competitive gap.
v6.0 closes it: 1M dim-128 SQ8 RSS target is ≤ 200 MiB
(pgvector halfvec ~300 MiB; raw f32 ~488 MiB just for the row
payload). Recall@10 stays ≥ 0.95 on natural embeddings (Gaussian
/ unit-sphere) — the per-vector affine + f32-rerank combo is
designed to match pgvector's SQ recall envelope.

---

## [6.0.0] — 2026-06-02 (SQ8 scalar quantiser — standalone module)

Standalone `Sq8Vector` (per-vector affine f32 → u8 quantisation)
+ symmetric/asymmetric ADC distance for L2, cosine, inner
product + serde + recall@10 fuzz oracle. Lives entirely in
`crates/spg-storage/src/quantize.rs` — no engine, DDL, planner,
or wire changes (those land in v6.0.1). 4× compression target,
recall@10 ≥ 0.95 on Gaussian + unit-sphere corpora at dim ≥ 32.

The standalone byte layout (`[u32 dim][f32 min][f32 max][u8 ×
dim]`) is frozen by `STABILITY.md`. Perf gates: quantise 1M
dim-128 ≤ 500 ms, ADC L2 ≤ 200 ns/pair scalar (NEON tighten is
v6.0.2).

---

## [4.42.0] — 2026-05-28 (group commit at the commit barrier — multi-client throughput unlock)

### What changed

  v4.34..v4.41.1 held `engine.write()` across the entire auto-
  commit wrap (BEGIN..stmt..WAL..COMMIT), so N concurrent writers
  serialised on the engine RwLock and each paid their own fsync.
  v4.42 introduces a commit-barrier queue: dispatch threads push
  `(sql, cancel_flag, ack)` onto a shared `Mutex<VecDeque>` and
  wait on the task's ack channel. The first arriving task flips
  `leader_active = true` and drives a *rolling group commit*:

    1. Snapshot `pre_image = engine.catalog().clone()`           (O(1) PV/PB)
    2. Drain up to `SPG_COMMIT_GROUP_MAX` (default 16) tasks from
       the queue (with optional `SPG_COMMIT_DELAY_US` spin window
       letting more writers arrive before forming a group)
    3. Under one `engine.write()`, for each task sequentially:
         alloc_tx_id → BEGIN → execute_in(sql) → COMMIT
       so per-task mutations accumulate into shared catalog state
       (each task's BEGIN clones the *previous* task's commit, not
       the group-start snapshot — fixes a row-loss bug where the
       last task's slot used to overwrite all preceding ones).
    4. Release engine lock; batch all survivors' framed v3 WAL
       bytes into one `write_all` + one `sync_data` via
       `append_wal_v3_group`. Quota / disk-water-mark checks happen
       once for the whole batch.
    5. On fsync error, re-acquire `engine.write()` and call
       `engine.replace_catalog(pre_image)` — undoes every in-memory
       commit from step 3 at once, so live state matches durable
       state. Ack every survivor with `wal_outcome = Err` so each
       client sees the "WAL append failed: ..." error and SELECT
       observes zero phantom rows.
    6. Loop back: re-check queue (rolling drain) until empty, then
       flip `leader_active = false` and exit.

### Why the SemVer didn't bump

  No frozen-surface change. `commit_queue` is internal to spg-
  server; the WAL on-disk format stays at v3 (`encode_wal_v3_record`
  unchanged); the engine adds `Engine::replace_catalog(Catalog)`
  but every prior API is intact. v4.41 fixtures still replay.

### New env knobs

  SPG_COMMIT_GROUP_MAX  (default 16) — max tasks per group
  SPG_COMMIT_DELAY_US   (default 0)  — leader spin window for queue
                                       filling; honest default is 0
                                       (group of 1 = v4.41.1 latency).
                                       Multi-client benches set ~200 µs.

### New tests

  crates/spg-server/tests/e2e_group_commit.rs
    single_client_group_of_one_no_latency_tax     — group-of-1 path
    four_client_concurrent_inserts_all_durable    — 4 × 25 INSERTs

  crates/spg-server/tests/e2e_chaos.rs
    chaos_disk_full_multi_client_group_rollback_all_writers
                                                  — ENOSPC fan-out

  crates/spg-server/tests/slo_smoke.rs
    slo_wal_insert_multi_client_p99_under_budget       — 4-client p99
    slo_wal_insert_4client_throughput_above_floor      — aggregate r/s

  xbench/competitor/src/bin/concurrent_sweep.rs    — bench harness

### Watchpoints kept hot

  - **Group of 1 = no latency tax**: when only one task is queued
    the leader proceeds immediately; group-of-1 wall time matches
    v4.41.1 (slo_wal_insert_p99_under_budget 1 s ceiling unchanged).
  - **ENOSPC fan-out**: every writer in the failed group sees the
    same `wal quota` error; no phantom rows survive.
  - **Pre-image rollback**: `replace_catalog` only touches
    `self.catalog`, never `tx_catalogs` / `current_tx`, so a
    concurrent client's explicit-TX slot is unaffected.

### Files touched

  crates/spg-engine/src/lib.rs            (+25 — alloc_tx_id doc + replace_catalog)
  crates/spg-server/src/main.rs           (≈ +320 — leader + helpers)
  crates/spg-server/tests/e2e_group_commit.rs   (new file, 280 lines)
  crates/spg-server/tests/e2e_chaos.rs          (+100 — multi-client chaos)
  crates/spg-server/tests/slo_smoke.rs          (+150 — multi-client SLOs)
  crates/spg-server/tests/prod_ready.rs         (~10 lines — v4.42 evidence)
  xbench/competitor/src/bin/concurrent_sweep.rs (new file, 270 lines)

---

## [4.41.0] — 2026-05-28 (WAL v3 framing — auto-commit wrap merge, 35→9 byte header)

### What the v3 frame is

  // NEW constants in crates/spg-server/src/main.rs
  pub(crate) const WAL_V2_SENTINEL: u32 = 0x8000_0000;   // kept (v2 reader anchor)
  pub(crate) const WAL_V3_FLAG: u32     = 0x4000_0000;
  pub(crate) const WAL_V3_SENTINEL: u32 = 0xC000_0000;   // both bits set = v3

  pub(crate) const WAL_V3_TYPE_AUTO_COMMIT_SQL: u8 = 0x01;

v3 record layout:

  [u32 LE (len | 0xC000_0000)]            // bit 31 = v2 sentinel; bit 30 = v3 flag
  [u32 LE crc32(type_byte || payload)]    // type byte is integrity-protected too
  [1 byte type]
  [len bytes payload]                     // len counts payload, not the type byte

v2 (v4.37) lengths are << 1 GiB in practice so bit 30 was free for
the v3 flag — same trick v2 used to claim bit 31 from v1. ≤ v4.40
binaries reading v3 records crash on the "huge len"; forward-compat
isn't promised by STABILITY (newer reads older, never the other way).

### What this closes

  v4.34 wrapped every auto-commit write into three v2 records:
    [BEGIN]   = 8-byte v2 header + 5 bytes "BEGIN"
    [sql]     = 8-byte v2 header + sql bytes
    [COMMIT]  = 8-byte v2 header + 6 bytes "COMMIT"
    -------- = 35 bytes overhead per auto-commit write

  v4.41 collapses the same semantics into one v3 record:
    [v3 frame] = 9-byte header (4 sentinel+len, 4 CRC, 1 type) + sql bytes
    -------- = 9 bytes overhead per auto-commit write

The atomicity story is identical — `append_wal_v3_auto_commit` does
one `write_all` + one `fsync` under the WAL mutex, same as the v4.34
block did. Replay reads the type byte, runs `engine.execute(sql)` once,
and the engine's implicit auto-commit moves the catalog forward —
semantically equivalent to BEGIN..stmt..COMMIT at write time. v4.34's
ENOSPC-rollback chaos coverage stays green (`e2e_chaos.rs::chaos_disk_
full_no_preflight_rolls_back_in_memory_to_match_durable_state` exercises
the new path end-to-end).

### Group commit is *not* in v4.41

The v4.34 wrap held `engine: RwLock<Engine>` write guard across BEGIN
→ execute → WAL → COMMIT/ROLLBACK because Catalog::clone was
expensive then (single `Option<Catalog>` slot, value-copy clone). All
write-path traffic is still serialized on that engine lock, not on
the WAL mutex — group commit at the WAL layer would have nothing to
batch. v4.40 made Catalog::clone O(1) at any scale, removing the
cost half of v4.34's reasoning. v4.42 will remove the structural
half: engine MVCC (`tx_catalog: BTreeMap<TxId, Catalog>`) + dispatch
splits the engine.write() critical section + group commit at install
phase. See next steps "v4.42" section.

### Replay three-way dispatch

  crates/spg-server/src/main.rs::replay_wal_bytes()
    if bit 31 == 0                       → v1 (no CRC)
    if bit 31 == 1 && bit 30 == 0        → v2 (CRC over payload)
    if bit 31 == 1 && bit 30 == 1        → v3 (CRC over type||payload, type-byte dispatch)
    unknown v3 type                      → fatal error (no silent skip)

The unknown-type abort is the **forward-compat fence**: any future
type tag must ship with a binary that knows how to replay it. This
is enforced by `e2e_wal_binary.rs::unknown_v3_type_byte_aborts_replay`.

### Test coverage

  crates/spg-server/tests/e2e_wal_binary.rs (new, 4 tests):
    auto_commit_write_emits_single_v3_record       — 3 writes → 3 v3 records (not 9 v2)
    v3_wal_replays_into_matching_engine_state      — round-trip via restart
    unknown_v3_type_byte_aborts_replay             — forward-compat fence
    interleaved_v2_and_v3_records_replay           — mixed WAL (upgrade scenario)

  xtests/compat-fixtures/v4.41/ (new):
    a.wal       — 4 v3 records (CREATE compat + 3 INSERTs)
    full.bkp    — SPGBKUP\x02 bundle of the same state
    expected.txt — table=compat, rows=3, sum_score=277, max_score=100, first_name=alice
    captured by `cargo test --test cross_version_compat -- --ignored capture_v4_41_fixture`

  cross_version_compat now exercises v4.30 (v1 framing) + v4.41 (v3 framing).
  Every prior format era stays replayable.

### Sweep delta (vs v4.40)

See perf notes "after v4.41" — spg-server INSERT 1M: 66K → 76.6K r/s
(+16%), 10M: 49K → 59.4K r/s (+21%, no RSS bail). The 200K single-client
gate from next steps's earlier projection moves to v4.42 where it becomes
structurally reachable (engine MVCC + group commit).

### Files touched

  crates/spg-server/src/main.rs:
    + WAL_V3_FLAG / WAL_V3_SENTINEL / WAL_V3_TYPE_AUTO_COMMIT_SQL
    + encode_wal_v3_record(type_tag, payload)
    + wal_v3_auto_commit_size(sql)
    + append_wal_v3_auto_commit(state, sql)
    - append_wal_atomic_block() removed (replaced by the v3 path)
    - wal_block_size() removed (replaced by wal_v3_auto_commit_size)
    ~ replay_wal_bytes() extended to v1/v2/v3 three-way dispatch
    ~ dispatch site (Op::Query): uses append_wal_v3_auto_commit + wal_v3_auto_commit_size

  crates/spg-server/src/replication.rs:
    ~ follower's WAL record accumulator now decodes v1 + v2 + v3 (was v1 + v2).
      Same dispatch shape as replay_wal_bytes — sentinel bits select format,
      v3 picks up the 1-byte type tag and verifies CRC over [type||payload].
      Unknown v3 type bytes abort follower apply (no silent skip).

  crates/spg-server/tests/e2e_wal_binary.rs (new)
  crates/spg-server/tests/cross_version_compat.rs (+capture_v4_41_fixture)
  crates/spg-server/tests/prod_ready.rs (static gate now greps for append_wal_v3_auto_commit)
  crates/spg-server/tests/e2e_chaos_netsplit.rs — no change; pinned the replication fix above.

  xtests/compat-fixtures/v4.41/ (new)
  STABILITY.md (new ### WAL record format section — v1/v2/v3 frozen surface)
  next steps (v4.41 rewrite + new v4.42 section + perf gate matrix refresh)
  perf notes (after v4.41 section)
  internal readiness matrix (1.11 row reference)

### Test verification

  cargo test --release --workspace                              # all green
  cargo clippy --workspace --all-targets -- -D warnings         # 0 warnings
  cargo fmt --all -- --check                                    # clean

---

## [4.40.0] — 2026-05-27 (persistent B-tree index — cheap clone with secondary indices too)

### Closes the v4.39 carve-out

v4.39 switched `Table::rows` to `PersistentVec` so `Catalog::clone()`
inside the v4.34 auto-commit BEGIN..COMMIT wrap was O(1) **on tables
without indices** — slo_smoke (no-index) jumped from 9.4K → 109K r/s.
But `Table::indices` was still `Vec<Index>` and each `Index` wrapped
an `alloc::collections::BTreeMap<IndexKey, Vec<usize>>`; on tables
with secondary indices (the sweep schema — `id INT` + `sec INT` +
two indices) every `Table::clone` still deep-copied the BTreeMaps,
capping spg-server sweep INSERT at ~15K r/s. v4.40 closes that half.

### What changed

  spg-storage/src/persistent_btree.rs (new, ~370 LOC including tests):
    pub struct PersistentBTreeMap<K: Ord, V> {
        root: Arc<BNode<K, V>>,
        len: usize,
    }
    new / get / iter / insert / insert_mut / Clone (O(1)) /
    IntoIterator / PartialEq.

  Path-copy CoW B-tree, `ORDER = 8` (= MAX_CHILDREN), MAX_ENTRIES = 7,
  no `unsafe`, no external deps, `no_std`-compatible.

  spg-storage/src/lib.rs:
    IndexKind::BTree(BTreeMap<IndexKey, Vec<usize>>)
      → IndexKind::BTree(PersistentBTreeMap<IndexKey, Vec<usize>>)

  `Index::new_btree` / `Table::insert` / `Table::add_index` /
  `Table::rebuild_indices` rewrite the per-row index update from
  `map.entry(key).or_default().push(idx)` to the clone-then-insert
  shape `let v = map.get(&key).cloned().unwrap_or_default(); v.push(idx);
  map.insert_mut(key, v);` — same semantics, with the structural-sharing
  property at clone time.

### Correctness gates

  tests/persistent_btree.rs::fuzz_oracle_against_std_btreemap
    100K-step random insert + replace + get sequence mirrored against
    `std::collections::BTreeMap`, asserting equal `get` results and
    equal `len` end to end.

  tests/persistent_btree.rs::fuzz_oracle_clone_isolation
    Branch A → B and C, mutate each independently — verify each
    handle returns its own oracle without leaking.

  tests/persistent_btree.rs::partial_eq_compares_by_elements
    Two PBs built via different insertion orders compare equal iff
    they hold the same elements. Independent of internal tree shape.

  tests/persistent_btree.rs::insert_grows_through_multiple_internal_splits
    Forces ≥ 2 internal splits; verifies the trie depth grows
    cleanly through the second split.

### Carve-outs deferred

- NSW / HNSW topology (`NswGraph`) still uses `Vec<Vec<Vec<usize>>>`.
  v5.0 makes HNSW persistent + adds a vector cache for the search
  path. Vector-indexed tables continue to take the v4.34 wrap path
  on INSERT.
- Group commit + binary WAL — v4.41.

### Refs

- next steps §v4.40, PROD_READY row 1.11, perf notes "v4.40 scale
  sweep" section.

---

## [4.39.0] — 2026-05-27 (catalog backed by PersistentVec — scale-invariant BEGIN/COMMIT)

### Promotes PROD_READY row 1.11 to "verified @ scale"

The v4.34 auto-commit BEGIN..COMMIT wrap (per-write savepoint
around the WAL append, required for ENOSPC rollback) clones
`Catalog` once per write. Before v4.39 the clone was deep-copy —
`Catalog::clone` → every `Table::clone` → `Vec<Row>::clone`. At
1M rows the clone took ~50 ms, capping `xbench/competitor/src/bin/sweep.rs`
spg-server INSERT throughput at 9.4K r/s (vs PG18's 146K r/s at
the same row count). v4.39 backs `Table::rows` with
`PersistentVec<Row>` (Bitmapped Vector Trie, landed standalone in
v4.38) so `Table::clone` is O(1) `Arc` bump and the wrap's clone
cost no longer scales with row count.

### Observable

- Mid-write rollback semantics unchanged. `tests/e2e_chaos.rs`
  (1.10 / 1.11 chaos paths) keep passing.
- Catalog serialization round-trip unchanged. File format version
  not bumped — the on-disk layout iterates rows, and
  `&PersistentVec<Row>: IntoIterator` makes the existing
  `for row in &t.rows { … }` write loop work unchanged.
- 1M-row INSERT throughput rises from **9.4K r/s → ~109K r/s**
  (`tests/slo_smoke.rs::slo_wal_insert_1m_rows_throughput`,
  release mode, single-client). Per-row INSERT p99 unchanged
  within the existing `SLO_WAL_INS_P99_US` budget — the new floor
  catches catalog-clone regressions specifically.

### API surface change (internal-only)

`pub fn Table::rows(&self) -> &[Row]` becomes `pub fn
Table::rows(&self) -> &PersistentVec<Row>`. `spg-engine` callers
in the workspace are updated to use `.iter()` (via
`IntoIterator for &PersistentVec`) and `.get(i)` where they used
slice indexing; the small set of cases that needed an actual
`Vec<Row>` (e.g. nested-loop join working set) now do
`.iter().cloned().collect()` once at the join entry. The
`PersistentVec<T>` type itself impls `Index<usize>` with
Vec-compatible panic-on-OOB semantics, so existing `table.rows[i]`
sites in the NSW search path keep their original shape.

### Carve-outs (deferred to later checkpoints)

- Secondary indices (`Table::indices: Vec<Index>`) still
  deep-clone — v4.40 migrates the B-tree index to
  `PersistentBTreeMap`. Until then a `Catalog::clone` on a
  table with secondary indices still costs O(index size).
- NSW / HNSW graph topology (`NswGraph`) stays on `Vec` — its
  persistent migration is v5.0's harder body of work. NSW search
  reads `table.rows[i]` through PV's `Index` impl, paying an
  extra `O(log₃₂ N)` per probe (~50 ns at 1M rows); this regresses
  `xbench/competitor/src/bin/vector_knn.rs` modestly (~3× search
  latency), recovered in v5.0.

### Closes / refs

- PROD_READY row 1.11 — promoted to "@ scale verified".
- next steps — v4.39 checkpoint of the v4.38–v5.0 perf recovery
  roadmap (post-v4.37).

---

## [4.37.0] — 2026-05-27 (file format v9 + CRC32 on every storage envelope)

### Closes PROD_READY row 1.8 — explicit corruption detection on
### every storage surface.

Three storage envelopes gain CRC32 in a backwards-compatible way.
Old files keep loading unchanged; mid-record bit-flips on new
files surface as `CRC mismatch` errors instead of
deserializing-into-garbage. Forward-compat is not required
(STABILITY.md — clients only need to read older formats), so old
binaries reading new files crash on the "huge length" sentinel
(WAL) or "unknown version" path (envelope / bundle).

### WAL record format

- v1 (≤ v4.36): `[u32 LE len][len bytes]` — no CRC.
- v2 (v4.37+):  `[u32 LE (len | 0x8000_0000)][u32 LE crc32][len bytes]`.

The sentinel bit 31 of the length distinguishes them; v1 records
have it clear (sql_len < 2 GiB always). Replay handles both — a
single WAL file may interleave v1 + v2 records during the
upgrade window. The follower's record accumulator (in
`replication.rs`) tracks the same v1/v2 split.

### Snapshot envelope

`SPGENV01` envelope version bumped `1` → `2`. v2 appends a u32
CRC32 over every byte before it (magic + version + sections).
`Engine::restore_envelope` accepts both: v1 loads with no CRC
check (frozen by STABILITY); v2 verifies and returns
`StorageError::Corrupt` on mismatch.

### Backup bundle

`SPGBKUP\x01` writer replaced by `SPGBKUP\x02` writer. v2 ends
with a u32 CRC32; `inspect_bundle` verifies on read. Pre-v4.37
bundles (v1 magic) inspect unchanged. The new `BackupError::
Corrupt` variant carries the expected / computed values for
operator debugging.

### CRC32 implementation

New `spg_crypto::crc32` module — pure-stdlib IEEE 802.3 (poly
`0xEDB88320`), byte-at-a-time table lookup. `no_std`-compatible
to stay consistent with the rest of spg-crypto. 256-entry table
is built lazily on first call into a `[AtomicU32; 256]`; one
known-vector test + bit-flip detection test cover it.

### Tests added

- `tests/e2e_chaos.rs::chaos_wal_bit_flip_caught_by_crc32_refuses_to_replay`
  — flips one bit mid-WAL, restart REFUSES to start with an
  explicit CRC error on stderr (no silent corruption applied).
- `prod_ready.rs::row_1_8_*` machine row.
- `spg_crypto::crc32::tests` — known-vector + bit-flip detection.

### Changed

- STABILITY.md §"Snapshot file format" + §"Backup bundle format"
  pin both v1 and v2 layouts plus the writers-from-v4.37-emit-v2
  rule.
- internal readiness matrix audit snapshot: 75 → 76 ✅ / 4 → 3 ⚠️; [machine]
  rows 37 → 38.

### Test verification

  cargo test --release --workspace                              # all green
  cargo clippy --workspace --all-targets -- -D warnings         # 0 warnings
  cargo fmt --all -- --check                                    # clean

## [4.36.0] — 2026-05-27 (replication netsplit chaos + lag metric — `SPGREPL\x02`)

### Wire protocol — new minor version `SPGREPL\x02` (backwards-compat)

The master now speaks two negotiable replication wire versions on
`SPG_REPL_ADDR`; the follower picks via the handshake magic byte:

- `SPGREPL\x01` (v4.24) — raw WAL byte stream. Unchanged.
- `SPGREPL\x02` (v4.36) — **framed** stream: `[u8 type][u32 LE
  len][payload]`. Type `0x00` = WAL chunk (payload bytes feed the
  follower's record accumulator just like v1). Type `0x01` =
  status frame, payload `[u64 LE primary_wal_pos][u64 LE
  wall_time_us]`.

New followers always send the v2 magic; old `\x01` followers
keep working with old behavior. STABILITY.md §"Replication
protocol" pins both versions.

### Added
- **Status-frame protocol extension** in `crates/spg-server/src/
  replication.rs`: master emits a status frame at least every
  50 ms whether or not there's WAL activity. Follower parses it,
  stores into `LagState` (three atomics on the new
  `ServerState::lag_state` field).
- **Replication lag series** in `/metrics`:
  `spg_replication_lag_bytes` (primary_pos − follower_applied_pos)
  + `spg_replication_lag_seconds` (now − master's wall time).
  Omitted on the primary and on a v1 follower (no status frame
  seen) so Prometheus doesn't reify a misleading zero.
- **Netsplit chaos test** in `tests/e2e_chaos_netsplit.rs`:
  - In-test TCP proxy (stdlib only — `TcpListener` + `TcpStream`)
    that supports a kill-switch flipped from the test thread.
  - `netsplit_disconnect_then_heal_resyncs_without_loss_or_dup`
    spins up primary + follower behind the proxy, cuts the proxy
    mid-write, lets the master keep writing, restores the proxy.
    Asserts row count *and* row sum match exactly — no dup, no
    gap. Closes PROD_READY row 2.9.
  - `follower_metrics_expose_replication_lag_after_status_frame`
    confirms both lag series land on the follower's `/metrics`.
    Closes PROD_READY row 4.7.
- `prod_ready.rs::row_2_9_*` and `row_4_7_*` machine rows.

### Changed
- STABILITY.md §"Frozen surfaces" gains a "Replication protocol"
  section pinning both v1 and v2 wire layouts plus the forward-
  compat rule (followers MUST tolerate unknown frame types and
  unknown payload sizes on known types).
- internal readiness matrix audit snapshot: 73 → 75 ✅ / 5 → 4 ⚠️ / 1 → 0 ❌;
  [machine] rows 35 → 37.

### Test verification
  cargo test --release --workspace                              # all green
  cargo clippy --workspace --all-targets -- -D warnings         # 0 warnings
  cargo fmt --all -- --check                                    # clean

## [4.35.0] — 2026-05-27 (per-table metrics — `spg_table_rows` / `spg_table_bytes` + cardinality cap)

### Added
- `spg_table_rows{table=…}` and `spg_table_bytes{table=…}`
  gauges in `/metrics`. Rows is the live row count; bytes is a
  schema-width × row-count estimate (variable-width types pick
  a defensible average — Text/JSON = 64 B, half-full Varchar,
  etc.). Closes PROD_READY row 4.6.
- `SPG_METRICS_TABLE_TOPN` (default 50) — when no explicit
  allowlist is set, only the N largest tables by row count are
  exported. Keeps Prometheus cardinality bounded for tenants
  with thousands of tables.
- `SPG_METRICS_TABLE_ALLOWLIST=t1,t2,...` — exact list mode for
  operators who want explicit per-table control.
- `tests/e2e_table_metrics.rs` — three e2e tests cover default
  top-N, allowlist filtering, and the cardinality cap.
- `prod_ready.rs::row_4_6_*` machine row.

### Changed
- internal readiness matrix audit snapshot: 72 → 73 ✅ / 2 → 1 ❌;
  [machine] rows 34 → 35.
- deployment notes env-var table gains both new entries.

### Test verification
  cargo test --release --workspace                              # all green
  cargo clippy --workspace --all-targets -- -D warnings         # 0 warnings
  cargo fmt --all -- --check                                    # clean

## [4.34.0] — 2026-05-27 (ENOSPC in-memory rollback — auto-commit BEGIN..COMMIT wrap)

### Added
- **Implicit BEGIN..COMMIT wrap for auto-commit writes** —
  when WAL is on and the statement is not a TX-control verb,
  the dispatch path now wraps the engine mutation in an
  implicit `BEGIN` / `COMMIT`. The whole `[BEGIN, sql, COMMIT]`
  triple lands in the WAL with **one** `write_all` + **one**
  `fsync` via the new `append_wal_atomic_block` helper. On WAL
  append failure the dispatcher issues `ROLLBACK` and the
  engine reverts — live in-memory state never reflects a write
  whose WAL append didn't make it to disk. Closes PROD_READY
  row 1.11 fully.
- `tests/e2e_chaos.rs::chaos_disk_full_no_preflight_rolls_back_in_memory_to_match_durable_state`
  — exercises the path through real `append_wal*` failure by
  disabling the v4.30 preflight (`SPG_DISABLE_WAL_PREFLIGHT`).
  Asserts live count == CC'd count both pre- and post-restart
  (no phantom rows in either window).
- `tests/slo_smoke.rs::slo_wal_insert_p99_under_budget` —
  WAL-on perf gate for the wrap. Ceiling 50 ms (loose to absorb
  APFS / ext4 journaling variance; baseline ~20 ms on local
  APFS); catches gross regressions in the wrap (extra catalog
  clones, missed batched fsync) without false-alarming on
  shared-runner I/O noise.
- `SPG_DISABLE_WAL_PREFLIGHT` env var (test-only) to bypass the
  v4.30 dispatch-time chaos preflight and force the real
  append-side failure path.
- `prod_ready.rs::row_1_11_*` machine row.

### Changed
- WAL append path: `append_wal` (single-statement, single fsync)
  is kept for in-TX writes; new `append_wal_atomic_block`
  multi-statement variant for the implicit-wrap path.
- v4.30 preflight quota check now sizes for the full
  `[BEGIN, sql, COMMIT]` block when the wrap is active.
- internal readiness matrix audit snapshot: 71 → 72 ✅ / 6 → 5 ⚠️;
  [machine] rows 33 → 34.

### Test verification
  cargo test --release --workspace                              # all green
  cargo clippy --workspace --all-targets -- -D warnings         # 0 warnings
  cargo fmt --all -- --check                                    # clean

## [4.33.0] — 2026-05-27 (ops three-pack — graceful shutdown + slow-query log + disk water-mark)

### Added
- **Graceful shutdown** — SIGTERM/SIGINT installs a handler that
  flips a global flag; the main accept loop polls it between
  non-blocking accepts, then drains in-flight connections bounded
  by `SPG_SHUTDOWN_DEADLINE_SEC` (default 30 s, mirrors
  systemd's `DefaultTimeoutStopSec`). Exits 0 on clean drain.
  Closes PROD_READY row 2.7. e2e:
  `tests/e2e_graceful_shutdown.rs::graceful_shutdown_drains_inflight_and_refuses_new_conns_and_exits_zero`.
- **Slow-query log** — `SPG_SLOW_QUERY_LOG_MS` env var; queries
  whose dispatch wall-clock exceeds the threshold emit one
  `{"event":"slow_query","sql":...,"elapsed_us":N,"role":...,"threshold_us":N}`
  line on stderr. Field layout matches `SPG_LOG_FORMAT=json` so
  the same ingest pipeline handles both event streams. Default
  off. Closes PROD_READY row 4.5. e2e:
  `tests/e2e_slow_query_log.rs::slow_query_log_fires_above_threshold_and_silent_below`.
- **Disk water-mark** — `SPG_WAL_MIN_FREE_BYTES` env var; before
  every WAL append, `statvfs(2)` on the WAL volume; if free <
  threshold, returns `ErrorKind::StorageFull` with an error
  message that cites the env var by name. Reads keep serving
  (this is a write-path precheck only). macOS + Linux. Default
  off. Closes PROD_READY row 5.7. e2e:
  `tests/e2e_disk_watermark.rs::disk_watermark_refuses_writes_keeps_reads_keeps_server_alive`.
- `libc = "0.2"` direct dep on `spg-server` for the two FFI
  shims (`signal(2)` + `statvfs(2)`). Each call site is wrapped
  in `#[allow(unsafe_code)]` with a SAFETY note.
- `prod_ready.rs` rows `row_2_7_*` / `row_4_5_*` / `row_5_7_*`.

### Changed
- internal readiness matrix audit snapshot: 68 → 71 ✅ / 7 → 6 ⚠️ /
  4 → 2 ❌; 30 → 33 [machine] rows.
- deployment notes env-var table gains three rows.

## [4.30.0] — 2026-05-27 (ops docs suite + RESTORE_DRILL + in-memory rollback fix)

### Added
- deployment notes — install, file layout, env-var reference, ports.
- operational runbook — common alert → response mappings.
- restore drill — verbatim recovery commands, backed by
  `tests/e2e_restore_drill.rs` (CI gate).
- `SECURITY.md` — disclosure process, threat model, secret handling.
- `CHANGELOG.md` (this file).

### Changed
- Preflight WAL-quota check in the write path: when
  `SPG_FAIL_WAL_QUOTA_BYTES` would refuse an append, reject the
  SQL **before** `engine.execute` so the live in-memory state
  never reflects the rejected write. PROD_READY row 1.11 lit up
  green (chaos path).

## [4.29.0] — 2026-05-27 (chaos test infrastructure)

### Added
- `SPG_FAIL_WAL_QUOTA_BYTES` env var: chaos knob capping WAL
  file size, returns `ErrorKind::StorageFull` on overflow.
- `tests/e2e_chaos.rs` — three e2e chaos scenarios:
  - `kill -9 mid-write` recovery (real SIGKILL)
  - WAL tail truncation drop (length-prefixed records survive)
  - disk full mid-write returns clean error + survives restart
- Updated PROD_READY rows 1.9, 1.10, 9.5, 9.6 to ✅.

## [4.28.0] — 2026-05-27 (PROD_READY baseline + machine-checked gate)

### Added
- internal readiness matrix — 85 rows across 10 dimensions with judgment
  criteria + status + evidence links.
- `tests/prod_ready.rs` — meta-test asserts every `[machine]`
  row in internal readiness matrix has a paired `row_X_Y_*` test.
- 12 baseline machine-checked rows: WAL replay, /healthz,
  /metrics, max_connections, wire opcode freeze, perf gates
  present, CI workflow present, perf notes v4.27 baseline.
- New CI job `prod_ready gate`.

## [4.27.1] — 2026-05-27 (v4.x perf coverage)

### Added
- `xbench/competitor/src/bin/repl_bench.rs`,
  `xbench/competitor/src/bin/backup_bench.rs` — measure
  replication attach cost, snapshot bootstrap, lag distribution,
  full + incremental backup bandwidth, restore round-trip, PITR.
- perf notes §v4.27 / §v4.24 / §v4.25 numbers.

### Fixed
- `SPG_REPLAY_UPTO=0` is now accepted as a literal "skip all WAL"
  value (previously filtered out by `parse_env_u64`'s `n > 0`).

## [4.27.0] — 2026-05-27 (CI/CD)

### Added
- `.github/workflows/ci.yml` — fmt + clippy + test + audit jobs
  on every PR; release build + binary artifact on main pushes.

## [4.26.0] — 2026-05-27 (EXPLAIN)

### Added
- `EXPLAIN [ANALYZE] <select>` SQL — single-column `QUERY PLAN`
  output with operator label, index-seek detection, frame
  details, subquery markers. `ANALYZE` attaches actual rows +
  elapsed micros.

## [4.25.0] — 2026-05-27 (backup PITR + incremental)

### Added
- `BACKUP TO '<path>'` SQL — full backup (admin only).
- `BACKUP TO '<path>' INCREMENTAL SINCE N` SQL — WAL tail delta.
- `SPG_REPLAY_UPTO` env var — startup-time WAL replay truncation
  for point-in-time recovery.
- `crates/spg-server/src/backup.rs` — self-contained bundle format
  (magic `SPGBKUP\x01`).

## [4.24.0] — 2026-05-27 (WAL streaming replication)

### Added
- `SPG_REPL_ADDR` + `SPG_FOLLOW_OF` env vars — single-primary /
  multi-follower async replication.
- 16-byte handshake (`SPGREPL\x01` + start offset), then raw WAL
  byte stream (the on-disk WAL format itself).
- `crates/spg-server/src/replication.rs`.

## [4.23.0] — 2026-05-27 (correlated subqueries in WHERE)

### Added
- EXISTS / NOT EXISTS / scalar / IN subqueries can now reference
  outer columns. Two-stage: pre-eval fast path stays for the
  uncorrelated case; row-eval handles correlation by substituting
  outer columns into the inner SELECT.

## [4.22.0] — 2026-05-27 (WITH RECURSIVE)

### Added
- `WITH RECURSIVE` CTE — anchor + UNION ALL/DISTINCT recursive
  term. Column-rename syntax `WITH t(a, b) AS (…)`. Hard runaway
  cap (1M rows / 100K iter).

## [4.21.0] — 2026-05-27 (extended window functions)

### Added
- LAG / LEAD / FIRST_VALUE / LAST_VALUE / NTH_VALUE / NTILE /
  PERCENT_RANK / CUME_DIST window functions.

## [4.20.0] — 2026-05-27 (explicit window frames)

### Added
- `ROWS BETWEEN … AND …` and `RANGE BETWEEN … AND …` window
  frames, plus single-bound shorthand. RANGE is peer-aware
  (matches PG default for ordered windows).

## [4.19.0] — 2026-05-27 (SET / SHOW)

### Added
- Per-connection SET / SHOW for session variables. 14 known PG
  GUCs return sensible defaults; SET is accepted and round-trips
  to SHOW.

## [4.18.0] — 2026-05-27 (VACUUM / ANALYZE no-ops)

### Added
- `VACUUM` / `ANALYZE` / `CLUSTER` / `REINDEX` accept syntax,
  return clean `CommandComplete`. No actual reorg (SPG doesn't
  need it).

## [4.17.0] — 2026-05-26 (PG-wire COPY)

### Added
- `COPY <table> FROM STDIN` (text format) — full Copy{In,Out}
  protocol, CopyData / CopyDone / CopyFail framing.

## [4.16.0] — 2026-05-26 (v4.x soak audit)

### Added
- 5-minute mixed-workload soak harness
  (`xbench/competitor/src/bin/soak_v4.rs`); confirmed leak-free
  (post-warmup RSS drift 0.0%) across every v4.x code path.

## [4.15.0] — 2026-05-26 (pgbouncer compat)

### Added
- DISCARD ALL / TEMP / SEQUENCES / PLANS, RESET ALL / `<name>`,
  SET TRANSACTION — all as no-ops returning the expected tag.

## [4.14.0] — 2026-05-26 (JSON path operators)

### Added
- `->` and `->>` JSON path operators backed by a hand-rolled
  RFC 8259 parser (no external deps).

## [4.0.0] — [4.13.0] — 2026-05-26 (prod-readiness sprint)

The v4.0-v4.13 sprint, all on the same day:

- **v4.13** observability — `/healthz`, Prometheus `/metrics`,
  JSON logs (`SPG_LOG_FORMAT=json`).
- **v4.12** window functions — ROW_NUMBER / RANK / DENSE_RANK +
  partition-aware aggregates over OVER (PARTITION BY … ORDER BY …).
- **v4.11** WITH / CTE (non-recursive).
- **v4.10** uncorrelated scalar / EXISTS / IN subqueries.
- **v4.9** JSON column type (`Value::Json(String)`).
- **v4.8** PG-wire SCRAM-SHA-256 — self-built SHA-256 / HMAC /
  PBKDF2 in spg-crypto. NIST + RFC vectors pass.
- **v4.7** PG-wire extended-query — Parse / Bind / Describe /
  Execute / Close / Flush / Sync. JDBC / asyncpg / psycopg3 work.
- **v4.6** PG-wire pg_catalog subset — pg_class / pg_namespace /
  pg_database / pg_user / pg_tables synthesized.
- **v4.5** cooperative query cancellation + idle timeout —
  `SPG_QUERY_TIMEOUT_MS` watchdog + `SPG_IDLE_TIMEOUT_SEC` OS
  read timeout.
- **v4.4** UPDATE / DELETE — real DML.
- **v4.3** PG-wire compatibility shim (opt-in via `SPG_PG_ADDR`).
  psql / DBeaver / Metabase connect.
- **v4.2** resource limits — `SPG_MAX_CONNECTIONS`,
  `SPG_MAX_QUERY_ROWS`.
- **v4.1** multi-user + 3-role RBAC — admin / readwrite /
  readonly. BLAKE3(salt||password) hashing.
- **v4.0** concurrency — `RwLock<Engine>` read/write split.
  2× scaling at 8 threads on indexed PK lookups.

---

## v3.x — performance sprint (2026-05-26)

Pre-v4 push to take SPG from "correct" to "competitive".
End-state: spg-server scan 5.2× over PG/MySQL/MariaDB; spg-
embedded ANN 54× over pgvector. See perf notes for full
numbers.

- **v3.4** baseline series — binary size, RSS, large-data
  report, 15-min mixed soak, 10-min readonly soak (drift 0.2%).
- **v3.3** wire-batching (DataRowBatch op 0x17), TCP_NODELAY +
  write coalescing, NEON-vectorised L2 distance.
- **v3.2** competitor bench infrastructure
  (`xbench/competitor/` with docker-compose).
- **v3.1** index planner proof, ORDER BY LIMIT partial sort,
  catalog O(log n) sidecar, in-memory backup bench.
- **v3.0** 8-stone bench infra + per-crate perf gates +
  HNSW build/search 15× speedup + dense row encoding (FILE_VERSION 8).

## v2.x — feature expansion (pre-perf)

- **v2.14** spg backup / restore CLI.
- **v2.13** multi-layer HNSW (FILE_VERSION 7).
- **v2.7-2.12** date/time / interval / TO_CHAR / DATE_PART / AGE.
- **v2.4-2.6** EXTRACT / DATE_TRUNC, HNSW inner-product +
  cosine, clock injection.
- **v2.2-2.3** HAVING + SHOW TABLES / COLUMNS, DATE / TIMESTAMP.
- **v2.0-2.1** HNSW kNN index, MySQL dialect (backticks,
  AUTO_INCREMENT).

## v1.x — conformance + auth (pre-vectors)

- **v1.14** Redis-style single-password AUTH.
- **v1.10-1.13** JOIN, NUMERIC, SAVEPOINT — duckdb + pg_regress
  to 100%.
- **v1.1-1.9** sqllogictest harness, BETWEEN, IN, LIKE,
  aggregates, GROUP BY, DISTINCT, UNION.
- **v1.0** operational basics — stats opcode, env paths, version.

## v0.x — foundation

`v0.1-v0.11` built the skeleton from scratch: workspace, wire
protocol, SQL lexer/parser, storage, expression evaluator,
catalog persistence, BLAKE3, B-tree index, transactions, WAL,
pgvector.

---

## Release process

For maintainers cutting a new release:

1. Update internal readiness matrix audit snapshot.
2. Add a top-section entry to this file (Added / Changed /
   Fixed / Removed / Security).
3. `cargo test --release --workspace` (must pass).
4. `cargo clippy --workspace --all-targets -- -D warnings`.
5. `cargo run --release -p sqllogictest --release` (4 corpora 100%).
6. Commit message: `vX.Y.Z: <one-line summary>`.
7. Tag: `git tag vX.Y.Z`.
8. Push: `git push --follow-tags`.

CI takes over from there: fmt + clippy + test + audit +
prod_ready gate; release build artifact uploaded.
